//! BadgeMaxxer-compatible telemetry for the badge command.
//!
//! This path sends Discord science events. It never starts a local game session.

use std::{cell::{Cell, RefCell}, collections::HashSet};

use crate::{current_user, now, progress, traffic};
use crate::host::{
   discord_write::WriteMethod,
   http::{fetch, Method, Request},
   json::Value,
};

pub const CATALOG_URL: &str = "https://cdn.discordapp.com/detectables/games.json";
pub const MAX_REQUESTED_GAMES: usize = 500;
const BATCH_SIZE: usize = 50;
/// The slowest spacing `traffic` puts between two writes, for the estimate.
const BATCH_PACE_MS: u64 = 1_800;
/// A 429 rejects the whole batch, so it is safe to send again this many times.
const MAX_RATE_LIMITS: u32 = 3;
const HOURS_MS: u64 = 3_600_000;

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
      .find_map(|file| file.get("name").and_then(|name| name.text()).filter(|name| !name.is_empty()))
}

/// The first `requested` catalog titles that have a Windows executable and are
/// not in `saved`.
fn select(body: &str, saved: &[u64], requested: usize) -> Result<Vec<Game>, String> {
   let root = Value::parse(body).ok_or("game catalog is not valid JSON")?;
   let mut seen: HashSet<u64> = saved.iter().copied().collect();
   let mut games = Vec::with_capacity(requested);
   for entry in root.items() {
      if games.len() == requested { break; }
      let Some(id) = id(&entry) else { continue };
      let Some(executable) = windows_executable(&entry) else { continue };
      if !seen.insert(id) { continue; }
      let name = entry.get("name")
         .and_then(|name| name.text())
         .filter(|name| !name.is_empty())
         .unwrap_or_else(|| format!("Game {id}"));
      games.push(Game { id, name, executable });
   }
   if games.len() < requested {
      return Err(format!("catalog has only {} new titles", games.len()));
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

fn json_string(value: &str) -> String {
   let mut output = String::with_capacity(value.len() + 2);
   output.push('"');
   for character in value.chars() {
      match character {
         '"' => output.push_str("\\\""),
         '\\' => output.push_str("\\\\"),
         character if character.is_control() => output.push_str(&format!("\\u{:04x}", u32::from(character))),
         character => output.push(character),
      }
   }
   output.push('"');
   output
}

/// One running-game heartbeat: the opening one, or the final one that reports
/// the tracked hour.
fn heartbeat(game: &Game, session: &str, timestamp: u64, sequence: usize, last: bool) -> String {
   let session = json_string(session);
   let name = json_string(&game.name);
   let executable = json_string(&game.executable);
   let duration = if last { HOURS_MS } else { 0 };
   format!(
      r#"{{"type":"running_game_heartbeat","properties":{{"client_track_timestamp":{timestamp},"client_heartbeat_session_id":{session},"event_sequence_number":{sequence},"game_id":"{}","game_name":{name},"game_metadata":null,"game_executable":{executable},"game_detection_enabled":true,"initial_heartbeat":{},"final_heartbeat":{last},"game_session_id":{session},"duration_tracked_ms":{duration},"rtc_connection_id":null,"media_session_id":null,"launch_signature":null,"client_app_state":"focused","client_send_timestamp":{timestamp}}}}}"#,
      game.id, !last,
   )
}

fn launch(game: &Game, session: &str, timestamp: u64, sequence: usize) -> String {
   let session = json_string(session);
   let name = json_string(&game.name);
   let executable = json_string(&game.executable);
   format!(
      r#"{{"type":"launch_game","properties":{{"client_track_timestamp":{timestamp},"client_heartbeat_session_id":{session},"event_sequence_number":{sequence},"game":{name},"game_id":"{}","verified":true,"elevated":false,"is_launcher":false,"game_platform":"desktop","detection_method":"verified_game","executable_path":{executable},"game_detection_enabled":true,"current_user_status":"online","activity_status_enabled":true,"game_metadata":null,"executable_fingerprint":null,"rendered_locale":"en-US","launch_signature":null,"client_app_state":"focused","client_send_timestamp":{timestamp}}}}}"#,
      game.id,
   )
}

fn batch_body(token: &str, games: &[Game], account: u64, timestamp: u64) -> String {
   let mut events = Vec::with_capacity(games.len() * 3);
   for (index, game) in games.iter().enumerate() {
      let session = format!("badge-{account}-{timestamp}-{index}");
      let sequence = index * 3 + 1;
      events.push(heartbeat(game, &session, timestamp.saturating_sub(HOURS_MS), sequence, false));
      events.push(launch(game, &session, timestamp, sequence + 1));
      events.push(heartbeat(game, &session, timestamp, sequence + 2, true));
   }
   format!(r#"{{"token":{},"events":[{}]}}"#, json_string(token), events.join(","))
}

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
   rate_limits: u32,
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
   let token = analytics_token(serial, lease).await?;
   if with_run(serial, |_| ()).is_none() || crate::host::runtime::current_user().is_some_and(|user| user != account) {
      return Err("the badge run ended while it was loading".to_owned());
   }
   let catalog = load_catalog().await?;
   let mut sent = progress::load(account);
   IN_FLIGHT.with_borrow(|held| {
      sent.extend(held.iter().filter(|key| key.0 == account).map(|key| key.1));
   });
   let games = select(&catalog, &sent, requested)?;
   Ok((token, games))
}

/// Replaces any open run. The run shows as loading while the token and catalog
/// arrive, so Stop and Pause already apply to it.
pub async fn start(requested: usize) -> Result<(), String> {
   let lease = traffic::Lease::current().ok_or("Badge needs a confirmed Discord account")?;
   let account = lease.account();
   traffic::ready().map_err(|error| error.to_string())?;
   if traffic::suspended() { return Err(traffic::Error::Restricted.to_string()); }
   let serial = SERIAL.get() + 1;
   SERIAL.set(serial);
   // A summary that is replaced comes back if this run cannot start.
   let previous = RUN.replace(Some(Run {
      serial, account, state: State::Loading, token: String::new(), games: Vec::new(),
      total: requested, sent: 0, failed: 0, rate_limits: 0, advice: None, error: None,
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

/// Sends the next batch. `traffic` spaces the writes and holds them after a 429.
pub async fn tick() {
   if traffic::blocked_ms() > 0 { return; }
   let Some((serial, account, token, batch)) = RUN.with_borrow(|run| {
      let run = run.as_ref().filter(|run| run.state == State::Running)?;
      let batch: Vec<Game> = run.games.iter().skip(run.sent).take(BATCH_SIZE).cloned().collect();
      Some((run.serial, run.account, run.token.clone(), batch))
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
   let body = batch_body(&token, &batch, account, now());
   let result = traffic::send_once(lease, WriteMethod::Post, "/science", Some(body),
      || !traffic::suspended() && with_run(serial, |run| run.state == State::Running) == Some(true)).await;
   let status = result.map(|response| response.status);

   if status.as_ref().is_ok_and(|status| (200..300).contains(status)) {
      // Discord has the batch, so it counts even if Pause or Stop arrived meanwhile.
      let mut ids = progress::load(account);
      ids.extend(batch.iter().map(|game| game.id));
      let saved = progress::save(account, &ids);
      with_run(serial, |run| {
         run.sent += batch.len();
         run.rate_limits = 0;
         if let Err(error) = saved {
            run.advice = Some("Badge sent, but local progress could not be saved");
            run.error = Some(error);
         }
         if run.sent >= run.total {
            run.state = State::Completed;
            run.token.clear();
         }
      });
      return;
   }

   // A write that never left keeps the batch.
   if matches!(status, Err(traffic::Error::Cancelled)) { return; }
   with_run(serial, |run| {
      // A paused run keeps a rate-limited batch for the resume. Any other failure
      // may have been received, so it ends the run as it would have otherwise.
      let paused_and_unsure = run.state == State::Paused && !matches!(status, Err(traffic::Error::Limited(_)));
      if run.state != State::Running && !paused_and_unsure { return; }
      if matches!(status, Err(traffic::Error::Limited(_))) && run.rate_limits < MAX_RATE_LIMITS {
         run.rate_limits += 1;
         return;
      }
      run.state = State::Failed;
      run.token.clear();
      run.failed = batch.len();
      run.advice = Some("Check Discord connection and retry the badge");
      run.error = Some(match status {
         Ok(status) => format!("science endpoint returned HTTP {status}"),
         Err(error) => error.to_string(),
      });
   });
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
      let batches = run.total.saturating_sub(run.sent).div_ceil(BATCH_SIZE) as u64;
      Some(Snapshot {
         state: run.state,
         number: run.sent,
         total: run.total,
         failed: run.failed,
         advice: run.advice,
         error: run.error.clone(),
         eta_seconds: (run.state == State::Running).then_some((batches * BATCH_PACE_MS).div_ceil(1_000)),
         progress: run.sent as f32 / run.total as f32,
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
         h.replies = [(200, r#"{"analytics_token":"token"}"#.to_owned()),
            (200, CATALOG.with_borrow(Clone::clone))].into();
      });
      start(requested)
   }
   /// Statuses for the writes that follow the two loading answers.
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
   fn a_short_catalog_starts_no_run() {
      setup();
      catalog(2);
      assert_eq!(run(begin(3)).unwrap_err(), "catalog has only 2 new titles");
      assert!(!present());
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
      host::with(|h| h.storage.clear());
      run(begin(1)).unwrap();
      answer(&[429, 429, 429, 429]);
      for _ in 0..4 {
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
