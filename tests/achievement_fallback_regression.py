"""Exercise the disabled-achievement-bypass terminal path without Discord."""
from pathlib import Path
import os
import subprocess

root = Path(__file__).resolve().parents[1]
source = (root / "plugin/src/lib.rs").read_text()

def section(text, start, end):
    return text[text.index(start):text.index(end)]

active = section(source, "#[derive(Clone)]\nstruct Active", "thread_local! {")
done = section(source, "fn done(", "fn status_text(")
fallback = section(source, "async fn achievement_fallback(", "fn game_active(")

fixture = r'''
#![allow(dead_code, unused_imports)]
use std::cell::{Cell, RefCell};
thread_local! {
    static ACTIVE: RefCell<Vec<Active>> = const { RefCell::new(Vec::new()) };
    static RUNNING: Cell<bool> = const { Cell::new(true) };
    static CLOCK: Cell<u64> = const { Cell::new(1_000) };
    static BYPASS_HINT_UNTIL: Cell<u64> = const { Cell::new(0) };
    static FAILURE_CUES: Cell<u32> = const { Cell::new(0) };
}
const BYPASS_HINT_MS: u64 = 120_000;
fn now() -> u64 { CLOCK.get() }
enum Level { Warn }
fn log(_: Level, _: &str) {}
fn tick_active() -> bool { RUNNING.get() }
fn current_user() -> Option<u64> { Some(11) }
fn toast(_: &str) {}
fn short_name(name: &str, _: usize) -> String { name.to_owned() }
fn store(active: Active) {
    ACTIVE.with_borrow_mut(|items| {
        if let Some(slot) = items.iter_mut().find(|item| item.id == active.id) {
            *slot = active;
        }
    });
}
mod sessions {
    pub fn completed(_: &str) {}
    pub fn failed() { crate::FAILURE_CUES.set(crate::FAILURE_CUES.get() + 1); }
}
mod achievement {
    pub async fn bypass(_: &str, _: &str, _: i64) -> Result<(), String> { Ok(()) }
}
struct Options { achievement_bypass: bool, notify: bool }
impl Options { fn load() -> Self { Self { achievement_bypass: false, notify: false } } }
mod quest {
    #[derive(Clone, Copy, PartialEq, Eq)]
    pub enum Kind { Video, Activity, Achievement, Game, Stream, Unsupported }
    #[derive(Clone, Copy, Default)]
    pub struct Orbs;
}
mod variety {
    #[derive(Clone)]
    pub struct Game { pub id: u64, pub name: String }
}
'''
test = r'''
fn run(future: impl std::future::Future<Output = ()>) {
    let mut future = std::pin::pin!(future);
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    assert!(std::future::Future::poll(future.as_mut(), &mut cx).is_ready());
}
fn setup() -> Active {
    let item = Active {
        id: "werewolf".into(), name: "Werewolf".into(), key: "ACHIEVEMENT_IN_ACTIVITY".into(),
        target: 1, app_id: Some("123".into()), kind: quest::Kind::Achievement,
        started: true, progress: 0, next_due: 0, last_post: 0, video_suspended_at: None, failures: 5,
        done: false, completed: false, claimed: false, orbs: Default::default(), sealed: None,
        claim_attempted: false,
        bypass_tried: false, note: String::new(),
    };
    ACTIVE.set(vec![item.clone()]);
    item
}
#[test]
fn disabled_bypass_marks_the_achievement_failed_and_shows_the_hint() {
    let item = setup();
    run(achievement_fallback(&item, false, "heartbeat credited nothing"));
    let next = ACTIVE.with_borrow(|items| items[0].clone());
    assert!(next.done, "the quest must leave the active lane");
    assert!(!next.completed);
    assert!(next.note.contains("turn off achievement bypass"), "note: {}", next.note);
    assert!(!next.note.contains("enable the achievement bypass"));
    assert_eq!(FAILURE_CUES.get(), 1);
}
#[test]
fn an_unchanged_numeric_heartbeat_value_consumes_retries() {
    let active = setup();
    let mut next = active.clone();
    apply_heartbeat_progress(&mut next, &active, Some(0));
    assert_eq!(next.progress, 0);
    assert_eq!(next.failures, active.failures + 1);

    let mut progressed = active.clone();
    apply_heartbeat_progress(&mut progressed, &active, Some(1));
    assert_eq!(progressed.progress, 1);
    assert_eq!(progressed.failures, 0);
}
'''
output = root / "cache/achievement-fallback-tests"
output.mkdir(parents=True, exist_ok=True)
rs = output / "achievement_fallback.rs"
rs.write_text(fixture + active + done + fallback + test)
rustc = os.environ.get("RUSTC", "rustc")
subprocess.run([rustc, "--edition=2024", "--test", str(rs), "-o", str(output / "achievement-fallback-tests")], check=True)
raise SystemExit(subprocess.run([str(output / "achievement-fallback-tests"), "--nocapture"]).returncode)
