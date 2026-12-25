//! Concurrent, account-bound local game sessions for Variety.

use std::{cell::RefCell, rc::Rc};

use crate::{current_user, now, progress, Options};
use crate::sunbird::plugin::{
   discord_write::{ActivitySuppression, GameSession, start_game_session,
      start_game_session_protected, suppress_game_activity_for},
   http::{fetch, Method, Request},
   json::Value,
};

pub const CATALOG_URL: &str = "https://cdn.discordapp.com/detectables/games.json";
pub const TARGET_GAMES: usize = progress::TARGET;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Game {
   pub id: u64,
   pub name: String,
}

fn id(entry: &Value) -> Option<u64> {
   entry
      .get("id")
      .and_then(|value| value.text().or_else(|| value.integer().map(|number| number.to_string())))
      .and_then(|text| text.parse::<u64>().ok())
      .filter(|id| *id != 0)
}

pub fn parse(body: &str) -> Result<Vec<Game>, String> {
   let root = Value::parse(body).ok_or_else(|| "game catalog is not valid JSON".to_owned())?;
   let mut games = Vec::new();
   for entry in root.items() {
      let Some(id) = id(&entry) else { continue };
      if games.iter().any(|game: &Game| game.id == id) { continue; }
      let name = entry
         .get("name")
         .and_then(|value| value.text())
         .filter(|name| !name.is_empty())
         .unwrap_or_else(|| format!("Game {id}"));
      games.push(Game { id, name });
   }
   if games.is_empty() {
      return Err("game catalog contains no usable titles".to_owned());
   }
   Ok(games)
}

pub async fn load() -> Result<Vec<Game>, String> {
   let response = fetch(Request {
      method: Method::Get,
      url: CATALOG_URL.to_owned(),
      headers: vec![],
      body: None,
   })
   .await
   .map_err(|error| format!("game catalog request failed: {error:?}"))?;
   if response.status != 200 {
      return Err(format!("game catalog returned HTTP {}", response.status));
   }
   parse(&String::from_utf8_lossy(&response.body))
}

pub fn shuffle(games: &mut [Game], mut seed: u64) {
   for index in (1..games.len()).rev() {
      seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
      games.swap(index, (seed as usize) % (index + 1));
   }
}


#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State { Loading, Running, Paused, Completed, Failed }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartMode { Fresh, Resume }

fn initial_progress(mode: StartMode, saved: progress::State, configured: usize) -> (Vec<u64>, usize) {
   match mode {
      StartMode::Fresh => (Vec::new(), configured.min(progress::TARGET)),
      StartMode::Resume => (saved.games, saved.count.max(configured).min(progress::TARGET)),
   }
}

impl State {
   pub fn label(self) -> &'static str {
      match self {
         Self::Loading => "Loading",
         Self::Running => "Running",
         Self::Paused => "Paused",
         Self::Completed => "Completed",
         Self::Failed => "Failed",
      }
   }
}

#[derive(Clone, Copy)]
enum Phase { Idle(u64), Ready, Starting, Playing(u64) }

struct Slot {
   operation: Rc<()>,
   game: Option<usize>,
   ever_started: bool,
   remaining: u64,
   phase: Phase,
   session: Option<GameSession>,
   protection: Option<ActivitySuppression>,
}

impl Slot {
   fn left(&self, stamp: u64) -> u64 {
      match self.phase {
         Phase::Playing(since) => self.remaining.saturating_sub(stamp.saturating_sub(since)),
         _ => self.remaining,
      }
   }
   fn release(&mut self, stamp: u64) {
      self.remaining = self.left(stamp);
      if matches!(self.phase, Phase::Playing(_) | Phase::Starting) { self.phase = Phase::Ready; }
      self.operation = Rc::new(());
      self.session.take();
      self.protection.take();
   }
}

struct Run {
   owner: Rc<()>, account: u64, games: Vec<Game>, completed: Vec<u64>,
   credited: usize, target: usize, gap: u64, duration: u64, next: usize,
   slots: Vec<Slot>, initial_started: usize, next_initial: u64,
   paused_at: Option<u64>, state: State, failed: usize,
   advice: Option<&'static str>, error: Option<String>,
}

