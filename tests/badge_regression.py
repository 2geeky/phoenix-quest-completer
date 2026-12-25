"""Exercise the badge run against local host stubs."""
from pathlib import Path
import json
import os
import subprocess

root = Path(__file__).resolve().parents[1]
source = (root / "plugin/src/badge.rs").read_text()
source = source[source.index("use std::"):]

fixture = r'''
#![allow(dead_code, unused_imports)]
use std::{cell::{Cell, RefCell}, collections::{HashSet, VecDeque}, future::Future, pin::Pin, task::{Context, Poll, Waker}};

#[derive(Clone)]
pub enum Value { Text(String), Number(i64), List(Vec<Value>), Map(Vec<(&'static str, Value)>) }
impl Value {
    fn parse(body: &str) -> Option<Self> {
        match body {
            "catalog" => Some(CATALOG.with_borrow(Clone::clone)),
            "identity" => Some(Value::Map(vec![("analytics_token", Value::Text("token".into()))])),
            _ => None,
        }
    }
    fn get(&self, key: &str) -> Option<Self> { match self { Self::Map(m) => m.iter().find(|p| p.0 == key).map(|p| p.1.clone()), _ => None } }
    fn items(&self) -> Vec<Self> { match self { Self::List(l) => l.clone(), _ => Vec::new() } }
    fn text(&self) -> Option<String> { match self { Self::Text(t) => Some(t.clone()), _ => None } }
    fn integer(&self) -> Option<i64> { match self { Self::Number(n) => Some(*n), _ => None } }
}
mod sunbird { pub mod plugin {
    pub mod json { pub use crate::Value; }
    pub mod discord {
        pub struct Response { pub status: u16, pub body: String }
        #[derive(Debug)] pub struct Error;
        impl Error { pub fn name(&self) -> &'static str { "network" } }
        pub async fn get(_: String) -> Result<Response, Error> { Ok(Response { status: 200, body: "identity".into() }) }
    }
    pub mod discord_write { pub enum WriteMethod { Post } }
    pub mod http {
        pub enum Method { Get }
        pub struct Request { pub method: Method, pub url: String, pub headers: Vec<(String, String)>, pub body: Option<Vec<u8>> }
        pub struct Response { pub status: u16, pub body: Vec<u8> }
        pub async fn fetch(_: Request) -> Result<Response, String> {
            crate::gate(&crate::WAIT_CATALOG).await;
            Ok(Response { status: 200, body: b"catalog".to_vec() })
        }
    }
}}
thread_local! {
    static CATALOG: RefCell<Value> = RefCell::new(Value::List(Vec::new()));
    static STATUSES: RefCell<VecDeque<u16>> = const { RefCell::new(VecDeque::new()) };
    static BODIES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static SAVED: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
    static SOUNDS: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
    static USER: Cell<Option<u64>> = const { Cell::new(Some(7)) };
    static WAIT_CATALOG: Cell<bool> = const { Cell::new(false) };
    static WAIT_SEND: Cell<bool> = const { Cell::new(false) };
}
fn current_user() -> Option<u64> { USER.get() }
fn now() -> u64 { 10_000_000 }
mod progress {
    pub fn load(_: u64) -> Vec<u64> { crate::SAVED.with_borrow(Clone::clone) }
    pub fn save(_: u64, ids: &[u64]) -> Result<(), String> { crate::SAVED.set(ids.to_vec()); Ok(()) }
}
mod sessions {
    pub fn badge_failed() { crate::SOUNDS.with_borrow_mut(|s| s.push("failed")); }
    pub fn badge_finished() { crate::SOUNDS.with_borrow_mut(|s| s.push("finished")); }
}
mod traffic {
    use crate::sunbird::plugin::{discord::Response, discord_write::WriteMethod};
    pub async fn send_once(_: u64, _: WriteMethod, path: &str, body: Option<String>, active: impl Fn() -> bool) -> Result<Response, String> {
        assert_eq!(path, "/science");
        if !active() { return Err("task stopped".into()); }
        crate::BODIES.with_borrow_mut(|b| b.push(body.unwrap()));
        crate::gate(&crate::WAIT_SEND).await;
        Ok(Response { status: crate::STATUSES.with_borrow_mut(|s| s.pop_front()).unwrap_or(204), body: String::new() })
    }
}
async fn gate(flag: &'static std::thread::LocalKey<Cell<bool>>) {
    std::future::poll_fn(|_| if flag.get() { Poll::Pending } else { Poll::Ready(()) }).await
}
fn poll<T>(future: Pin<&mut impl Future<Output = T>>) -> Poll<T> { future.poll(&mut Context::from_waker(Waker::noop())) }
fn ready<T>(future: impl Future<Output = T>) -> T {
    match poll(std::pin::pin!(future)) { Poll::Ready(value) => value, Poll::Pending => panic!("pending") }
}
'''

