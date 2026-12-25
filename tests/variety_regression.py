"""Exercise Variety timing and resource release with local host stubs."""
from pathlib import Path
import os
import subprocess

root = Path(__file__).resolve().parents[1]
source = (root / "plugin/src/variety.rs").read_text()
start = source.index("#[derive(Clone, Copy, Debug, PartialEq, Eq)]\npub enum State")
end = source.index("pub async fn start(", start)
core = source[start:end]
scheduler_start = source.index("fn owned(", end)
scheduler_end = source.index("pub fn snapshot(", scheduler_start)
scheduler = source[scheduler_start:scheduler_end]

fixture = r'''
#![allow(dead_code, unused_imports)]
use std::{cell::{Cell, RefCell}, future::Future, rc::Rc, sync::Arc, task::{Context, Poll, Wake, Waker}};
#[derive(Clone, Debug, PartialEq, Eq)]
struct Game { id: u64, name: String }
struct GameSession { id: u64 }
impl Drop for GameSession { fn drop(&mut self) { let _ = EVENTS.try_with(|e| e.borrow_mut().push(("close", self.id))); } }
struct ActivitySuppression;
impl Drop for ActivitySuppression { fn drop(&mut self) { let _ = EVENTS.try_with(|e| e.borrow_mut().push(("restore", 0))); } }
thread_local! {
 static CLOCK: Cell<u64> = const { Cell::new(0) };
 static EVENTS: RefCell<Vec<(&'static str, u64)>> = const { RefCell::new(Vec::new()) };
 static OPTIONS: Cell<f64> = const { Cell::new(15.0) };
 static USER: Cell<Option<u64>> = const { Cell::new(Some(7)) };
}
fn now() -> u64 { CLOCK.get() }
fn current_user() -> Option<u64> { USER.get() }
fn lane_limit(value: f64, maximum: usize) -> usize { value.floor().clamp(1.0, maximum as f64) as usize }
const MAX_GAME_CONCURRENCY: usize = 3;
fn random_delay_ms(_: f64) -> u64 { 10_000 }
struct Options { hide_activity: bool, variety_known_games: f64, random_delay: f64 }
impl Options { fn load() -> Self { Self { hide_activity: false, variety_known_games: 0.0, random_delay: OPTIONS.get() } } }
mod sessions {
 pub fn variety_failed() { crate::EVENTS.with_borrow_mut(|e| e.push(("failed", 0))); }
 pub fn variety_finished() { crate::EVENTS.with_borrow_mut(|e| e.push(("finished", 0))); }
 pub fn started() { crate::EVENTS.with_borrow_mut(|e| e.push(("started", 0))); }
}
mod progress {
 pub const TARGET: usize = 101;
 #[derive(Clone, Debug, Default, PartialEq, Eq)]
 pub struct State { pub games: Vec<u64>, pub count: usize }
 pub fn load(_: u64) -> State { State::default() }
 pub fn count_setting(_: f64) -> usize { 0 }
 pub fn save(_: u64, _: &[u64], _: usize) -> Result<(), String> { Ok(()) }
}
mod sunbird { pub mod plugin { pub mod discord_write {
 pub async fn suppress_game_activity_for(_: u64) -> Result<super::super::super::ActivitySuppression, String> { Ok(crate::ActivitySuppression) }
 pub async fn start_game_session(application: u64) -> Result<super::super::super::GameSession, String> {
   crate::EVENTS.with_borrow_mut(|e| e.push(("start", application)));
   Ok(crate::GameSession { id: application })
 }
 pub async fn start_game_session_protected(application: u64, _: &super::super::super::ActivitySuppression) -> Result<super::super::super::GameSession, String> { start_game_session(application).await }
 } } }
use sunbird::plugin::discord_write::{suppress_game_activity_for, start_game_session, start_game_session_protected};
fn draw_panel() {}
fn block_on(future: impl Future<Output = ()>) {
 struct Noop; impl Wake for Noop { fn wake(self: Arc<Self>) {} }
 let waker = Waker::from(Arc::new(Noop)); let mut context = Context::from_waker(&waker);
 let mut future = std::pin::pin!(future);
 assert!(matches!(future.as_mut().poll(&mut context), Poll::Ready(())));
}
'''