thread_local! { static RUN: RefCell<Option<Run>> = const { RefCell::new(None) }; }

pub struct Snapshot {
   pub state: State, pub name: Option<String>, pub number: usize, pub total: usize,
   pub failed: usize, pub advice: Option<&'static str>, pub error: Option<String>,
   pub eta_seconds: Option<u64>, pub progress: f32, pub waiting_seconds: Option<u64>,
   pub game_seconds: Option<u64>,
}

#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss,
   reason = "finite seconds are floored and clamped to 1..=3600")]
pub fn duration_ms(seconds: f64) -> u64 {
   if !seconds.is_finite() { return 60_000; }
   seconds.floor().clamp(1.0, 3_600.0) as u64 * 1_000
}

#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss,
   reason = "finite seconds are floored and clamped to 0..=3600")]
pub fn gap_ms(seconds: f64) -> u64 {
   if !seconds.is_finite() { return 20_000; }
   seconds.floor().clamp(0.0, 3_600.0) as u64 * 1_000
}

impl Run {
   fn eta_ms(&self, stamp: u64) -> u64 {
      let mut latest = 0u64;
      let mut slots: Vec<_> = self.slots.iter().map(|slot| {
         let available = if slot.game.is_some() {
            let left = slot.left(stamp);
            latest = latest.max(left);
            left.saturating_add(self.gap)
         } else {
            match slot.phase { Phase::Idle(until) => until.saturating_sub(stamp), _ => 0 }
         };
         (available, slot.ever_started)
      }).collect();
      let mut initial = self.initial_started;
      let mut next_initial = self.next_initial.saturating_sub(stamp);
      for _ in self.next..self.games.len() {
         let filling = initial < slots.len();
         let Some(index) = slots.iter().enumerate()
            .filter(|(_, (_, started))| !filling || !started)
            .min_by_key(|(_, (available, _))| *available)
            .map(|(index, _)| index) else { break; };
         let mut start = slots[index].0;
         if filling {
            if initial > 0 { start = start.max(next_initial); }
            initial += 1;
            next_initial = start.saturating_add(45_000);
            slots[index].1 = true;
         }
         let finish = start.saturating_add(self.duration);
         latest = latest.max(finish);
         slots[index].0 = finish.saturating_add(self.gap);
      }
      latest
   }

   fn settle(&mut self, index: usize, stamp: u64, credit: bool) {
      let slot = &mut self.slots[index];
      slot.release(stamp);
      let game = slot.game.take();
      if credit {
         if let Some(id) = game.and_then(|i| self.games.get(i)).map(|game| game.id)
            && !self.completed.contains(&id)
         {
            self.completed.push(id);
            self.credited = self.credited.saturating_add(1).min(self.target);
            if let Err(error) = progress::save(self.account, &self.completed, self.credited) {
               self.advice = Some("Could not save Variety progress");
               self.error = Some(error);
            }
         }
      } else { crate::sessions::variety_failed(); }
      slot.remaining = self.duration;
      slot.phase = Phase::Idle(stamp.saturating_add(self.gap));
      if self.next == self.games.len() && self.slots.iter().all(|slot| slot.game.is_none()) {
         self.state = State::Completed;
         crate::sessions::variety_finished();
      }
   }
}

pub fn present() -> bool { RUN.with_borrow(Option::is_some) }
pub fn clear() {
   RUN.with_borrow_mut(|slot| {
      if let Some(run) = slot { for item in &mut run.slots { item.release(now()); } }
      *slot = None;
   });
}
pub fn pause() {
   RUN.with_borrow_mut(|slot| {
      if let Some(run) = slot && matches!(run.state, State::Loading | State::Running) {
         let stamp = now();
         for item in &mut run.slots { item.release(stamp); }
         run.paused_at = Some(stamp);
         run.state = State::Paused;
      }
   });
}
pub fn resume() {
   RUN.with_borrow_mut(|slot| {
      if let Some(run) = slot && run.state == State::Paused {
         let elapsed = now().saturating_sub(run.paused_at.take().unwrap_or(now()));
         run.next_initial = run.next_initial.saturating_add(elapsed);
         for item in &mut run.slots {
            if let Phase::Idle(until) = item.phase { item.phase = Phase::Idle(until.saturating_add(elapsed)); }
         }
         run.state = if run.games.is_empty() { State::Loading } else { State::Running };
      }
   });
}
pub fn hiding_changed() {
   RUN.with_borrow_mut(|slot| {
      if let Some(run) = slot { for item in &mut run.slots { item.release(now()); } }
   });
}

