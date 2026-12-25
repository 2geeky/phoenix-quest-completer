//! Sequential, account-bound local game sessions for Variety.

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
enum Phase { Loading, Ready, Starting, Playing(u64), Gap(u64) }

struct Run {
   owner: Rc<()>,
   operation: Rc<()>,
   account: u64,
   games: Vec<Game>,
   completed: Vec<u64>,
   credited: usize,
   target: usize,
   gap: u64,
   index: usize,
   duration: u64,
   remaining: u64,
   state: State,
   phase: Phase,
   session: Option<GameSession>,
   protection: Option<ActivitySuppression>,
   failed: usize,
   advice: Option<&'static str>,
   error: Option<String>,
}

thread_local! {
   static RUN: RefCell<Option<Run>> = const { RefCell::new(None) };
}

pub struct Snapshot {
   pub state: State,
   pub name: Option<String>,
   pub number: usize,
   pub total: usize,
   pub failed: usize,
   pub advice: Option<&'static str>,
   pub error: Option<String>,
   pub eta_seconds: Option<u64>,
   pub progress: f32,
   pub waiting_seconds: Option<u64>,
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
   fn left(&self, stamp: u64) -> u64 {
      match self.phase {
         Phase::Playing(since) => self.remaining.saturating_sub(stamp.saturating_sub(since)),
         _ => self.remaining,
      }
   }

   fn release(&mut self, stamp: u64) {
      self.remaining = self.left(stamp);
      if matches!(self.phase, Phase::Playing(_) | Phase::Starting) {
         self.phase = Phase::Ready;
      }
      self.operation = Rc::new(());
      // Close presence before releasing the account's activity protection.
      self.session.take();
      self.protection.take();
   }

   fn settle(&mut self, stamp: u64) { self.settle_with_credit(stamp, true); }

   fn settle_with_credit(&mut self, stamp: u64, credit: bool) {
      self.release(stamp);
      if !credit { crate::sessions::variety_failed(); }
      if credit {
         if let Some(id) = self.games.get(self.index).map(|game| game.id)
            && !self.completed.contains(&id)
         {
            self.completed.push(id);
            self.credited = self.credited.saturating_add(1).min(self.target);
            if let Err(error) = progress::save(self.account, &self.completed, self.credited) {
               self.advice = Some("Could not save Variety progress");
               self.error = Some(error);
            }
         }
      }
      self.index += 1;
      self.remaining = self.duration;
      if self.index == self.games.len() {
         self.state = State::Completed;
         crate::sessions::variety_finished();
      } else {
         self.phase = if self.gap == 0 { Phase::Ready }
            else { Phase::Gap(stamp.saturating_add(self.gap)) };
      }
   }
}

pub fn present() -> bool { RUN.with_borrow(Option::is_some) }

pub fn clear() {
   RUN.with_borrow_mut(|slot| {
      if let Some(run) = slot { run.release(now()); }
      *slot = None;
   });
}

pub fn pause() {
   RUN.with_borrow_mut(|slot| {
      if let Some(run) = slot
         && matches!(run.state, State::Loading | State::Running)
      {
         run.release(now());
         run.state = State::Paused;
      }
   });
}

pub fn resume() {
   RUN.with_borrow_mut(|slot| {
      if let Some(run) = slot && run.state == State::Paused {
         run.state = if matches!(run.phase, Phase::Loading) { State::Loading } else { State::Running };
      }
   });
}

pub fn hiding_changed() {
   RUN.with_borrow_mut(|slot| {
      if let Some(run) = slot { run.release(now()); }
   });
}

pub async fn start(seconds: f64, gap_seconds: f64, mode: StartMode) -> Result<(), String> {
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
   if credited == target {
      RUN.set(Some(Run {
         owner, operation: Rc::new(()), account, games: Vec::new(), completed,
         credited, target, gap, index: 0, duration, remaining: duration, state: State::Completed,
         phase: Phase::Ready, session: None, protection: None, failed: 0, advice: None, error: None,
      }));
      crate::draw_panel();
      return Ok(());
   }
   RUN.set(Some(Run {
      owner: Rc::clone(&owner), operation: Rc::new(()), account,
      games: Vec::new(), completed, credited, target, gap, index: 0, duration, remaining: duration,
      state: State::Loading, phase: Phase::Loading,
      session: None, protection: None, failed: 0, advice: None, error: None,
   }));
   crate::draw_panel();
   let result = load().await.and_then(|mut games| {
      let needed = target.saturating_sub(credited);
      let completed = RUN.with_borrow(|slot| slot.as_ref().map(|run| run.completed.clone()).unwrap_or_default());
      games.retain(|game| !completed.contains(&game.id));
      if games.len() < needed {
         return Err(format!("Catalog has {} new usable games; {needed} are required", games.len()));
      }
      shuffle(&mut games, now() ^ account);
      games.truncate(needed);
      Ok(games)
   });
   if !owned(&owner) { return Err("Variety start was cancelled".into()); }
   if current_user() != Some(account) {
      clear();
      return Err("Account changed while loading the game catalog".into());
   }
   RUN.with_borrow_mut(|slot| {
      let run = slot.as_mut().expect("owned run");
      match result {
         Ok(games) => {
            run.games = games;
            run.phase = Phase::Ready;
            if run.state != State::Paused { run.state = State::Running; }
            Ok(())
         },
         Err(error) => {
            run.state = State::Failed;
            run.advice = Some("Check connection; close and retry");
            run.error = Some(error.clone());
            Err(error)
         },
      }
   })
}

