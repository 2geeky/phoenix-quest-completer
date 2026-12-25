"""Run the actual write pacer with local host stubs. Never contact Discord."""
from pathlib import Path
import os
import subprocess

root = Path(__file__).resolve().parents[1]
source = (root / "plugin/src/traffic.rs").read_text()
source = "\n".join(line for line in source.splitlines() if not line.startswith("//!"))
fixture = r'''
#![allow(dead_code, unused_imports)]
use std::{cell::Cell, future::Future, task::{Context, Poll, Waker}};
thread_local! {
 static CLOCK: Cell<u64> = const { Cell::new(1_000) };
 static REJECT: Cell<bool> = const { Cell::new(true) };
 static GLOBAL: Cell<bool> = const { Cell::new(false) };
}
mod sunbird { pub mod plugin {
 pub mod discord { pub struct Response { pub status: u16, pub body: String } }
 pub mod host {
  pub fn now() -> u64 { crate::CLOCK.get() }
  pub fn current_user() -> Option<u64> { Some(7) }
  pub async fn sleep(ms: u32) { crate::CLOCK.set(crate::CLOCK.get() + u64::from(ms)); }
 }
 pub mod json {
  pub enum Value { Body, Retry, Global }
  impl Value {
   pub fn parse(_: &str) -> Option<Self> { Some(Self::Body) }
   pub fn get(&self, key: &str) -> Option<Self> {
    match key { "retry_after" => Some(Self::Retry), "global" => Some(Self::Global), _ => None }
   }
   pub fn number(&self) -> Option<f64> { Some(3600.0) }
   pub fn boolean(&self) -> Option<bool> { Some(crate::GLOBAL.get()) }
  }
 }
 pub mod discord_write {
  pub enum WriteMethod { Post }
  pub struct Write { pub method: WriteMethod, pub path: String, pub body: Option<String> }
  pub struct Error;
  impl Error { pub fn name(&self) -> &str { "error" } }
  pub async fn send(_: Write) -> Result<super::discord::Response, Error> {
   let status = if crate::REJECT.replace(false) { 429 } else { 200 };
   Ok(super::discord::Response { status, body: String::new() })
  }
 }
}}
fn run<T>(future: impl Future<Output = T>) -> T {
 let mut future = std::pin::pin!(future);
 let mut cx = Context::from_waker(Waker::noop());
 match future.as_mut().poll(&mut cx) { Poll::Ready(value) => value, Poll::Pending => panic!("pending") }
}
'''
tests = r'''
mod host { pub use super::sunbird::plugin::*; pub use super::sunbird::plugin::host as runtime; }
use sunbird::plugin::discord_write::WriteMethod;

/// Milliseconds a write to `next` waits after `first` is rejected for an hour.
fn waited(first: &str, next: &str) -> u64 {
 run(traffic::send_once(7, WriteMethod::Post, first, None, || true)).unwrap();
 let before = CLOCK.get();
 run(traffic::send_json(WriteMethod::Post, next, None)).unwrap();
 CLOCK.get() - before
}

#[test]
fn enrollment_limit_does_not_hold_claims_or_progress() {
 for next in ["/quests/b/claim-reward", "/quests/b/heartbeat", "/quests/b/video-progress"] {
  REJECT.set(true);
  let wait = waited("/quests/a/enroll", next);
  assert!(wait < 3_000, "{next} waited {wait} ms");
 }
}

#[test]
fn global_limit_on_enrollment_holds_every_write() {
 GLOBAL.set(true);
 assert!(waited("/quests/a/enroll", "/quests/b/heartbeat") >= 3_500_000);
}

#[test]
fn progress_limit_still_holds_the_next_write() {
 assert!(waited("/quests/a/heartbeat", "/quests/b/heartbeat") >= 3_500_000);
}
'''
out = root / "cache/traffic-tests"
out.mkdir(parents=True, exist_ok=True)
rs = out / "traffic.rs"
rs.write_text(fixture + "\nmod traffic {\n" + source + "\n}\n" + tests)
subprocess.run([os.environ.get("RUSTC", "rustc"), "--edition=2024", "--test", str(rs), "-o", str(out / "tests")], check=True)
raise SystemExit(subprocess.run([str(out / "tests")]).returncode)