tests = r'''
fn run_with_slots(slots: Vec<Slot>, games: usize, next: usize, initial_started: usize, next_initial: u64) -> Run {
    Run {
        owner: Rc::new(()), account: 7,
        games: (0..games).map(|id| Game { id: id as u64 + 10, name: format!("Game {id}") }).collect(),
        completed: vec![], credited: 0, target: games, gap: 1_000, duration: 60_000,
        next, slots, initial_started, next_initial, paused_at: None, state: State::Running,
        failed: 0, advice: None, error: None,
    }
}
fn idle_slot() -> Slot { Slot { operation: Rc::new(()), game: None, ever_started: false, remaining: 60_000,
    phase: Phase::Idle(0), session: None, protection: None } }
fn playing_slot(game: usize, since: u64, id: u64) -> Slot { Slot { operation: Rc::new(()), game: Some(game), ever_started: true,
    remaining: 60_000, phase: Phase::Playing(since), session: Some(GameSession { id }),
    protection: Some(ActivitySuppression) } }

#[test]
fn duration_and_gap_are_bounded_and_default_safely() {
    assert_eq!(duration_ms(60.9), 60_000);
    assert_eq!(duration_ms(0.0), 1_000);
    assert_eq!(duration_ms(9_000.0), 3_600_000);
    assert_eq!(duration_ms(f64::NAN), 60_000);
    assert_eq!(gap_ms(20.9), 20_000);
    assert_eq!(gap_ms(-1.0), 0);
    assert_eq!(gap_ms(f64::NAN), 20_000);
}

#[test]
fn fresh_start_ignores_saved_progress_and_resume_keeps_it() {
    let saved = progress::State { games: vec![11, 22], count: 2 };
    let (fresh_games, fresh_count) = initial_progress(StartMode::Fresh, saved.clone(), 15);
    assert!(fresh_games.is_empty()); assert_eq!(fresh_count, 15);
    let (resumed_games, resumed_count) = initial_progress(StartMode::Resume, saved, 15);
    assert_eq!(resumed_games, vec![11, 22]); assert_eq!(resumed_count, 15);
}

#[test]
fn resume_caps_saved_progress_at_the_target() {
    let saved = progress::State { games: vec![11], count: 500 };
    let (_, resumed_count) = initial_progress(StartMode::Resume, saved, 0);
    assert_eq!(resumed_count, 101);
}

#[test]
fn stagger_applies_to_initial_parallel_slots_and_later_games_start_without_it() {
    let slots = vec![idle_slot(), idle_slot()];
    RUN.set(Some(run_with_slots(slots, 3, 0, 0, 0)));
    CLOCK.set(1_000); block_on(tick());
    assert_eq!(EVENTS.with_borrow(Clone::clone), [("start", 10), ("started", 0)]);
    CLOCK.set(55_999); block_on(tick());
    assert_eq!(EVENTS.with_borrow(Clone::clone).iter().filter(|e| e.0 == "start").count(), 1);
    CLOCK.set(56_000); block_on(tick());
    assert_eq!(EVENTS.with_borrow(Clone::clone).iter().filter(|e| e.0 == "start").count(), 2);
    CLOCK.set(67_000); block_on(tick());
    CLOCK.set(68_000); block_on(tick());
    assert_eq!(EVENTS.with_borrow(Clone::clone), [("start", 10), ("started", 0), ("start", 11), ("started", 0), ("close", 10), ("start", 12), ("started", 0)]);
}

#[test]
fn pause_keeps_each_slots_remaining_time_and_shifts_pending_stagger() {
    let mut first = playing_slot(0, 1_000, 10);
    let second = idle_slot();
    first.remaining = 60_000;
    let run = run_with_slots(vec![first, second], 3, 1, 1, 56_000);
    RUN.set(Some(run)); CLOCK.set(20_000); pause();
    RUN.with_borrow(|slot| {
        let run = slot.as_ref().unwrap();
        assert_eq!(run.slots[0].remaining, 41_000);
        assert!(run.slots[0].session.is_none());
        assert_eq!(run.slots[1].remaining, 60_000);
        assert!(matches!(run.slots[1].phase, Phase::Idle(0)));
    });
    CLOCK.set(120_000); resume();
    RUN.with_borrow(|slot| {
        let run = slot.as_ref().unwrap();
        assert_eq!(run.next_initial, 156_000);
        assert!(matches!(run.slots[1].phase, Phase::Idle(100_000)));
    });
    CLOCK.set(155_999); block_on(tick());
    assert_eq!(EVENTS.with_borrow(Clone::clone).iter().filter(|e| e.0 == "start").count(), 1);
    RUN.with_borrow(|slot| assert_eq!(slot.as_ref().unwrap().next_initial, 156_000));
    CLOCK.set(155_999); block_on(tick());
    assert_eq!(EVENTS.with_borrow(Clone::clone).iter().filter(|e| e.0 == "start").count(), 1);
    CLOCK.set(156_000); block_on(tick());
    assert_eq!(EVENTS.with_borrow(Clone::clone).iter().filter(|e| e.0 == "start").count(), 2);
    clear();
}

#[test]
fn overlapping_slots_settle_independently_and_release_their_own_resources() {
    let slots = vec![playing_slot(0, 1_000, 10), playing_slot(1, 4_000, 11)];
    RUN.set(Some(run_with_slots(slots, 2, 2, 2, 0)));
    CLOCK.set(64_000); block_on(tick());
    RUN.with_borrow(|slot| {
        let run = slot.as_ref().unwrap();
        assert_eq!(run.credited, 2);
        assert_eq!(run.state, State::Completed);
        assert!(run.slots.iter().all(|slot| slot.session.is_none() && slot.protection.is_none()));
    });
    let events = EVENTS.with_borrow(Clone::clone);
    assert_eq!(events.iter().filter(|e| e.0 == "close").count(), 2);
    assert_eq!(events.iter().filter(|e| e.0 == "restore").count(), 2);
}

#[test]
fn account_change_cancels_the_run_and_releases_every_slot() {
    RUN.set(Some(run_with_slots(vec![playing_slot(0, 1_000, 10), playing_slot(1, 2_000, 11)], 3, 2, 2, 0)));
    USER.set(Some(8));
    block_on(tick());
    assert!(!present());
    let events = EVENTS.with_borrow(Clone::clone);
    assert_eq!(events.iter().filter(|e| e.0 == "close").count(), 2);
    assert_eq!(events.iter().filter(|e| e.0 == "restore").count(), 2);
    assert!(!events.iter().any(|e| e.0 == "start"));
}
'''

out = root / "cache/variety-tests"
out.mkdir(parents=True, exist_ok=True)
rs = out / "variety.rs"
rs.write_text(fixture + core + scheduler + tests)
rustc = os.environ.get("RUSTC", "rustc")
subprocess.run([rustc, "--edition=2024", "--test", str(rs), "-o", str(out / "variety-tests")], check=True)
raise SystemExit(subprocess.run([str(out / "variety-tests"), "--nocapture"]).returncode)