pub async fn start(seconds: f64, gap_seconds: f64, concurrency: f64, mode: StartMode) -> Result<(), String> {
   if present() { return Err("A Variety run is already open. Close or stop it first.".into()); }
   let account = current_user().ok_or("Variety needs a confirmed Discord account")?;
   let owner = Rc::new(());
   let duration = duration_ms(seconds);
   let gap = gap_ms(gap_seconds);
   let saved = progress::load(account);
   let configured = progress::count_setting(Options::load().variety_known_games);
   let (completed, credited) = initial_progress(mode, saved, configured);
   if mode == StartMode::Fresh { progress::save(account, &[], credited)?; }
   let target = TARGET_GAMES;
   let limit = crate::lane_limit(concurrency, crate::MAX_GAME_CONCURRENCY);
   let slots = (0..limit).map(|_| Slot { operation: Rc::new(()), game: None, ever_started: false, remaining: duration,
      phase: Phase::Idle(0), session: None, protection: None }).collect();
   RUN.set(Some(Run {
      owner: Rc::clone(&owner), account, games: Vec::new(), completed, credited, target, gap,
      duration, next: 0, slots, initial_started: 0, next_initial: 0, paused_at: None,
      state: if credited == target { State::Completed } else { State::Loading },
      failed: 0, advice: None, error: None,
   }));
   crate::draw_panel();
   if credited == target { return Ok(()); }
   let result = load().await.and_then(|mut games| {
      let needed = target.saturating_sub(credited);
      let completed = RUN.with_borrow(|slot| slot.as_ref().map(|run| run.completed.clone()).unwrap_or_default());
      games.retain(|game| !completed.contains(&game.id));
      if games.len() < needed { return Err(format!("Catalog has {} new usable games; {needed} are required", games.len())); }
      shuffle(&mut games, now() ^ account);
      games.truncate(needed);
      Ok(games)
   });
   if !owned(&owner) { return Err("Variety start was cancelled".into()); }
   if current_user() != Some(account) { clear(); return Err("Account changed while loading the game catalog".into()); }
   RUN.with_borrow_mut(|slot| {
      let run = slot.as_mut().expect("owned run");
      match result {
         Ok(games) => { run.games = games; if run.state != State::Paused { run.state = State::Running; } Ok(()) },
         Err(error) => { run.state = State::Failed; run.advice = Some("Check connection; close and retry");
            run.error = Some(error.clone()); Err(error) },
      }
   })
}
fn owned(owner: &Rc<()>) -> bool {
   RUN.with_borrow(|slot| slot.as_ref().is_some_and(|run| Rc::ptr_eq(&run.owner, owner)))
}
fn active(operation: &Rc<()>, account: u64, index: usize) -> bool {
   current_user() == Some(account) && RUN.with_borrow(|slot| slot.as_ref().is_some_and(|run|
      run.state == State::Running && run.slots.get(index).is_some_and(|item| Rc::ptr_eq(&item.operation, operation))))
}

