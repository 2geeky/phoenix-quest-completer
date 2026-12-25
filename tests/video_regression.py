"""Exercise the video processing branch with a pending response."""
from pathlib import Path
import os
import subprocess

root = Path(__file__).resolve().parents[1]
source = (root / 'plugin/src/lib.rs').read_text()
active = source[source.index('#[derive(Clone)]\nstruct Active'):source.index('thread_local! {')]
start = source.index('async fn process(')
end = source.index('      quest::Kind::Activity =>', start)
video = source[start:end] + '   }\n}\n'
fixture = r'''
#![allow(dead_code, unused_imports)]
use std::{cell::{Cell, RefCell}, future::Future, task::Poll};
thread_local! {
 static ACTIVE: RefCell<Vec<Active>> = const { RefCell::new(Vec::new()) };
 static GATE: Cell<bool> = const { Cell::new(false) };
 static STORES: Cell<usize> = const { Cell::new(0) };
}
mod quest {
 #[derive(Clone, Copy, PartialEq, Eq)] pub enum Kind { Game, Video }
 #[derive(Clone)] pub struct Orbs;
 pub struct Progress { pub status: u16, pub value: Option<i64>, pub completed: bool }
 pub async fn video(_: &str, _: &str, _: f64) -> Result<Progress, String> {
  std::future::poll_fn(|_| if crate::GATE.get() { Poll::Ready(()) } else { Poll::Pending }).await;
  Ok(Progress { status: 200, value: Some(5), completed: false })
 }
 use std::task::Poll;
}
struct Options { verbose: bool, notify: bool }
impl Options { fn load() -> Self { Self { verbose: false, notify: false } } }
enum Level { Info }
fn log(_: Level, _: &str) {}
fn paused(_: &str, _: &str) -> bool { false }
fn tick_active() -> bool { true }
fn short_name(name: &str, _: usize) -> &str { name }
fn toast(_: &str) {}
fn jitter(_: u64) -> u64 { 0 }
const MAX_FAILURES: u32 = 5;
fn store(_: Active) { STORES.set(STORES.get() + 1); }
fn fail(_: Active, _: u64, _: &str) {}
async fn play_game(_: Active, _: u64) {}
'''
tests = r'''
#[test]
fn a_late_video_response_cannot_overwrite_a_quick_pause_and_resume() {
 ACTIVE.set(vec![Active { id: "q".into(), name: "Video".into(), key: "WATCH_VIDEO".into(),
  target: 300, app_id: None, kind: quest::Kind::Video, started: true, opened: false, progress: 0,
  next_due: 0, last_post: 1_000, video_suspended_at: None, failures: 0, done: false,
  completed: false, earlier: false, claimed: false, claim_attempted: false, orbs: quest::Orbs, sealed: None,
  bypass_tried: false, note: String::new() }]);
 let mut future = std::pin::pin!(process(0, 6_000));
 let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
 assert!(future.as_mut().poll(&mut cx).is_pending());
 ACTIVE.with_borrow_mut(|items| items[0].pause_slot(6_000));
 GATE.set(true);
 assert!(future.as_mut().poll(&mut cx).is_ready());
 assert_eq!(STORES.get(), 0);
 ACTIVE.with_borrow_mut(|items| {
  assert!(!items[0].started);
  items[0].start_slot(126_000);
  assert_eq!(items[0].video_timestamp(126_000), 5.0);
 });
}
'''
out = root / 'cache/video-tests'
out.mkdir(parents=True, exist_ok=True)
rs = out / 'video.rs'
rs.write_text(fixture + active + video + tests)
subprocess.run([os.environ.get('RUSTC', 'rustc'), '--edition=2024', '--test', str(rs), '-o', str(out / 'tests')], check=True)
raise SystemExit(subprocess.run([str(out / 'tests'), '--nocapture']).returncode)
