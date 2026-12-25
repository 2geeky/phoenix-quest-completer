"""Exercise the desktop-play code with host stubs. Never contact Discord."""
from pathlib import Path
import os
import subprocess

root = Path(__file__).resolve().parents[1]
lib = (root / "plugin/src/lib.rs").read_text()
quest = (root / "plugin/src/quest.rs").read_text()
traffic = (root / "plugin/src/traffic.rs").read_text()

def section(text, start, end):
    return text[text.index(start):text.index(end)]

fixture = r'''
#![allow(dead_code, unused_imports)]
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
thread_local! {
    static RUNNING: Cell<bool> = const { Cell::new(true) };
    static TEST_USER: Cell<Option<u64>> = const { Cell::new(Some(11)) };
    static ACTIVE: RefCell<Vec<Active>> = RefCell::new(Vec::new());
    static PAUSED: RefCell<Vec<String>> = RefCell::new(Vec::new());
    static WRITES: RefCell<Vec<Write>> = RefCell::new(Vec::new());
    static REPLIES: RefCell<VecDeque<Response>> = RefCell::new(VecDeque::new());
    static DURING_PACE: Cell<u8> = const { Cell::new(0) };
    static SWITCH_ON_REPLY: Cell<bool> = const { Cell::new(false) };
    static BYPASS_HINT_UNTIL: Cell<u64> = const { Cell::new(0) };
    static FAILURE_CUES: Cell<u32> = const { Cell::new(0) };
}
const MAX_FAILURES: u32 = 5;
const BYPASS_HINT_MS: u64 = 120_000;
fn current_user() -> Option<u64> { TEST_USER.get() }
fn now() -> u64 { 1_000 }
enum Level { Warn }
fn log(_: Level, _: &str) {}
fn tick_active() -> bool { RUNNING.get() }
fn jitter(_: u64) -> u64 { 0 }
fn toast(_: &str) {}
mod sessions {
    pub async fn prepare(_: &str, _: u64, _: u64) {}
    pub fn completed(_: &str) {}
    pub fn failed() { crate::FAILURE_CUES.set(crate::FAILURE_CUES.get() + 1); }
}
struct Options { notify: bool }
impl Options { fn load() -> Self { Self { notify: false } } }
#[derive(Clone, Copy)]
pub enum WriteMethod { Post }
struct Write { method: WriteMethod, path: String, body: Option<String> }
pub struct Response { status: u16, progress: quest::Progress }
struct RequestError;
impl RequestError { fn name(&self) -> &str { "transport" } }
mod sunbird { pub mod plugin { pub mod host {
    pub fn current_user() -> Option<u64> { crate::current_user() }
}}}
async fn pace() {
    match DURING_PACE.get() {
        1 => RUNNING.set(false),
        2 => PAUSED.set(vec!["quest".to_owned()]),
        3 => TEST_USER.set(Some(22)),
        _ => {},
    }
}
async fn send(write: Write) -> Result<Response, RequestError> {
    WRITES.with_borrow_mut(|writes| writes.push(write));
    if SWITCH_ON_REPLY.get() { TEST_USER.set(Some(22)); }
    Ok(REPLIES.with_borrow_mut(|replies| replies.pop_front()).unwrap_or(Response {
        status: 200, progress: quest::Progress { value: Some(0), completed: false, status: 200 },
    }))
}
fn run(future: impl std::future::Future<Output = ()>) {
    let mut future = std::pin::pin!(future);
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    assert!(std::future::Future::poll(future.as_mut(), &mut cx).is_ready());
}
fn setup() -> Active {
    let item = Active {
        id: "quest".into(), name: "game".into(), key: "PLAY_ON_DESKTOP".into(),
        target: 120, app_id: Some("123".into()), kind: quest::Kind::Game,
        started: true, opened: false, progress: 0, next_due: 0, last_post: 0, video_suspended_at: None, failures: 0,
        done: false, completed: false, earlier: false, claimed: false, orbs: quest::Orbs::default(), sealed: None,
        claim_attempted: false,
        bypass_tried: false, note: String::new(),
    };
    ACTIVE.set(vec![item.clone()]);
    item
}
fn reply(value: i64, completed: bool, status: u16) {
    REPLIES.with_borrow_mut(|replies| replies.push_back(Response {
        status, progress: quest::Progress { value: Some(value), completed, status },
    }));
}
fn queued() -> Active { ACTIVE.with_borrow(|items| items[0].clone()) }
'''
quest_stub = r'''
    use super::{Response, WriteMethod, current_user};
    use super::send_once;
    fn parse_progress(response: &Response, key: &str, fallbacks: &[&str]) -> Progress {
        assert_eq!(key, "PLAY_ON_DESKTOP");
        assert!(fallbacks.is_empty(), "another task must not credit desktop play");
        response.progress.clone()
    }
'''
tests = r'''
mod host { pub use super::sunbird::plugin::*; pub use super::sunbird::plugin::host as runtime; }
#[test]
fn desktop_play_sends_only_the_selected_application_without_a_channel() {
    let active = setup();
    reply(30, false, 200);
    run(play_game(active, 1_000));
    WRITES.with_borrow(|writes| {
        assert_eq!(writes.len(), 1);
        assert_eq!(writes[0].path, "/quests/quest/heartbeat");
        assert_eq!(writes[0].body.as_deref(), Some(r#"{"application_id":"123","terminal":false}"#));
    });
    let next = queued();
    assert_eq!(next.progress, 30);
    assert_eq!(next.next_due, 61_000);
    assert!(!next.completed);
}
#[test]
fn opening_heartbeat_without_credit_is_not_a_failure() {
    let active = setup();
    reply(0, false, 200);
    run(play_game(active, 1_000));
    assert_eq!(queued().failures, 0);
    reply(0, false, 200);
    run(play_game(queued(), 61_000));
    assert_eq!(queued().failures, 1);
    // A released slot opens a new session, so its first beat is free again.
    let mut released = queued();
    released.failures = 0;
    released.pause_slot(61_000);
    released.start_slot(121_000);
    ACTIVE.set(vec![released.clone()]);
    reply(0, false, 200);
    run(play_game(released, 121_000));
    assert_eq!(queued().failures, 0);
}
#[test]
fn target_without_server_completion_does_not_complete_or_run_forever() {
    let active = setup();
    reply(120, false, 200);
    run(play_game(active, 1_000));
    for i in 1..=MAX_FAILURES {
        reply(120, false, 200);
        run(play_game(queued(), 1_000 + u64::from(i) * 60_000));
        assert!(!queued().completed);
    }
    assert!(queued().done);
    assert!(queued().note.contains("did not confirm"));
    assert_eq!(FAILURE_CUES.get(), 1);
}
#[test]
fn server_completion_sends_a_terminal_beat_and_finishes() {
    let active = setup();
    reply(120, true, 200);
    run(play_game(active, 1_000));
    assert!(queued().completed);
    assert!(queued().done);
    WRITES.with_borrow(|writes| {
        assert_eq!(writes.len(), 2);
        assert_eq!(writes[1].body.as_deref(), Some(r#"{"application_id":"123","terminal":true}"#));
    });
}
#[test]
fn queued_heartbeat_is_cancelled_after_stop_pause_or_account_switch() {
    for mode in [1, 2, 3] {
        RUNNING.set(true); TEST_USER.set(Some(11)); PAUSED.set(Vec::new());
        let active = setup();
        DURING_PACE.set(mode);
        run(play_game(active, 1_000));
        assert!(WRITES.with_borrow(Vec::is_empty));
        assert!(!queued().completed);
    }
}
#[test]
fn response_from_an_old_account_does_not_update_the_queue() {
    let active = setup();
    reply(120, true, 200);
    SWITCH_ON_REPLY.set(true);
    run(play_game(active, 1_000));
    assert_eq!(queued().progress, 0);
    assert!(!queued().completed);
    assert_eq!(WRITES.with_borrow(Vec::len), 1);
}
#[test]
fn rejected_heartbeat_does_not_count_progress() {
    let active = setup();
    reply(120, true, 401);
    run(play_game(active, 1_000));
    assert_eq!(queued().progress, 0);
    assert!(!queued().completed);
    assert!(queued().note.contains("401"));
}
#[test]
fn missing_application_never_sends_a_heartbeat() {
    let mut active = setup();
    active.app_id = None;
    run(play_game(active, 1_000));
    assert!(WRITES.with_borrow(Vec::is_empty));
    assert!(queued().done);
    assert!(!queued().completed);
}
#[test]
fn task_selection_keeps_its_own_application_and_blocks_console_tasks() {
    let mut quest = quest::Quest {
        id: "quest".into(), name: "game".into(),
        enrolled: true, completed: false, claimed: false, orbs: quest::Orbs::default(),
        tasks: vec![quest::Task { key: "PLAY_ON_DESKTOP".into(), target: 120,
            app_id: Some("123".into()), kind: quest::Kind::Unsupported }],
        progress: Vec::new(), sealed: None,
    };
    let task = quest::pick(&quest).unwrap();
    assert_eq!(task.app_id.as_deref(), Some("123"));
    assert_eq!(task.kind, quest::Kind::Game);
    for key in ["PLAY_ON_XBOX", "PLAY_ON_PLAYSTATION", "PLAY_UNKNOWN"] {
        quest.tasks[0].key = key.into();
        assert_eq!(quest::pick(&quest).unwrap().kind, quest::Kind::Unsupported);
    }
}
'''
active = section(lib, "#[derive(Clone)]\nstruct Active", "thread_local! {")
state = section(lib, "fn store(", "fn status_text(")
paused = section(lib, "fn paused(", "fn pause_slot_stamp(")
play = section(lib, "fn short_name(", "fn scan_line(") + section(lib, "fn game_active(", "async fn process(")
types = section(quest, "#[derive(Clone, Debug)]\npub struct Task", "#[derive(Clone, Debug)]\npub struct Claim")
blocked = section(quest, "const BLOCKED:", "fn non_null(")
selection = section(quest, "fn blocked(", "/// A JSON string for")
quoted = section(quest, "fn quoted(", "/// Accepts `quest`;")
request = section(quest, "pub async fn play(", "fn parse_claim(")
send_once = section(traffic, "pub async fn send_once(", "/// Discord's own")
fail = section(lib, "fn fail(", "/// One quest's work")
output = root / "cache/play-tests"
output.mkdir(parents=True, exist_ok=True)
rs = output / "play.rs"
rs.write_text(fixture + active + state + paused + play + fail + send_once
              + "fn remember_cooldown(_: &str, _: &Response) {}\n"
              + "fn permit(_: &str) -> Result<(), String> { Ok(()) }\n"
              + "mod quest {" + quest_stub + types + blocked + selection + quoted + request + "}" + tests)
subprocess.run([os.environ.get("RUSTC", "rustc"), "--edition=2024", "--test", str(rs), "-o", str(output / "play-tests")], check=True)
raise SystemExit(subprocess.run([str(output / "play-tests"), "--nocapture"]).returncode)
