"""A suspension response must end quest traffic. Uses local stubs and never contacts Discord."""
from pathlib import Path
import os
import subprocess

root = Path(__file__).resolve().parents[1]


def module(name):
    source = (root / f'plugin/src/{name}.rs').read_text().split('#[cfg(test)]')[0]
    source = '\n'.join(line for line in source.splitlines() if not line.startswith('//!'))
    return f'mod {name} {{\n{source}\n}}\n'


fixture = r'''
#![allow(dead_code, unused_imports)]
use std::{cell::{Cell, RefCell}, future::Future, task::{Context, Poll, Waker}};
thread_local! {
 static CLOCK: Cell<u64> = const { Cell::new(1_000) };
 static ACCOUNT: Cell<u64> = const { Cell::new(7) };
 static BODY: Cell<&'static str> = const { Cell::new("clear") };
 static REQUESTS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
 static HALTS: Cell<usize> = const { Cell::new(0) };
 static SCAN_DURING_SLEEP: Cell<bool> = const { Cell::new(false) };
}
fn log_info(_: &str) {}
fn tick_active() -> bool { true }
fn paused(_: &str, _: &str) -> bool { false }
fn game_active(_: &str, _: u64) -> bool { true }
fn is_unsupported(_: quest::Kind) -> bool { false }
fn halt_suspended() { HALTS.set(HALTS.get() + 1); }
mod sunbird { pub mod plugin {
 pub mod json {
  #[derive(Clone)]
  pub enum Value { Null, Text(&'static str), List, Object(Vec<(&'static str, Value)>) }
  pub enum Kind { Null, Array, Other }
  impl Value {
   pub fn parse(body: &str) -> Option<Self> {
    let (key, until) = match body {
     "suspended" => ("quest_access_suspended_until", Self::Text("2099-01-01T00:00:00+00:00")),
     "blocked" => ("quest_enrollment_blocked_until", Self::Text("2099-01-01T00:00:00.123000+00:00")),
     "unreadable" => ("quest_access_suspended_until", Self::Text("later")),
     "brief" => ("quest_access_suspended_until", Self::Text("1970-01-01T00:01:00+00:00")),
     "clear" => ("quest_enrollment_blocked_until", Self::Null),
     _ => return None,
    };
    Some(Self::Object(vec![("quests", Self::List), (key, until)]))
   }
   pub fn get(&self, key: &str) -> Option<Self> {
    match self { Self::Object(fields) => fields.iter().find(|field| field.0 == key).map(|field| field.1.clone()), _ => None }
   }
   pub fn items(&self) -> Vec<Self> { Vec::new() }
   pub fn entries(&self) -> Vec<(String, Self)> { Vec::new() }
   pub fn text(&self) -> Option<String> { match self { Self::Text(text) => Some((*text).to_owned()), _ => None } }
   pub fn integer(&self) -> Option<i64> { None }
   pub fn number(&self) -> Option<f64> { None }
   pub fn boolean(&self) -> Option<bool> { None }
   pub fn kind(&self) -> Kind {
    match self { Self::Null => Kind::Null, Self::List => Kind::Array, _ => Kind::Other }
   }
  }
 }
 pub mod host {
  pub fn now() -> u64 { crate::CLOCK.get() }
  pub fn current_user() -> Option<u64> { Some(crate::ACCOUNT.get()) }
  pub async fn sleep(ms: u32) {
   crate::CLOCK.set(crate::CLOCK.get() + u64::from(ms));
   if crate::SCAN_DURING_SLEEP.replace(false) { let _ = crate::quest::fetch().await; }
  }
 }
 pub mod discord {
  pub struct Response { pub status: u16, pub body: String }
  pub async fn get(path: String) -> Result<Response, String> {
   crate::REQUESTS.with_borrow_mut(|requests| requests.push(path));
   Ok(Response { status: 200, body: crate::BODY.get().to_owned() })
  }
 }
 pub mod discord_write {
  pub enum WriteMethod { Post, Delete }
  pub struct Write { pub method: WriteMethod, pub path: String, pub body: Option<String> }
  pub struct Error;
  impl Error { pub fn name(&self) -> &str { "error" } }
  pub async fn send(write: Write) -> Result<super::discord::Response, Error> {
   crate::REQUESTS.with_borrow_mut(|requests| requests.push(write.path));
   Ok(super::discord::Response { status: 200, body: String::new() })
  }
 }
}}
fn run<T>(future: impl Future<Output = T>) -> T {
 let mut future = std::pin::pin!(future);
 let mut cx = Context::from_waker(Waker::noop());
 match future.as_mut().poll(&mut cx) { Poll::Ready(value) => value, Poll::Pending => panic!("pending") }
}
fn sent() -> Vec<String> { REQUESTS.with_borrow(Clone::clone) }
'''