pub async fn tick() {
   let account = RUN.with_borrow(|slot| slot.as_ref().map(|run| run.account));
   if account.is_some() && current_user() != account { clear(); return; }
   let stamp = now();
   let next = RUN.with_borrow_mut(|slot| {
      let run = slot.as_mut()?;
      if run.state != State::Running { return None; }
      for index in 0..run.slots.len() {
         if matches!(run.slots[index].phase, Phase::Playing(_)) && run.slots[index].left(stamp) == 0 {
            run.settle(index, stamp, true);
         }
      }
      if run.state != State::Running { return None; }
      let slot_count = run.slots.len();
      for index in 0..slot_count {
         let item = &mut run.slots[index];
         let mut newly_assigned = false;
         if let Phase::Idle(until) = item.phase {
            if until > stamp || run.next >= run.games.len() { continue; }
            if run.initial_started < slot_count && (item.ever_started || (run.initial_started > 0 && stamp < run.next_initial)) { continue; }
            item.game = Some(run.next);
            newly_assigned = true;
            run.next += 1;
            if run.initial_started < slot_count {
               item.ever_started = true;
               run.initial_started += 1;
               run.next_initial = stamp.saturating_add(45_000).saturating_add(crate::random_delay_ms(Options::load().random_delay));
            }
            item.phase = Phase::Ready;
         }
         if !matches!(item.phase, Phase::Ready) { continue; }
         let game = run.games.get(item.game?)?;
         item.phase = Phase::Starting;
         return Some((Rc::clone(&item.operation), run.account, index, game.id, newly_assigned));
      }
      None
   });
   let Some((operation, account, index, app, newly_assigned)) = next else { return; };
   let hide = Options::load().hide_activity;
   let protection = if hide {
      let result = suppress_game_activity_for(account).await;
      if !active(&operation, account, index) { return; }
      match result { Ok(held) => Some(held), Err(error) => { failed(&operation, index, "Check Hide Activity and host support", error); return; } }
   } else { None };
   if !active(&operation, account, index) { return; }
   let result = if let Some(held) = &protection { start_game_session_protected(app, held).await }
      else { start_game_session(app).await };
   if !active(&operation, account, index) { return; }
   match result {
      Ok(held) => {
         RUN.with_borrow_mut(|slot| {
            let run = slot.as_mut().expect("active run");
            let stamp = now();
            let item = &mut run.slots[index];
            item.session = Some(held); item.protection = protection; item.phase = Phase::Playing(stamp);
            if newly_assigned && run.initial_started < run.slots.len() {
               run.next_initial = stamp.saturating_add(45_000)
                  .saturating_add(crate::random_delay_ms(Options::load().random_delay));
            }
         });
         crate::sessions::started();
      },
      Err(error) => failed(&operation, index, "Check Discord connection; retry failed games", error),
   }
}
fn failed(operation: &Rc<()>, index: usize, advice: &'static str, error: String) {
   RUN.with_borrow_mut(|slot| {
      if let Some(run) = slot && run.slots.get(index).is_some_and(|item| Rc::ptr_eq(&item.operation, operation)) {
         run.failed += 1; run.advice = Some(advice); run.error = Some(error); run.settle(index, now(), false);
      }
   });
}

#[expect(clippy::cast_precision_loss, reason = "progress uses a maximum of 101 games")]
pub fn snapshot() -> Option<Snapshot> {
   RUN.with_borrow(|slot| {
      let run = slot.as_ref()?;
      let stamp = run.paused_at.unwrap_or_else(now);
      let item = run.slots.iter().find(|item| item.game.is_some());
      let number = if item.is_some() { run.credited.saturating_add(1).min(run.target) } else { run.credited };
      let name = item.and_then(|item| item.game).and_then(|i| run.games.get(i)).map(|game| game.name.clone());
      let game_seconds = item.map(|item| item.left(stamp).div_ceil(1_000));
      let waiting_seconds = if item.is_none() && run.state == State::Running {
         run.slots.iter().filter_map(|item| match item.phase { Phase::Idle(until) => Some(until.saturating_sub(stamp).div_ceil(1_000)), _ => None }).min()
      } else { None };
      let eta_seconds = match run.state { State::Loading | State::Failed => None, State::Completed => Some(0),
         _ => Some(run.eta_ms(stamp).div_ceil(1_000)) };
      Some(Snapshot { state: run.state, name, number, total: run.target, failed: run.failed,
         advice: run.advice, error: run.error.clone(), eta_seconds,
         progress: if run.target == 0 { 0.0 } else { (number as f32 / run.target as f32).clamp(0.0, 1.0) },
         waiting_seconds, game_seconds })
   })
}
