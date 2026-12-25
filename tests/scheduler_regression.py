"""Exercise the real scheduler tick with a delayed scan and local stubs."""
from pathlib import Path
import os
import subprocess

root = Path(__file__).resolve().parents[1]
source = (root / "plugin/src/lib.rs").read_text()
scheduler = source[source.index('/// One quest\'s work for this tick.'):source.index('struct PhoenixQuests;')]
fixture = r'''
#![allow(dead_code, unused_imports)]
use std::{cell::{Cell, RefCell}, future::Future, pin::Pin, task::Poll};
#[derive(Clone, Copy, PartialEq, Eq)] enum Engine { Running, Finished }
#[derive(Clone, Copy)] enum Scan { Idle, Busy, Failed }
mod quest { #[derive(Clone, Copy, PartialEq, Eq)] pub enum Kind { Video, Game, Stream, Unsupported } }
struct Active { id: String, name: String, kind: quest::Kind, started: bool, done: bool, next_due: u64 }
impl Active { fn start_slot(&mut self, _: u64) { self.started = true; } }
struct Options { video_concurrency: f64, game_concurrency: f64, random_delay: f64 }
impl Options { fn load() -> Self { Self { video_concurrency: 2.0, game_concurrency: 1.0, random_delay: 0.0 } } fn current() -> Self { Self::load() } }
const SCAN_MS: u64 = 60_000;
const MAX_VIDEO_CONCURRENCY: usize = 4;
const MAX_GAME_CONCURRENCY: usize = 3;
thread_local! {
 static CLOCK: Cell<u64> = const { Cell::new(100_000) };
 static LAST_SCAN: Cell<u64> = const { Cell::new(0) };
 static SCAN: Cell<Scan> = const { Cell::new(Scan::Idle) };
 static ENGINE: Cell<Engine> = const { Cell::new(Engine::Running) };
 static INITIAL_STARTS: Cell<[(usize, u64); 2]> = const { Cell::new([(0, 0); 2]) };
 static ACTIVE: RefCell<Vec<Active>> = const { RefCell::new(Vec::new()) };
 static STARTS: RefCell<Vec<(usize, u64)>> = const { RefCell::new(Vec::new()) };
}
fn now() -> u64 { CLOCK.get() }
fn draw_panel() {}
fn tick_active() -> bool { ENGINE.get() == Engine::Running }
fn paused(_: &str, _: &str) -> bool { false }
fn random_delay_ms(_: f64) -> u64 { 0 }
fn queue_finished(_: &[Active]) -> bool { false }
mod sessions { pub fn clear() {} pub fn started() {} }
mod log { pub enum Level { Warn } }
fn log(_: log::Level, _: &str) {}
use log::Level;
async fn refresh() -> Result<bool, String> {
 CLOCK.set(CLOCK.get() + 40_000);
 LAST_SCAN.set(CLOCK.get());
 Ok(false)
}
async fn claim_done() {}
async fn process(index: usize, stamp: u64) {
 STARTS.with_borrow_mut(|items| items.push((index, now())));
 ACTIVE.with_borrow_mut(|items| items[index].next_due = stamp + 1_000_000);
}
fn run(future: impl Future<Output = ()>) {
 let mut future = std::pin::pin!(future);
 let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
 assert!(future.as_mut().poll(&mut cx).is_ready());
}
'''
tests = r'''
#[test]
fn slow_scan_does_not_shorten_initial_spacing() {
 ACTIVE.set((0..2).map(|id| Active { id: id.to_string(), name: id.to_string(),
   kind: quest::Kind::Video, started: false, done: false, next_due: 0 }).collect());
 run(tick());
 assert_eq!(STARTS.with_borrow(Clone::clone), [(0, 140_000)]);
 CLOCK.set(145_000); run(tick());
 assert_eq!(STARTS.with_borrow(Clone::clone), [(0, 140_000)]);
 CLOCK.set(185_000); run(tick());
 assert_eq!(STARTS.with_borrow(Clone::clone), [(0, 140_000), (1, 185_000)]);
}
'''
out = root / 'cache/scheduler-tests'
out.mkdir(parents=True, exist_ok=True)
rs = out / 'scheduler.rs'
rs.write_text(fixture + scheduler + tests)
subprocess.run([os.environ.get('RUSTC', 'rustc'), '--edition=2024', '--test', str(rs), '-o', str(out / 'tests')], check=True)
raise SystemExit(subprocess.run([str(out / 'tests'), '--nocapture']).returncode)