fn owned(owner: &Rc<()>) -> bool {
   RUN.with_borrow(|slot| slot.as_ref().is_some_and(|run| Rc::ptr_eq(&run.owner, owner)))
}

fn active(operation: &Rc<()>, account: u64) -> bool {
   current_user() == Some(account) && RUN.with_borrow(|slot| slot.as_ref().is_some_and(|run|
      run.state == State::Running && Rc::ptr_eq(&run.operation, operation)))
}

pub async fn tick() {
   let account = RUN.with_borrow(|slot| slot.as_ref().map(|run| run.account));
   if account.is_some() && current_user() != account { clear(); return; }
   let stamp = now();
   let next = RUN.with_borrow_mut(|slot| {
      let run = slot.as_mut()?;
      if run.state != State::Running { return None; }
      match run.phase {
         Phase::Playing(_) if run.left(stamp) == 0 => { run.settle(stamp); return None; },
         Phase::Gap(until) if until <= stamp => run.phase = Phase::Ready,
         Phase::Playing(_) | Phase::Gap(_) | Phase::Loading | Phase::Starting => return None,
         Phase::Ready => {},
      }
      let game = run.games.get(run.index)?;
      run.phase = Phase::Starting;
      Some((Rc::clone(&run.operation), run.account, game.id))
   });
   let Some((operation, account, app)) = next else { return; };
   let hide = Options::load().hide_activity;
   let protection = if hide {
      let result = suppress_game_activity_for(account).await;
      if !active(&operation, account) { return; }
      match result {
         Ok(held) => Some(held),
         Err(error) => {
            failed(&operation, "Check Hide Activity and host support", error);
            return;
         },
      }
   } else { None };
   if !active(&operation, account) { return; }
   let result = if let Some(held) = &protection {
      start_game_session_protected(app, held).await
   } else { start_game_session(app).await };
   if !active(&operation, account) { return; }
   match result {
      Ok(held) => RUN.with_borrow_mut(|slot| {
         let run = slot.as_mut().expect("active run");
         run.session = Some(held);
         run.protection = protection;
         run.phase = Phase::Playing(now());
      }),
      Err(error) => failed(&operation, "Check Discord connection; retry failed games", error),
   }
}

fn failed(operation: &Rc<()>, advice: &'static str, error: String) {
   RUN.with_borrow_mut(|slot| {
      if let Some(run) = slot && Rc::ptr_eq(&run.operation, operation) {
         run.failed += 1;
         run.advice = Some(advice);
         run.error = Some(error);
         run.settle_with_credit(now(), false);
      }
   });
}

#[expect(clippy::cast_precision_loss, reason = "progress uses a maximum of 101 games")]
pub fn snapshot() -> Option<Snapshot> {
   RUN.with_borrow(|slot| {
      let run = slot.as_ref()?;
      let total = run.target;
      let stamp = now();
      let number = match (run.state, run.phase) {
         (State::Loading | State::Failed, _) | (State::Completed, _) | (_, Phase::Gap(_)) => run.credited,
         _ => run.credited.saturating_add(1).min(total),
      };
      let eta_ms = if matches!(run.phase, Phase::Loading) || run.state == State::Failed { None }
         else if run.state == State::Completed { Some(0) }
         else {
            let after = run.games.len().saturating_sub(run.index + 1) as u64;
            let gap = match run.phase { Phase::Gap(until) => until.saturating_sub(stamp), _ => 0 };
            Some(run.left(stamp) + after * (run.duration + run.gap) + gap)
         };
      let waiting_seconds = match run.phase {
         Phase::Gap(until) => Some(until.saturating_sub(stamp).div_ceil(1_000)),
         _ => None,
      };
      let name = match (run.state, run.phase) {
         (State::Completed | State::Loading | State::Failed, _) | (_, Phase::Loading) => None,
         _ => run.games.get(run.index).map(|game| game.name.clone()),
      };
      let game_seconds = match run.phase {
         Phase::Playing(_) | Phase::Starting | Phase::Ready => Some(run.left(stamp).div_ceil(1_000)),
         _ => None,
      };
      let fraction = number as f32;
      Some(Snapshot {
         state: run.state, name, number, total,
         failed: run.failed, advice: run.advice, error: run.error.clone(),
         eta_seconds: eta_ms.map(|ms| ms.div_ceil(1_000)),
         progress: if total == 0 { 0.0 } else { (fraction / total as f32).clamp(0.0, 1.0) },
         waiting_seconds, game_seconds,
      })
   })
}
