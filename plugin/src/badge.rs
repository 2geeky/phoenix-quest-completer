//! BadgeMaxxer-compatible telemetry for the badge command.
//!
//! This path sends Discord science events. It never starts a local game session.

use std::{cell::{Cell, RefCell}, collections::{HashMap, HashSet}};

use crate::{current_user, now, progress, traffic};
use crate::host::{
   discord_write::WriteMethod,
   http::{fetch, Method, Request},
   json::Value,
};

pub const CATALOG_URL: &str = "https://cdn.discordapp.com/detectables/games.json";
pub const MAX_REQUESTED_GAMES: usize = 500;
const BATCH_SIZE: usize = 50;
/// Sends of one batch in total. Only a 429 leads to another one.
const MAX_ATTEMPTS: u32 = 3;
pub const HOUR_MS: u64 = 3_600_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Game {
   pub id: u64,
   pub name: String,
   pub executable: String,
}

fn id(entry: &Value) -> Option<u64> {
   entry.get("id")
      .and_then(|value| value.text().or_else(|| value.integer().map(|number| number.to_string())))
      .and_then(|text| text.parse().ok())
      .filter(|value| *value != 0)
}

fn windows_executable(entry: &Value) -> Option<String> {
   entry.get("executables")?.items().into_iter()
      .filter(|file| file.get("os").and_then(|os| os.text()).as_deref() == Some("win32"))
      .filter_map(|file| file.get("name")?.text())
      .find(|path| path.split('/').all(|part| {
         let stem = part.split('.').next().unwrap_or_default().to_ascii_uppercase();
         !part.is_empty() && !part.ends_with(['.', ' '])
            && !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            && !matches!(stem.as_bytes(), [b'C', b'O', b'M', b'1'..=b'9'] | [b'L', b'P', b'T', b'1'..=b'9'])
            && !part.contains(['<', '>', ':', '"', '\\', '|', '?', '*'])
            && !part.chars().any(|c| c < ' ')
      }))
}

/// New titles first, then the oldest saved ones. `held` titles are never picked.
fn select(body: &str, saved: &[u64], held: &HashSet<u64>, requested: usize) -> Result<Vec<Game>, String> {
   let root = Value::parse(body).ok_or("game catalog is not valid JSON")?;
   let used: HashSet<_> = saved.iter().copied().collect();
   let mut seen = HashSet::new();
   let mut previous = HashMap::new();
   let mut games = Vec::with_capacity(requested);
   for entry in root.items() {
      if games.len() == requested { break; }
      let Some(id) = id(&entry) else { continue };
      let Some(executable) = windows_executable(&entry) else { continue };
      if held.contains(&id) || !seen.insert(id) { continue; }
      let name = entry.get("name")
         .and_then(|name| name.text())
         .filter(|name| !name.is_empty())
         .unwrap_or_else(|| "Unknown Game".to_owned());
      let game = Game { id, name, executable };
      if used.contains(&id) { previous.insert(id, game); } else { games.push(game); }
   }
   games.extend(saved.iter().filter_map(|id| previous.remove(id)).take(requested - games.len()));
   if games.len() < requested {
      return Err(format!("catalog has only {} eligible titles", games.len()));
   }
   Ok(games)
}

async fn load_catalog() -> Result<String, String> {
   let response = fetch(Request {
      method: Method::Get,
      url: CATALOG_URL.to_owned(),
      headers: Vec::new(),
      body: None,
   }).await.map_err(|error| format!("game catalog request failed: {error:?}"))?;
   if !(200..300).contains(&response.status) {
      return Err(format!("game catalog returned HTTP {}", response.status));
   }
   Ok(String::from_utf8_lossy(&response.body).into_owned())
}

async fn analytics_token(serial: u64, lease: traffic::Lease) -> Result<String, String> {
   let response = traffic::get(lease, "/users/@me?with_analytics_token=true".to_owned(),
      || with_run(serial, |_| ()).is_some()).await
      .map_err(|error| error.to_string())?;
   if !(200..300).contains(&response.status) {
      return Err(format!("analytics identity returned HTTP {}", response.status));
   }
   Value::parse(&response.body)
      .and_then(|body| body.get("analytics_token"))
      .and_then(|value| value.text())
      .filter(|token| !token.is_empty())
      .ok_or_else(|| "Discord returned no analytics token".to_owned())
}

mod events;
use events::payload;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State { Loading, Running, Paused, Completed, Failed }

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