tests = r'''
mod host { pub use super::sunbird::plugin::*; }
fn title(id: u64, os: &str) -> Value {
    Value::Map(vec![
        ("id", Value::Text(id.to_string())), ("name", Value::Text(format!("Game \"{id}\""))),
        ("executables", Value::List(vec![Value::Map(vec![
            ("os", Value::Text(os.into())), ("name", Value::Text(format!("bin/{id}.exe")))])])),
    ])
}
fn catalog(count: u64) { CATALOG.set(Value::List((1..=count).map(|id| title(id, "win32")).collect())); }
fn sent() -> usize { BODIES.with_borrow(Vec::len) }
fn view() -> Snapshot { snapshot().unwrap() }

#[test]
fn requested_count_is_bounded() {
    assert_eq!(requested_games(500), Ok(500));
    assert!(requested_games(0).is_err() && requested_games(501).is_err() && requested_games(-1).is_err());
}

#[test]
fn a_run_skips_saved_duplicate_and_non_windows_titles_and_sends_batches_of_fifty() {
    let mut entries = vec![title(1, "win32"), title(2, "darwin"), title(3, "win32"), title(3, "win32")];
    entries.extend((4..=70).map(|id| title(id, "win32")));
    CATALOG.set(Value::List(entries));
    SAVED.set(vec![1]);
    ready(start(60)).unwrap();
    ready(tick());
    assert_eq!((view().number, view().state), (50, State::Running));
    ready(tick());
    assert_eq!((view().number, view().state), (60, State::Completed));
    let saved = SAVED.with_borrow(Clone::clone);
    assert_eq!(saved.len(), 61);
    assert!(!saved.contains(&2));
    assert_eq!(SOUNDS.with_borrow(Clone::clone), ["finished"]);
    BODIES.with_borrow(|bodies| for body in bodies { println!("BODY {body}"); });
}

#[test]
fn a_short_catalog_starts_no_run() {
    catalog(2);
    assert_eq!(ready(start(3)).unwrap_err(), "catalog has only 2 new titles");
    assert!(!present());
}

#[test]
fn rate_limits_resend_the_batch_and_then_give_up() {
    catalog(1);
    STATUSES.set([429, 204].into());
    ready(start(1)).unwrap();
    ready(tick());
    assert_eq!((view().state, view().number), (State::Running, 0));
    ready(tick());
    assert_eq!(view().state, State::Completed);
    SAVED.set(Vec::new());
    STATUSES.set([429, 429, 429, 429].into());
    ready(start(1)).unwrap();
    for _ in 0..4 { ready(tick()); }
    assert_eq!((view().state, view().failed), (State::Failed, 1));
    assert!(SAVED.with_borrow(Vec::is_empty));
}

#[test]
fn a_batch_accepted_after_pause_still_counts() {
    catalog(60);
    ready(start(60)).unwrap();
    WAIT_SEND.set(true);
    let mut task = Box::pin(tick());
    assert!(poll(task.as_mut()).is_pending());
    pause();
    WAIT_SEND.set(false);
    assert!(poll(task.as_mut()).is_ready());
    assert_eq!((view().state, view().number), (State::Paused, 50));
    ready(tick());
    assert_eq!(sent(), 1);
    resume();
    ready(tick());
    assert_eq!(view().state, State::Completed);
}

#[test]
fn a_late_response_cannot_touch_the_next_run() {
    catalog(60);
    ready(start(10)).unwrap();
    WAIT_SEND.set(true);
    let mut task = Box::pin(tick());
    assert!(poll(task.as_mut()).is_pending());
    clear();
    ready(start(20)).unwrap();
    WAIT_SEND.set(false);
    assert!(poll(task.as_mut()).is_ready());
    assert_eq!((view().number, view().total), (0, 20));
}

#[test]
fn stop_while_loading_cancels_the_run() {
    catalog(1);
    WAIT_CATALOG.set(true);
    let mut task = Box::pin(start(1));
    assert!(poll(task.as_mut()).is_pending());
    assert_eq!(view().state, State::Loading);
    clear();
    WAIT_CATALOG.set(false);
    assert!(matches!(poll(task.as_mut()), Poll::Ready(Err(_))));
    assert!(!present());
}

#[test]
fn pause_while_loading_holds_the_first_batch() {
    catalog(1);
    WAIT_CATALOG.set(true);
    let mut task = Box::pin(start(1));
    assert!(poll(task.as_mut()).is_pending());
    pause();
    WAIT_CATALOG.set(false);
    assert!(matches!(poll(task.as_mut()), Poll::Ready(Ok(()))));
    ready(tick());
    assert_eq!((view().state, sent()), (State::Paused, 0));
    resume();
    ready(tick());
    assert_eq!(sent(), 1);
}

#[test]
fn an_account_switch_sends_nothing() {
    catalog(1);
    ready(start(1)).unwrap();
    USER.set(Some(8));
    ready(tick());
    assert!(!present());
    assert_eq!(sent(), 0);
}
'''

out = root / "cache/badge-tests"
out.mkdir(parents=True, exist_ok=True)
rs = out / "badge.rs"
rs.write_text(fixture + "mod badge {\n" + source + "\n}\nuse badge::*;\n" + tests)
rustc = os.environ.get("RUSTC", "rustc")
subprocess.run([rustc, "--edition=2024", "--test", str(rs), "-o", str(out / "badge-tests")], check=True)
run = subprocess.run([str(out / "badge-tests"), "--nocapture", "--test-threads=1"], capture_output=True, text=True)
bodies = [line[line.index("BODY ") + 5:] for line in run.stdout.splitlines() if "BODY " in line]
print("\n".join(line for line in run.stdout.splitlines() if "BODY " not in line))
print(run.stderr, end="")
if run.returncode:
    raise SystemExit(run.returncode)

# The request body is built by hand, so prove that it is valid JSON.
assert [len(json.loads(body)["events"]) for body in bodies] == [150, 30]
events = [event for body in bodies for event in json.loads(body)["events"]]
assert [event["type"] for event in events[:3]] == ["running_game_heartbeat", "launch_game", "running_game_heartbeat"]
assert events[0]["properties"]["game_name"] == 'Game "3"'
assert events[1]["properties"]["executable_path"] == "bin/3.exe"
assert events[2]["properties"]["duration_tracked_ms"] == 3_600_000
print("request bodies: valid JSON")
