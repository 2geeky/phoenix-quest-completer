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
struct Options { hide_activity: bool, play_session_tail: f64, play_sound: bool, random_delay: f64 }
impl Options { fn load() -> Self { OPTIONS.with_borrow(Clone::clone) } fn current() -> Self { Self::load() } }
struct Active { id: String, name: String, kind: quest::Kind, started: bool, done: bool }
mod quest { #[derive(PartialEq)] pub enum Kind { Game, Stream, Unsupported } }
thread_local! {
 static OPTIONS: RefCell<Options> = const { RefCell::new(Options { hide_activity: true, play_session_tail: 2.0, play_sound: true, random_delay: 0.0 }) };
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
fn random_delay_ms(seconds: f64) -> u64 { if seconds > 0.0 { 7_000 } else { 0 } }
fn paused(_: &str, _: &str) -> bool { PAUSED.get() }
fn game_active(id: &str, account: u64) -> bool {
 RUNNING.get() && USER.get() == Some(account) && ACTIVE.with_borrow(|a|
 a.iter().any(|a| a.id == id && a.started && !a.done && !PAUSED.get()))
}
fn log(_: sunbird::plugin::log::Level, _: &str) {}
mod host { pub use super::sunbird::plugin::*; pub use super::sunbird::plugin::host as runtime; }
mod sunbird { pub mod plugin {
 pub mod log { pub enum Level { Warn } }
 pub mod host { pub async fn sleep(_: u32) { crate::gate(&crate::WAIT_SLEEP).await; } }
 pub mod discord_write {
  use std::rc::Rc;
  pub struct ActivitySuppression { pub account: u64, held: Rc<Guard> }
  pub struct Guard { account: u64 }
  impl Drop for Guard { fn drop(&mut self) { crate::event("restore"); } }
  pub struct GameSession { _protection: Option<Rc<Guard>> }
  impl Drop for GameSession { fn drop(&mut self) { crate::event("close"); } }
  pub async fn suppress_game_activity_for(account: u64) -> Result<ActivitySuppression, String> {
   crate::HIDE_CALLS.with_borrow_mut(|calls| calls.push(account));
   crate::gate(&crate::WAIT_HIDE).await;
   if crate::USER.get() != Some(account) || crate::HIDE_ERROR.get() { return Err("unavailable".into()); }
   let held = crate::HOLDER.with_borrow_mut(|slot| {
    if let Some(held) = slot.upgrade().filter(|held| held.account == account) { return held; }
    crate::event("hide"); let held = Rc::new(Guard { account }); *slot = Rc::downgrade(&held); held
   });
   Ok(ActivitySuppression { account, held })
  }
  async fn start(account: u64, protection: Option<Rc<Guard>>) -> Result<GameSession, String> {
   crate::RPC_CALLS.with_borrow_mut(|calls| calls.push(account));
   crate::event("start");
   crate::gate(&crate::WAIT_RPC).await;
   if crate::USER.get() != Some(account) || crate::REJECT.get() { return Err("unavailable".into()); }
   crate::PUBLICATIONS.with_borrow_mut(|calls| calls.push(account));
   Ok(GameSession { _protection: protection })
  }
  pub async fn start_game_session(_: u64) -> Result<GameSession, String> {
   start(crate::USER.get().ok_or("missing identity")?, None).await
  }
  pub async fn start_game_session_protected(_: u64, held: &ActivitySuppression) -> Result<GameSession, String> {
   if crate::SWITCH_BEFORE_RPC.get() { crate::USER.set(Some(22)); }
   if crate::USER.get() != Some(held.account) { return Err("wrong account".into()); }
   start(held.account, Some(Rc::clone(&held.held))).await
  }
 }
 pub mod ui {
  pub enum Sound { Complete, QueueComplete }
  pub struct Error;
  impl Error { pub fn name(&self) -> &str { "failed" } }
  pub fn play_sound(sound: Sound) -> Result<(), Error> {
   crate::EVENTS.with_borrow_mut(|e| e.push(match sound { Sound::Complete => "tone", Sound::QueueComplete => "queue" })); if crate::AUDIO_ERROR.get() { Err(Error) } else { Ok(()) }
  }
 }
}}
thread_local! {
 static HOLDER: RefCell<std::rc::Weak<sunbird::plugin::discord_write::Guard>> = const { RefCell::new(std::rc::Weak::new()) };
 static WAIT_SLEEP: Cell<bool> = const { Cell::new(false) };
 static WAIT_HIDE: Cell<bool> = const { Cell::new(false) };
 static WAIT_RPC: Cell<bool> = const { Cell::new(false) };
 static HIDE_ERROR: Cell<bool> = const { Cell::new(false) };
 static AUDIO_ERROR: Cell<bool> = const { Cell::new(false) };
 static HIDE_CALLS: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
 static SWITCH_BEFORE_RPC: Cell<bool> = const { Cell::new(false) };
 static RPC_CALLS: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
 static PUBLICATIONS: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
}
fn event(value: &'static str) { let _ = EVENTS.try_with(|e| e.borrow_mut().push(value)); }
async fn gate(flag: &'static std::thread::LocalKey<Cell<bool>>) {
 std::future::poll_fn(|_| if flag.get() { std::task::Poll::Pending } else { std::task::Poll::Ready(()) }).await
}
fn poll(future: std::pin::Pin<&mut impl std::future::Future<Output=()>>) -> bool {
 use std::task::{Context, Wake, Waker};
 struct Noop; impl Wake for Noop { fn wake(self: std::sync::Arc<Self>) {} }
 let waker=Waker::from(std::sync::Arc::new(Noop));
 future.poll(&mut Context::from_waker(&waker)).is_ready()
}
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
fn failed_quest_uses_the_optional_soft_sound() {
 setup(); EVENTS.with_borrow_mut(Vec::clear);
 sessions::failed(); assert_eq!(events(), ["tone"]);
 OPTIONS.with_borrow_mut(|o| o.play_sound = false);
 sessions::failed(); assert_eq!(events(), ["tone"]);
}
#[test]
fn badge_failed_and_finished_use_the_optional_cues() {
 setup(); EVENTS.with_borrow_mut(Vec::clear);
 sessions::badge_failed(); sessions::badge_finished();
 assert_eq!(events(), ["tone", "queue"]);
 OPTIONS.with_borrow_mut(|o| o.play_sound = false);
 sessions::badge_failed(); sessions::badge_finished();
 assert_eq!(events(), ["tone", "queue"]);
}
#[test]
fn activity_start_plays_the_configured_cue() {
 setup(); sessions::started(); assert_eq!(events(), ["tone"]);
 OPTIONS.with_borrow_mut(|o| o.play_sound = false);
 sessions::started(); assert_eq!(events(), ["tone"]);
}
#[test]
fn session_tail_adds_random_delay_after_its_base_duration() {
 setup(); OPTIONS.with_borrow_mut(|o| o.random_delay = 15.0);
 run(sessions::prepare("q", 123, 11));
 ACTIVE.with_borrow_mut(|a| a[0].done = true); sessions::completed("q");
 CLOCK.set(55_999); run(sessions::sync()); assert!(!events().contains(&"close"));
 CLOCK.set(56_000); run(sessions::sync()); assert_eq!(events().iter().filter(|e| **e == "close").count(), 1);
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
 run(sessions::sync()); assert_eq!(events(), ["hide", "start", "close", "restore", "start"]);
 sessions::completed("q"); assert_eq!(events(), ["hide", "start", "close", "restore", "start", "close", "tone"]);
}
#[test]
fn missing_identity_closes_before_restore() {
 setup(); run(sessions::prepare("q",123,11)); USER.set(None); run(sessions::sync());
 assert_eq!(events(),["hide","start","close","restore"]);
}
#[test]
fn account_change_replaces_owner_before_reuse() {
 setup(); run(sessions::prepare("q",123,11)); USER.set(Some(22));
 run(sessions::prepare("q",123,22));
 assert_eq!(events(),["hide","start","close","restore","hide","start"]);
 assert_eq!(PUBLICATIONS.with_borrow(Clone::clone),[11,22]); sessions::clear();
}
#[test]
fn stop_restart_discards_old_acquisition_without_poisoning_new_run() {
 setup(); WAIT_HIDE.set(true); let mut old=Box::pin(sessions::prepare("q",123,11));
 assert!(!poll(old.as_mut())); sessions::clear(); WAIT_HIDE.set(false);
 run(sessions::prepare("q",123,11)); assert!(poll(old.as_mut()));
 assert_eq!(PUBLICATIONS.with_borrow(Clone::clone),[11]); sessions::clear();
 assert_eq!(events().iter().filter(|e| **e=="hide").count(),1);
}
#[test]
fn option_change_rejects_pending_hide() {
 setup(); WAIT_HIDE.set(true); let mut old=Box::pin(sessions::prepare("q",123,11));
 assert!(!poll(old.as_mut())); OPTIONS.with_borrow_mut(|o|o.hide_activity=false);
 run(sessions::sync()); WAIT_HIDE.set(false); assert!(poll(old.as_mut()));
 assert!(PUBLICATIONS.with_borrow(Vec::is_empty)); sessions::clear();
}
#[test]
fn switching_during_hide_publishes_nothing_on_new_account() {
 setup(); WAIT_HIDE.set(true); let mut old=Box::pin(sessions::prepare("q",123,11));
 assert!(!poll(old.as_mut())); USER.set(Some(22)); WAIT_HIDE.set(false);
 assert!(poll(old.as_mut())); assert!(PUBLICATIONS.with_borrow(Vec::is_empty));
 assert_eq!(HIDE_CALLS.with_borrow(Clone::clone),[11]); sessions::clear();
}
#[test]
fn switch_during_rpc_has_zero_wrong_account_publications() {
 setup(); WAIT_RPC.set(true); let mut old=Box::pin(sessions::prepare("q",123,11));
 assert!(!poll(old.as_mut())); USER.set(Some(22)); run(sessions::sync());
 WAIT_RPC.set(false); assert!(poll(old.as_mut()));
 assert!(PUBLICATIONS.with_borrow(Vec::is_empty));
 assert_eq!(RPC_CALLS.with_borrow(Clone::clone),[11]); sessions::clear();
}
#[test]
fn concurrent_same_quest_reserves_only_one_start() {
 setup(); WAIT_RPC.set(true); let mut first=Box::pin(sessions::prepare("q",123,11));
 let mut second=Box::pin(sessions::prepare("q",123,11));
 assert!(!poll(first.as_mut())); assert!(poll(second.as_mut()));
 assert_eq!(events(),["hide","start"]); WAIT_RPC.set(false);
 assert!(poll(first.as_mut())); sessions::clear();
 assert_eq!(events(),["hide","start","close","restore"]);
}
#[test]
fn cancelled_future_releases_reservation_and_allows_retry() {
 setup(); WAIT_HIDE.set(true); let mut first=Box::pin(sessions::prepare("q",123,11));
 assert!(!poll(first.as_mut())); drop(first); WAIT_HIDE.set(false);
 run(sessions::prepare("q",123,11)); assert_eq!(events(),["hide","start"]); sessions::clear();
}
#[test]
fn late_rpc_failure_does_not_mark_replacement_failed() {
 setup(); WAIT_RPC.set(true); let mut old=Box::pin(sessions::prepare("q",123,11));
 assert!(!poll(old.as_mut())); sessions::clear(); REJECT.set(true); WAIT_RPC.set(false);
 assert!(poll(old.as_mut())); REJECT.set(false); run(sessions::prepare("q",123,11));
 assert_eq!(PUBLICATIONS.with_borrow(Clone::clone),[11]); sessions::clear();
}
#[test]
fn stale_sync_failure_cannot_clear_replacement() {
 setup(); WAIT_HIDE.set(true); let mut old=Box::pin(sessions::sync()); assert!(!poll(old.as_mut()));
 sessions::clear(); WAIT_HIDE.set(false); run(sessions::prepare("q",123,11));
 HIDE_ERROR.set(true); assert!(poll(old.as_mut())); HIDE_ERROR.set(false);
 assert_eq!(events(),["hide","start"]); sessions::clear();
}
#[test]
fn failed_hiding_never_falls_back_to_unprotected_presence() {
 setup(); HIDE_ERROR.set(true); run(sessions::prepare("q",123,11));
 assert!(events().is_empty()); assert!(PUBLICATIONS.with_borrow(Vec::is_empty));
 HIDE_ERROR.set(false); sessions::clear(); run(sessions::prepare("q",123,11));
 assert_eq!(events(),["hide","start"]); sessions::clear();
}
#[test]
fn two_sessions_share_protection_in_both_completion_orders() {
 for reverse in [false,true] {
  setup(); ACTIVE.with_borrow_mut(|a| a.push(Active {id:"r".into(),name:"r".into(),kind:quest::Kind::Game,started:true,done:false}));
  WAIT_RPC.set(true); let mut q=Box::pin(sessions::prepare("q",123,11));
  let mut r=Box::pin(sessions::prepare("r",456,11));
  assert!(!poll(q.as_mut())); assert!(!poll(r.as_mut())); WAIT_RPC.set(false);
  if reverse {assert!(poll(r.as_mut()));assert!(poll(q.as_mut()));}
  else {assert!(poll(q.as_mut()));assert!(poll(r.as_mut()));}
  drop(q); drop(r); sessions::clear();
  assert_eq!(events(),["hide","start","start","close","close","restore"]); EVENTS.set(Vec::new());
 }
}
#[test]
fn pause_then_resume_rejects_pending_rpc_and_preserves_new_session() {
 setup(); WAIT_RPC.set(true); let mut old=Box::pin(sessions::prepare("q",123,11));
 assert!(!poll(old.as_mut())); RUNNING.set(false); sessions::clear(); RUNNING.set(true);
 WAIT_RPC.set(false); run(sessions::prepare("q",123,11)); assert!(poll(old.as_mut()));
 assert_eq!(events().iter().filter(|e| **e=="close").count(),1);
 sessions::clear(); assert_eq!(events().iter().filter(|e| **e=="close").count(),2);
}
#[test]
fn hide_off_then_on_during_rpc_does_not_reuse_old_context() {
 setup(); WAIT_RPC.set(true); let mut old=Box::pin(sessions::prepare("q",123,11));
 assert!(!poll(old.as_mut())); OPTIONS.with_borrow_mut(|o|o.hide_activity=false); run(sessions::sync());
 OPTIONS.with_borrow_mut(|o|o.hide_activity=true); run(sessions::sync());
 WAIT_RPC.set(false); assert!(poll(old.as_mut())); run(sessions::prepare("q",123,11));
 sessions::clear(); assert_eq!(events().iter().filter(|e| **e=="close").count(),2);
}
#[test]
fn tail_deadline_survives_hide_transition() {
 setup(); run(sessions::prepare("q",123,11)); ACTIVE.with_borrow_mut(|a|a[0].done=true);
 sessions::completed("q"); OPTIONS.with_borrow_mut(|o|o.hide_activity=false); run(sessions::sync());
 assert!(events().ends_with(&["close","restore","start","queue"]));
 CLOCK.set(49_000); run(sessions::sync()); assert_eq!(events().last(),Some(&"close")); sessions::clear();
}
#[test]
fn audio_error_does_not_prevent_cleanup_or_next_operation() {
 setup(); AUDIO_ERROR.set(true); run(sessions::prepare("q",123,11));
 sessions::completed("q"); sessions::clear(); assert!(events().ends_with(&["tone","close","restore"]));
 run(sessions::prepare("q",123,11)); assert!(events().ends_with(&["hide","start"])); sessions::clear();
}
#[test]
fn per_quest_pause_during_rpc_does_not_replace_resumed_session() {
 setup(); WAIT_RPC.set(true); let mut old=Box::pin(sessions::prepare("q",123,11));
 assert!(!poll(old.as_mut())); PAUSED.set(true); run(sessions::sync());
 PAUSED.set(false); WAIT_RPC.set(false); run(sessions::prepare("q",123,11));
 assert!(poll(old.as_mut())); assert_eq!(events().iter().filter(|e| **e=="close").count(),1);
 sessions::clear(); assert_eq!(events().iter().filter(|e| **e=="close").count(),2);
}
#[test]
fn late_acquisition_releases_its_guard_without_waiting_for_another_tick() {
 setup(); WAIT_HIDE.set(true); let mut old=Box::pin(sessions::prepare("q",123,11));
 assert!(!poll(old.as_mut())); sessions::clear(); WAIT_HIDE.set(false);
 assert!(poll(old.as_mut())); assert_eq!(events(),["hide","restore"]);
}
#[test]
fn old_queue_cue_cannot_sound_in_same_account_restart() {
 setup(); ACTIVE.with_borrow_mut(|a|a[0].done=true); sessions::completed("q");
 WAIT_SLEEP.set(true); let mut old=Box::pin(sessions::sync()); assert!(!poll(old.as_mut()));
 sessions::clear(); run(sessions::prepare("q",123,11)); WAIT_SLEEP.set(false);
 assert!(poll(old.as_mut())); assert!(!events().contains(&"queue")); sessions::clear();
}
#[test]
fn completed_pending_quest_cannot_clear_an_unrelated_session() {
 setup(); WAIT_HIDE.set(true); let mut old=Box::pin(sessions::prepare("q",123,11));
 assert!(!poll(old.as_mut())); WAIT_HIDE.set(false);
 ACTIVE.with_borrow_mut(|a| {a[0].done=true; a.push(Active {id:"r".into(),name:"r".into(),kind:quest::Kind::Game,started:true,done:false});});
 run(sessions::prepare("r",456,11)); assert!(poll(old.as_mut()));
 assert_eq!(events(),["hide","start"]);
 sessions::clear(); assert!(events().ends_with(&["close","restore"]));
}
#[test]
fn concurrent_acquisitions_share_guard_in_both_return_orders() {
 for reverse in [false,true] {
  setup(); ACTIVE.with_borrow_mut(|a| a.push(Active {id:"r".into(),name:"r".into(),kind:quest::Kind::Game,started:true,done:false}));
  WAIT_HIDE.set(true); let mut q=Box::pin(sessions::prepare("q",123,11));
  let mut r=Box::pin(sessions::prepare("r",456,11));
  assert!(!poll(q.as_mut())); assert!(!poll(r.as_mut())); WAIT_HIDE.set(false);
  if reverse {assert!(poll(r.as_mut()));assert!(poll(q.as_mut()));}
  else {assert!(poll(q.as_mut()));assert!(poll(r.as_mut()));}
  drop(q); drop(r); assert_eq!(events(),["hide","start","start"]);
  sessions::clear(); assert_eq!(events(),["hide","start","start","close","close","restore"]);
  EVENTS.set(Vec::new());
 }
}
#[test]
fn switch_between_acquisition_and_rpc_is_rejected_before_publication_attempt() {
 setup(); SWITCH_BEFORE_RPC.set(true); run(sessions::prepare("q",123,11));
 assert!(RPC_CALLS.with_borrow(Vec::is_empty)); assert!(PUBLICATIONS.with_borrow(Vec::is_empty));
 sessions::clear(); assert_eq!(events(),["hide","restore"]);
}
#[test]
fn delayed_hiding_callback_invalidates_pending_rpc_even_if_option_returns_to_same_value() {
 setup(); WAIT_RPC.set(true); let mut old=Box::pin(sessions::prepare("q",123,11));
 assert!(!poll(old.as_mut()));
 OPTIONS.with_borrow_mut(|o|o.hide_activity=false);
 OPTIONS.with_borrow_mut(|o|o.hide_activity=true);
 run(Callback::setting_changed(OptionsKey::HideActivity, Options::load()));
 WAIT_RPC.set(false); assert!(poll(old.as_mut()));
 assert_eq!(events().iter().filter(|e| **e=="close").count(),1,
    "pending RPC survived an observed hiding change");
 sessions::clear();
}
#[test]
fn hiding_callback_closes_live_tail_before_restore_and_keeps_deadline() {
 setup(); run(sessions::prepare("q",123,11)); ACTIVE.with_borrow_mut(|a|a[0].done=true); sessions::completed("q"); CLOCK.set(20_000);
 run(Callback::setting_changed(OptionsKey::HideActivity, Options::load()));
 assert_eq!(events(),["hide","start","tone","close","restore","hide","start","queue"]);
 CLOCK.set(49_000); run(sessions::sync());
 assert!(events().ends_with(&["close","restore"])); sessions::clear();
}
#[test]
fn hiding_callback_invalidates_pending_acquisition_and_allows_retry() {
 setup(); WAIT_HIDE.set(true); let mut old=Box::pin(sessions::prepare("q",123,11));
 assert!(!poll(old.as_mut()));
 let mut callback=Box::pin(Callback::setting_changed(OptionsKey::HideActivity, Options::load()));
 assert!(!poll(callback.as_mut())); WAIT_HIDE.set(false);
 assert!(poll(old.as_mut())); assert!(RPC_CALLS.with_borrow(Vec::is_empty));
 assert!(poll(callback.as_mut())); run(sessions::prepare("q",123,11));
 assert_eq!(RPC_CALLS.with_borrow(Vec::len),1); sessions::clear();
}

#[test]
fn hiding_callback_after_account_change_does_not_reopen_previous_tail() {
 setup(); run(sessions::prepare("q",123,11));
 ACTIVE.with_borrow_mut(|a|a[0].done=true); sessions::completed("q");
 USER.set(Some(22));
 run(Callback::setting_changed(OptionsKey::HideActivity, Options::load()));
 assert_eq!(PUBLICATIONS.with_borrow(Clone::clone),[11]);
 assert_eq!(RPC_CALLS.with_borrow(Clone::clone),[11]);
 sessions::clear();
}

'''
build = root / "cache/session-regression"
build.mkdir(parents=True, exist_ok=True)
(build / "sessions.rs").write_text(source)
lib = (root / "plugin/src/lib.rs").read_text()
callback = lib[lib.index("   async fn setting_changed("):lib.index("   async fn ui_event(")]
(build / "test.rs").write_text(fixture + '\nmod sessions;\n' +
    '#[derive(PartialEq)] enum OptionsKey { HideActivity, RandomDelayOn, SessionTailOn }\nfn define_settings() {}\nstruct Callback; impl Callback {\n' + callback + '}\n')
subprocess.run([os.environ.get("RUSTC", "rustc"), "--edition=2024", "--test", str(build / "test.rs"), "-o", str(build / "tests")], check=True, timeout=60)
subprocess.run([str(build / "tests")], check=True, timeout=60)
