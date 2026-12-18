"""Run the actual session manager with local host stubs. Never contact Discord."""
from pathlib import Path
import os
import subprocess

root = Path(__file__).resolve().parents[1]
source = (root / "plugin/src/sessions.rs").read_text()
fixture = r'''
#![allow(dead_code, unused_imports)]
extern crate self as sunbird_sdk;
use std::cell::{Cell, RefCell};
#[derive(Clone)]
struct Options { hide_activity: bool, play_session_tail: f64, play_sound: bool }
impl Options { fn load() -> Self { OPTIONS.with_borrow(Clone::clone) } }
struct Active { id: String, name: String, kind: quest::Kind, started: bool, done: bool }
mod quest { #[derive(PartialEq)] pub enum Kind { Game, Stream, Unsupported } }
thread_local! {
 static OPTIONS: RefCell<Options> = const { RefCell::new(Options { hide_activity: true, play_session_tail: 2.0, play_sound: true }) };
 static ACTIVE: RefCell<Vec<Active>> = RefCell::new(Vec::new());
 static RUNNING: Cell<bool> = const { Cell::new(true) };
 static CLOCK: Cell<u64> = const { Cell::new(1000) };
 static USER: Cell<Option<u64>> = const { Cell::new(Some(11)) };
 static EVENTS: RefCell<Vec<&'static str>> = RefCell::new(Vec::new());
 static REJECT: Cell<bool> = const { Cell::new(false) };
 static PAUSED: Cell<bool> = const { Cell::new(false) };
}
fn current_user() -> Option<u64> { USER.get() }
fn running() -> bool { RUNNING.get() }
fn now() -> u64 { CLOCK.get() }
fn jitter(_: u64) -> u64 { 0 }
fn paused(_: &str, _: &str) -> bool { PAUSED.get() }
fn game_active(id: &str, account: u64) -> bool {
 RUNNING.get() && USER.get() == Some(account) && ACTIVE.with_borrow(|a|
 a.iter().any(|a| a.id == id && a.started && !a.done && !PAUSED.get()))
}
fn log(_: sunbird::plugin::log::Level, _: &str) {}
pub const USER_SETTINGS: &str = "settings";
pub struct UserSettings;
impl UserSettings {
 pub fn new(_: &[u8]) -> Self { Self }
 pub fn shows_current_game(&self) -> Option<bool> { Some(true) }
}
mod sunbird { pub mod plugin {
 pub mod log { pub enum Level { Warn } }
 pub mod host { pub async fn sleep(_: u32) {} }
 pub mod stores {
  pub enum Cell { Blob(Vec<u8>) }
  pub struct Rows { pub rows: Vec<Vec<Cell>> }
  pub async fn sql(_: String, _: Vec<String>) -> Result<Rows, ()> { Ok(Rows { rows: vec![vec![Cell::Blob(vec![])]] }) }
 }
 pub mod discord_write {
  pub struct ActivitySuppression;
  pub struct GameSession;
  impl Drop for ActivitySuppression { fn drop(&mut self) { crate::EVENTS.with_borrow_mut(|e| e.push("restore")); } }
  impl Drop for GameSession { fn drop(&mut self) { crate::EVENTS.with_borrow_mut(|e| e.push("close")); } }
  pub fn suppress_game_activity(_: bool) -> Result<ActivitySuppression, String> {
   crate::EVENTS.with_borrow_mut(|e| e.push("hide")); Ok(ActivitySuppression)
  }
  pub async fn start_game_session(_: u64) -> Result<GameSession, String> {
   crate::EVENTS.with_borrow_mut(|e| e.push("start"));
   if crate::REJECT.get() { Err("unavailable".into()) } else { Ok(GameSession) }
  }
 }
 pub mod ui {
  pub enum Sound { Complete, QueueComplete }
  pub struct Error;
  impl Error { pub fn name(&self) -> &str { "failed" } }
  pub fn play_sound(sound: Sound) -> Result<(), Error> {
   crate::EVENTS.with_borrow_mut(|e| e.push(match sound { Sound::Complete => "tone", Sound::QueueComplete => "queue" })); Ok(())
  }
 }
}}
fn run(future: impl std::future::Future<Output = ()>) {
 use std::task::{Context, Poll, Wake, Waker};
 struct Noop; impl Wake for Noop { fn wake(self: std::sync::Arc<Self>) {} }
 let waker = Waker::from(std::sync::Arc::new(Noop));
 let mut cx = Context::from_waker(&waker);
 let mut future = std::pin::pin!(future);
 assert!(matches!(future.as_mut().poll(&mut cx), Poll::Ready(())));
}
fn setup() { ACTIVE.set(vec![Active { id: "q".into(), name: "q".into(), kind: quest::Kind::Game, started: true, done: false }]); }
fn events() -> Vec<&'static str> { EVENTS.with_borrow(Clone::clone) }
#[test]
fn tail_holds_presence_without_progress_then_closes_and_restores() {
 setup(); run(sessions::prepare("q", 123, 11));
 assert_eq!(events(), ["hide", "start"]);
 ACTIVE.with_borrow_mut(|a| a[0].done = true);
 sessions::completed("q"); run(sessions::sync());
 assert_eq!(events(), ["hide", "start", "tone", "queue"]);
 CLOCK.set(49_000); run(sessions::sync());
 assert_eq!(events(), ["hide", "start", "tone", "queue", "close", "restore"]);
 run(sessions::sync()); assert_eq!(events().len(), 6);
}
#[test]
fn stop_releases_tail_and_privacy_immediately() {
 setup(); run(sessions::prepare("q", 123, 11)); sessions::completed("q");
 RUNNING.set(false); sessions::clear();
 assert_eq!(events(), ["hide", "start", "tone", "close", "restore"]);
}
#[test]
fn pause_releases_running_presence_and_disabled_sound_stays_silent() {
 setup(); OPTIONS.with_borrow_mut(|o| o.play_sound = false);
 run(sessions::prepare("q", 123, 11)); PAUSED.set(true); run(sessions::sync());
 assert_eq!(events(), ["hide", "start", "close", "restore"]);
 sessions::completed("q"); assert_eq!(events().len(), 4);
}
#[test]
fn account_switch_after_settings_read_never_starts_presence() {
 setup(); USER.set(Some(22)); run(sessions::prepare("q", 123, 11));
 assert!(events().is_empty());
}
#[test]
fn unavailable_ipc_is_not_retried_each_heartbeat() {
 setup(); REJECT.set(true);
 run(sessions::prepare("q", 123, 11)); run(sessions::prepare("q", 123, 11));
 assert_eq!(events(), ["hide", "start"]);
 sessions::clear(); assert_eq!(events(), ["hide", "start", "restore"]);
}
#[test]
fn zero_tail_closes_immediately_and_option_change_restores_privacy() {
 setup(); run(sessions::prepare("q", 123, 11));
 OPTIONS.with_borrow_mut(|o| { o.hide_activity = false; o.play_session_tail = 0.0; });
 run(sessions::sync()); assert_eq!(events(), ["hide", "start", "restore"]);
 sessions::completed("q"); assert_eq!(events(), ["hide", "start", "restore", "close", "tone"]);
}
'''
build = root / "cache/session-regression"
build.mkdir(parents=True, exist_ok=True)
(build / "sessions.rs").write_text(source)
(build / "test.rs").write_text(fixture + '\nmod sessions;\n')
subprocess.run([os.environ.get("RUSTC", "rustc"), "--edition=2024", "--test", str(build / "test.rs"), "-o", str(build / "tests")], check=True)
subprocess.run([str(build / "tests")], check=True)