struct Run {
   /// Tells a late response apart from the run that replaced its own.
   serial: u64,
   account: u64,
   state: State,
   token: String,
   /// Empty until the catalog has loaded.
   games: Vec<Game>,
   total: usize,
   sent: usize,
   failed: usize,
   duration_ms: u64,
   batch_stamp: Option<u64>,
   attempts: u32,
   advice: Option<&'static str>,
   error: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Snapshot {
   pub state: State,
   pub number: usize,
   pub total: usize,
   pub failed: usize,
   pub advice: Option<&'static str>,
   pub error: Option<String>,
   pub eta_seconds: Option<u64>,
   pub progress: f32,
}

thread_local! {
   static RUN: RefCell<Option<Run>> = const { RefCell::new(None) };
   static SERIAL: Cell<u64> = const { Cell::new(0) };
   /// The `(account, game)` pairs of the batches whose answer is still out. A new
   /// run must not send them again.
   static IN_FLIGHT: RefCell<HashSet<(u64, u64)>> = RefCell::new(HashSet::new());
}

/// Holds a batch in `IN_FLIGHT` until its answer has been handled.
struct InFlight(Vec<(u64, u64)>);

impl InFlight {
   fn hold(account: u64, batch: &[Game]) -> Self {
      let keys: Vec<(u64, u64)> = batch.iter().map(|game| (account, game.id)).collect();
      IN_FLIGHT.with_borrow_mut(|held| held.extend(keys.iter().copied()));
      Self(keys)
   }
}

impl Drop for InFlight {
   fn drop(&mut self) {
      IN_FLIGHT.with_borrow_mut(|held| {
         for key in &self.0 { held.remove(key); }
      });
   }
}

/// Applies `change` to the run `serial`, if it is still the open one.
fn with_run<R>(serial: u64, change: impl FnOnce(&mut Run) -> R) -> Option<R> {
   RUN.with_borrow_mut(|run| run.as_mut().filter(|run| run.serial == serial).map(change))
}

pub fn requested_games(value: i64) -> Result<usize, String> {
   usize::try_from(value)
      .ok()
      .filter(|value| (1..=MAX_REQUESTED_GAMES).contains(value))
      .ok_or_else(|| format!("Choose between 1 and {MAX_REQUESTED_GAMES} games"))
}

async fn prepare(serial: u64, lease: traffic::Lease, requested: usize) -> Result<(String, Vec<Game>), String> {
   let account = lease.account();
   // The quest list is where Discord names a suspension. A badge starts only
   // after an answer without one.
   crate::quest::fetch(lease, || with_run(serial, |_| ()).is_some()).await
      .map_err(|error| format!("quest access could not be confirmed: {error}"))?;
   let token = analytics_token(serial, lease).await?;
   if with_run(serial, |_| ()).is_none() || crate::host::runtime::current_user().is_some_and(|user| user != account) {
      return Err("the badge run ended while it was loading".to_owned());
   }
   let catalog = load_catalog().await?;
   let sent = progress::load(account);
   let held = IN_FLIGHT.with_borrow(|held| {
      held.iter().filter(|key| key.0 == account).map(|key| key.1).collect()
   });
   let games = select(&catalog, &sent, &held, requested)?;
   Ok((token, games))
}

/// Replaces any open run. The run shows as loading while the token and catalog
/// arrive, so Stop and Pause already apply to it.
pub async fn start(requested: usize, duration_ms: u64) -> Result<(), String> {
   let lease = traffic::Lease::current().ok_or("Badge needs a confirmed Discord account")?;
   let account = lease.account();
   traffic::ready().map_err(|error| error.to_string())?;
   if traffic::suspended() { return Err(traffic::Error::Restricted.to_string()); }
   let serial = now().max(SERIAL.get() + 1);
   SERIAL.set(serial);
   // A summary that is replaced comes back if this run cannot start.
   let previous = RUN.replace(Some(Run {
      serial, account, state: State::Loading, token: String::new(), games: Vec::new(),
      total: requested, sent: 0, failed: 0, duration_ms, batch_stamp: None,
      attempts: 0, advice: None, error: None,
   }));
   let prepared = prepare(serial, lease, requested).await;
   // A missing account keeps the run, as in `tick`.
   if current_user().is_some_and(|user| user != account) {
      with_run(serial, |run| run.state = State::Failed);
      return Err("account changed while the badge run was loading".to_owned());
   }
   let (token, games) = match prepared {
      Ok(prepared) => prepared,
      Err(error) => {
         if with_run(serial, |_| ()).is_some() { RUN.set(previous); }
         return Err(error);
      },
   };
   with_run(serial, |run| {
      run.token = token;
      run.games = games;
      if run.state == State::Loading { run.state = State::Running; }
   }).ok_or_else(|| "badge run was stopped while loading".to_owned())
}

/// Sends the next batch. `traffic` spaces the writes; nothing goes out while a
/// rate limit holds.
pub async fn tick() {
   if traffic::blocked_ms() > 0 { return; }
   let Some((serial, account, body, batch)) = RUN.with_borrow_mut(|run| {
      let run = run.as_mut().filter(|run| run.state == State::Running)?;
      let offset = run.sent;
      let batch = run.games[offset..(offset + BATCH_SIZE).min(run.total)].to_vec();
      let stamp = *run.batch_stamp.get_or_insert_with(now);
      let body = payload(&run.token, &batch, run.serial, offset, stamp, run.duration_ms);
      Some((run.serial, run.account, body, batch))
   }) else { return; };
   // A missing account sends nothing and keeps the run.
   let Some(user) = current_user() else { return; };
   if user != account {
      clear();
      return;
   }
   if traffic::suspended() {
      with_run(serial, |run| {
         run.state = State::Failed;
         run.token.clear();
         run.error = Some(traffic::Error::Restricted.to_string());
      });
      return;
   }
   let Some(lease) = traffic::Lease::current() else { return; };
   let _held = InFlight::hold(account, &batch);
   let status = traffic::send_once(lease, WriteMethod::Post, "/science", Some(body),
      || !traffic::suspended() && with_run(serial, |run| run.state == State::Running) == Some(true)).await
      .map(|response| response.status);

   // Discord has the batch, so it counts even if Pause or Stop arrived meanwhile.
   let save_error = if status == Ok(204) {
      let ids: Vec<u64> = batch.iter().map(|game| game.id).collect();
      let mut accepted = progress::load(account);
      accepted.retain(|id| !ids.contains(id));
      accepted.extend_from_slice(&ids);
      progress::save(account, &accepted).err()
   } else {
      None
   };
   with_run(serial, |run| {
      // A write that never left keeps the batch.
      if matches!(status, Err(traffic::Error::Cancelled)) { return; }
      run.attempts += 1;
      match status {
         Ok(204) => {
            run.sent += batch.len();
            run.batch_stamp = None;
            run.attempts = 0;
            if let Some(error) = save_error {
               run.advice = Some("Badge sent, but local progress could not be saved");
               run.error = Some(error);
            }
            if run.sent >= run.total {
               run.state = State::Completed;
               run.token.clear();
            }
         },
         // A 429 rejects the whole batch, so the same events go again after it.
         // A pause keeps it for the resume.
         Err(traffic::Error::Limited(_)) if run.attempts < MAX_ATTEMPTS => {},
         // Any other failure may have been received, so it ends the run.
         failure => {
            run.state = State::Failed;
            run.token.clear();
            run.failed = batch.len();
            run.advice = Some(match failure {
               Ok(403) => "Check the signed-in account before retrying",
               Err(traffic::Error::Limited(_)) => "Discord rate limit reached. Try again later",
               _ => "Check Discord connection and retry the badge",
            });
            run.error = Some(match failure {
               Ok(code) => format!("badge batch returned HTTP {code}"),
               Err(error) => format!("badge batch failed: {error}"),
            });
         },
      }
   });
}

pub fn tick_delay_ms() -> u32 {
   RUN.with_borrow(|run| match run {
      Some(run) if run.state == State::Running => {
         traffic::blocked_ms().clamp(traffic::SCIENCE_PACE_MS, 4_000) as u32
      },
      _ => 1_000,
   })
}

pub fn present() -> bool { RUN.with_borrow(Option::is_some) }

/// Whether a run is open and not yet over.
pub fn active() -> bool {
   RUN.with_borrow(|run| run.as_ref()
      .is_some_and(|run| matches!(run.state, State::Loading | State::Running | State::Paused)))
}

pub fn clear() { RUN.set(None); }

pub fn pause() {
   RUN.with_borrow_mut(|run| if let Some(run) = run && matches!(run.state, State::Loading | State::Running) {
      run.state = State::Paused;
   });
}

pub fn resume() {
   RUN.with_borrow_mut(|run| if let Some(run) = run && run.state == State::Paused {
      run.state = if run.games.is_empty() { State::Loading } else { State::Running };
   });
}

#[expect(clippy::cast_precision_loss, reason = "the panel bar takes a fraction of at most 500 games")]
pub fn snapshot() -> Option<Snapshot> {
   RUN.with_borrow(|run| {
      let run = run.as_ref()?;
      let batches = run.total.saturating_sub(run.sent + run.failed).div_ceil(BATCH_SIZE) as u64;
      Some(Snapshot {
         state: run.state,
         number: run.sent,
         total: run.total,
         failed: run.failed,
         advice: run.advice,
         error: run.error.clone(),
         eta_seconds: (run.state == State::Running).then_some((batches * traffic::SCIENCE_PACE_MS).div_ceil(1_000)),
         progress: (run.sent + run.failed) as f32 / run.total as f32,
      })
   })
}

#[cfg(test)]
mod tests {
   use super::*;
   use crate::{host::{self, run}, progress};
   use std::{cell::RefCell, task::Poll};