tests = r'''
mod host { pub use super::sunbird::plugin::*; pub use super::sunbird::plugin::host as runtime; }
/// Every entry point that can reach a quest route.
fn drive_every_quest_call() {
 let quest = quest::Quest { id: "q".into(), name: "Quest".into(), enrolled: true, completed: true,
  claimed: false, orbs: quest::Orbs::default(), tasks: Vec::new(), progress: Vec::new(), sealed: None };
 let _ = run(quest::fetch());
 let _ = run(quest::snapshot());
 let _ = run(quest::enroll(&quest, false, ACCOUNT.get()));
 let _ = run(quest::video("q", "WATCH_VIDEO", 1.0));
 let _ = run(quest::heartbeat("q", "PLAY_ACTIVITY", "call:1:7", None, false));
 let _ = run(quest::play("q", "PLAY_ON_DESKTOP", "1", ACCOUNT.get(), false));
 let _ = run(quest::claim(&quest));
}

#[test]
fn a_suspension_response_is_followed_by_no_quest_requests() {
 for body in ["suspended", "blocked", "unreadable"] {
  ACCOUNT.set(ACCOUNT.get() + 1);
  BODY.set(body);
  REQUESTS.with_borrow_mut(Vec::clear);
  HALTS.set(0);
  assert!(run(quest::fetch()).is_err(), "{body}: the scan must report the restriction");
  assert!(HALTS.get() > 0, "{body}: the queue must stop");
  CLOCK.set(CLOCK.get() + 3_600_000);
  drive_every_quest_call();
  assert_eq!(sent(), ["/quests/@me"], "{body}");
 }
}

#[test]
fn a_write_queued_before_the_suspension_response_is_dropped() {
 run(quest::video("q", "WATCH_VIDEO", 1.0)).unwrap();
 REQUESTS.with_borrow_mut(Vec::clear);
 BODY.set("suspended");
 SCAN_DURING_SLEEP.set(true);
 assert!(run(quest::video("q", "WATCH_VIDEO", 2.0)).is_err());
 assert_eq!(sent(), ["/quests/@me"]);
}

#[test]
fn requests_resume_after_the_suspension_ends_and_other_accounts_are_unaffected() {
 BODY.set("brief");
 assert!(run(quest::fetch()).is_err());
 ACCOUNT.set(8);
 BODY.set("clear");
 assert!(run(quest::fetch()).is_ok());
 ACCOUNT.set(7);
 assert!(run(quest::fetch()).is_err());
 CLOCK.set(61_000);
 assert!(run(quest::fetch()).is_ok());
}

#[test]
fn a_null_restriction_changes_nothing() {
 assert!(run(quest::fetch()).is_ok());
 drive_every_quest_call();
 assert!(sent().len() > 7);
 assert_eq!(HALTS.get(), 0);
}
'''

out = root / 'cache/suspension-tests'
out.mkdir(parents=True, exist_ok=True)
rs = out / 'suspension.rs'
rs.write_text(fixture + module('traffic') + module('quest') + tests)
subprocess.run([os.environ.get('RUSTC', 'rustc'), '--edition=2024', '--test', str(rs), '-o', str(out / 'tests')], check=True)
raise SystemExit(subprocess.run([str(out / 'tests')]).returncode)