   thread_local! {
      static CATALOG: RefCell<String> = const { RefCell::new(String::new()) };
   }

   fn setup() {
      host::with(|h| {
         h.user = Some(7);
         h.clock = 10_000_000;
      });
   }

   fn title(id: u64, os: &str) -> String {
      format!(r#"{{"id":"{id}","name":"Game \"{id}\"","executables":[{{"os":"{os}","name":"bin/{id}.exe"}}]}}"#)
   }
   fn catalog_of(entries: &[String]) { CATALOG.set(format!("[{}]", entries.join(","))); }
   fn catalog(count: u64) { catalog_of(&(1..=count).map(|id| title(id, "win32")).collect::<Vec<_>>()); }

   /// Queues the token and catalog answers, then starts a run.
   fn begin(requested: usize) -> impl std::future::Future<Output = Result<(), String>> {
      host::with(|h| {
         h.replies = [(200, r#"{"quests":[]}"#.to_owned()),
            (200, r#"{"analytics_token":"token"}"#.to_owned()),
            (200, CATALOG.with_borrow(Clone::clone))].into();
      });
      start(requested, HOUR_MS)
   }
   /// Statuses for the writes that follow the three loading answers.
   fn answer(codes: &[u16]) {
      host::with(|h| h.replies.extend(codes.iter().map(|code| (*code, String::new()))));
   }
   fn hold(on: bool) { host::with(|h| h.held = on); }
   fn bodies() -> Vec<String> {
      host::with(|h| h.events.iter()
         .filter_map(|e| e.strip_prefix("WriteMethod::Post /science ")).map(str::to_owned).collect())
   }
   fn sent() -> usize { bodies().len() }
   fn view() -> Snapshot { snapshot().unwrap() }

   #[test]
   fn catalog_skips_invalid_paths_and_uses_the_first_safe_windows_binary() {
      let entries = ["sub/../bad.exe", "CON.exe", "bin/COM1.log", "bad?.exe", "end. ", "ok/game.exe"];
      let items = entries.map(|path| serde_json::json!({"os":"win32","name":path}));
      let catalog = serde_json::json!([{"id":"7","executables":items}]);
      assert_eq!(select(&catalog.to_string(), &[], &HashSet::new(), 1).unwrap()[0].executable, "ok/game.exe");
   }

   #[test]
   fn requested_count_is_bounded() {
      setup();
      assert_eq!(requested_games(500), Ok(500));
      assert!(requested_games(0).is_err() && requested_games(501).is_err() && requested_games(-1).is_err());
   }

   #[test]
   fn a_run_skips_saved_duplicate_and_non_windows_titles_and_sends_batches_of_fifty() {
      setup();
      let mut entries = vec![title(1, "win32"), title(2, "darwin"), title(3, "win32"), title(3, "win32")];
      entries.extend((4..=70).map(|id| title(id, "win32")));
      catalog_of(&entries);
      progress::save(7, &[1]).unwrap();
      run(begin(60)).unwrap();
      answer(&[204, 204]);
      run(tick());
      assert_eq!((view().number, view().state), (50, State::Running));
      run(tick());
      assert_eq!((view().number, view().state), (60, State::Completed));
      let saved = progress::load(7);
      assert_eq!(saved.len(), 61);
      assert!(!saved.contains(&2));
      // The request body is built by hand, so prove that it is valid JSON.
      let bodies: Vec<serde_json::Value> = bodies().iter().map(|body| serde_json::from_str(body).unwrap()).collect();
      let sizes: Vec<usize> = bodies.iter().map(|body| body["events"].as_array().unwrap().len()).collect();
      assert_eq!(sizes, [150, 30]);
      let events = &bodies[0]["events"];
      assert_eq!(events[0]["type"], "running_game_heartbeat");
      assert_eq!(events[1]["type"], "launch_game");
      assert_eq!(events[2]["type"], "running_game_heartbeat");
      assert_eq!(events[0]["properties"]["game_name"], "Game \"3\"");
      assert_eq!(events[1]["properties"]["executable_path"], "bin/3.exe");
      assert_eq!(events[2]["properties"]["duration_tracked_ms"], 3_600_000);
   }

   #[test]
   fn one_hundred_games_share_one_client_and_take_two_posts() {
      setup();
      catalog(100);
      run(begin(100)).unwrap();
      answer(&[204, 204]);
      run(tick());
      run(tick());
      let times = host::with(|h| h.requests.iter().filter(|(_, req)| req.contains(" /science "))
         .map(|(time, _)| *time).collect::<Vec<_>>());
      assert_eq!(times, [10_000_000, 10_000_300]);
      let batches: Vec<serde_json::Value> = bodies().iter().map(|body| serde_json::from_str(body).unwrap()).collect();
      let first = &batches[0]["events"][0]["properties"];
      let last = &batches[1]["events"][149]["properties"];
      assert_eq!(last["event_sequence_number"], 300);
      assert_eq!(first["client_heartbeat_session_id"], last["client_heartbeat_session_id"]);
      assert_ne!(first["game_session_id"], last["game_session_id"]);
      assert_eq!(view().number, 100);
   }

   #[test]
   fn only_204_counts_and_a_rejected_batch_ends_the_run() {
      setup();
      catalog(51);
      run(begin(51)).unwrap();
      answer(&[200, 204]);
      run(tick());
      run(tick());
      assert!(progress::load(7).is_empty());
      assert_eq!((view().number, view().failed, view().state), (0, 50, State::Failed));
      assert_eq!(sent(), 1);
   }

   #[test]
   fn authorization_failure_ends_the_run() {
      for code in [401, 403] {
         setup();
         catalog(51);
         run(begin(51)).unwrap();
         answer(&[code, 204]);
         run(tick());
         run(tick());
         // A 401 ends the session, which takes the whole run with it.
         match code {
            401 => assert!(!present()),
            _ => assert_eq!(view().state, State::Failed),
         }
         assert!(progress::load(7).is_empty());
         host::with(|h| { h.events.clear(); h.replies.clear(); });
      }
   }

   #[test]
   fn a_short_catalog_starts_no_run() {
      setup();
      catalog(2);
      assert_eq!(run(begin(3)).unwrap_err(), "catalog has only 2 eligible titles");
      assert!(!present());
   }

   #[test]
   fn a_server_error_ends_the_run_without_a_resend() {
      setup();
      catalog(1);
      run(begin(1)).unwrap();
      answer(&[503, 204]);
      run(tick());
      host::with(|h| h.clock += 60_000);
      run(tick());
      assert_eq!((view().state, view().failed), (State::Failed, 1));
      assert_eq!(sent(), 1);
      assert!(progress::load(7).is_empty());
   }

   #[test]
   fn exhausted_catalog_rotates_the_oldest_saved_games_after_new_games() {
      setup();
      catalog(4);
      progress::save(7, &[3, 1, 2]).unwrap();
      run(begin(3)).unwrap();
      answer(&[204]);
      run(tick());
      assert_eq!(progress::load(7), [2, 4, 3, 1]);
   }

   #[test]
   fn rate_limit_honors_the_server_deadline() {
      setup();
      catalog(1);
      run(begin(1)).unwrap();
      host::with(|h| h.replies.push_back((429, r#"{"retry_after":2.5}"#.into())));
      answer(&[204]);
      run(tick());
      // Nothing waits inside a request: the next batch leaves after the deadline.
      assert_eq!(tick_delay_ms(), 2_500);
      host::with(|h| h.clock += 2_499);
      run(tick());
      assert_eq!(sent(), 1);
      host::with(|h| h.clock += 1);
      run(tick());
      assert_eq!(view().state, State::Completed);
      assert_eq!(bodies()[0], bodies()[1]);
   }

   #[test]
   fn rate_limits_resend_the_batch_and_then_give_up() {
      setup();
      catalog(1);
      run(begin(1)).unwrap();
      // Nothing is sent until the limit ends.
      let after_the_limit = || host::with(|h| h.clock += 60_000);
      answer(&[429, 204]);
      run(tick());
      assert_eq!((view().state, view().number), (State::Running, 0));
      run(tick());
      assert_eq!(sent(), 1);
      after_the_limit();
      run(tick());
      assert_eq!(view().state, State::Completed);
      assert_eq!(bodies()[0], bodies()[1]);
      host::with(|h| h.storage.clear());
      run(begin(1)).unwrap();
      answer(&[429, 429, 429]);
      for _ in 0..3 {
         after_the_limit();
         run(tick());
      }
      assert_eq!((view().state, view().failed), (State::Failed, 1));
      assert!(progress::load(7).is_empty());
   }

   #[test]
   fn a_batch_accepted_after_pause_still_counts() {
      setup();
      catalog(60);
      run(begin(60)).unwrap();
      answer(&[204, 204]);
      hold(true);
      let mut task = Box::pin(tick());
      assert!(host::poll(task.as_mut()).is_pending());
      pause();
      hold(false);
      assert!(host::poll(task.as_mut()).is_ready());
      assert_eq!((view().state, view().number), (State::Paused, 50));
      run(tick());
      assert_eq!(sent(), 1);
      resume();
      run(tick());
      assert_eq!(view().state, State::Completed);
   }

   #[test]
   fn a_failed_send_during_a_pause_is_not_sent_again() {
      for status in [500, 0] {
         setup();
         catalog(60);
         run(begin(60)).unwrap();
         answer(&[status, 204]);
         hold(true);
         let mut task = Box::pin(tick());
         assert!(host::poll(task.as_mut()).is_pending());
         pause();
         hold(false);
         assert!(host::poll(task.as_mut()).is_ready());
         assert_eq!(view().state, State::Failed, "{status}");
         resume();
         run(tick());
         assert_eq!(sent(), 1, "{status}");
         host::with(|h| { h.events.clear(); h.replies.clear(); });
      }
   }

   #[test]
   fn a_late_response_cannot_touch_the_next_run() {
      setup();
      catalog(60);
      run(begin(10)).unwrap();
      answer(&[204, 204]);
      hold(true);
      let mut task = Box::pin(tick());
      assert!(host::poll(task.as_mut()).is_pending());
      clear();
      hold(false);
      run(begin(20)).unwrap();
      answer(&[204]);
      assert!(host::poll(task.as_mut()).is_ready());
      assert_eq!((view().number, view().total), (0, 20));
   }

   #[test]
   fn stop_while_loading_cancels_the_run() {
      setup();
      catalog(1);
      hold(true);
      let mut task = Box::pin(begin(1));
      assert!(host::poll(task.as_mut()).is_pending());
      assert_eq!(view().state, State::Loading);
      clear();
      hold(false);
      assert!(matches!(host::poll(task.as_mut()), Poll::Ready(Err(_))));
      assert!(!present());
   }

   #[test]
   fn pause_while_loading_holds_the_first_batch() {
      setup();
      catalog(1);
      hold(true);
      let mut task = Box::pin(begin(1));
      assert!(host::poll(task.as_mut()).is_pending());
      pause();
      hold(false);
      assert!(matches!(host::poll(task.as_mut()), Poll::Ready(Ok(()))));
      run(tick());
      assert_eq!((view().state, sent()), (State::Paused, 0));
      resume();
      run(tick());
      assert_eq!(sent(), 1);
   }

   #[test]
   fn an_account_switch_sends_nothing() {
      setup();
      catalog(1);
      run(begin(1)).unwrap();
      answer(&[204, 204]);
      host::with(|h| h.user = Some(8));
      run(tick());
      assert!(!present());
      assert_eq!(sent(), 0);
   }

   #[test]
   fn a_terminal_run_keeps_no_token() {
      let token = || RUN.with_borrow(|run| run.as_ref().unwrap().token.clone());
      setup();
      catalog(1);
      run(begin(1)).unwrap();
      assert_eq!(token(), "token");
      answer(&[204]);
      run(tick());
      assert_eq!((view().state, token()), (State::Completed, String::new()));
      host::with(|h| h.storage.clear());
      run(begin(1)).unwrap();
      answer(&[403]);
      run(tick());
      assert_eq!((view().state, token()), (State::Failed, String::new()));
   }

   #[test]
   fn a_suspended_account_reads_no_analytics_identity() {
      setup();
      catalog(1);
      host::with(|h| h.clock = 1_000);
      traffic::suspend(current_user().unwrap(), 5_000);
      assert!(run(begin(1)).is_err());
      assert!(host::with(|h| h.requests.is_empty()));
   }
}
