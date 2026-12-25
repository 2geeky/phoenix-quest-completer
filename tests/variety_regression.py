"""Exercise Variety timing and resource release with local stubs."""
from pathlib import Path
import os
import subprocess

root = Path(__file__).resolve().parents[1]
source = (root / "plugin/src/variety.rs").read_text()
core = source[source.index("#[derive(Clone, Copy, Debug, PartialEq, Eq)]\npub enum State"):source.index("pub fn present()")]

fixture = r'''
#![allow(dead_code, unused_imports)]
use std::cell::{Cell, RefCell};
use std::rc::Rc;
#[derive(Clone, Debug, PartialEq, Eq)]
struct Game { id: u64, name: String }
struct GameSession;
struct ActivitySuppression;
mod sessions { pub fn variety_failed() {} pub fn variety_finished() {} }
mod progress {
    pub const TARGET: usize = 101;
    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub struct State { pub games: Vec<u64>, pub count: usize }
    pub fn load(_: u64) -> State { State::default() }
    pub fn count_setting(_: f64) -> usize { 0 }
    pub fn save(_: u64, _: &[u64], _: usize) -> Result<(), String> { Ok(()) }
}
fn now() -> u64 { CLOCK.get() }
struct Options;
thread_local! { static CLOCK: Cell<u64> = const { Cell::new(0) }; }
'''

tests = r'''
fn run() -> Run {
    Run {
        owner: Rc::new(()), operation: Rc::new(()), account: 7,
        games: vec![Game { id: 1, name: "One".into() }, Game { id: 2, name: "Two".into() }],
        completed: vec![], credited: 0, target: 101, gap: 1_000,
        index: 0, duration: 60_000, remaining: 60_000, state: State::Running,
        phase: Phase::Playing(1_000), session: Some(GameSession),
        protection: Some(ActivitySuppression), failed: 0, advice: None, error: None,
    }
}

#[test]
fn pause_releases_presence_and_preserves_active_seconds() {
    CLOCK.set(21_000);
    let mut run = run();
    run.release(now());
    assert_eq!(run.remaining, 40_000);
    assert!(matches!(run.phase, Phase::Ready));
    assert!(run.session.is_none());
    assert!(run.protection.is_none());
}

#[test]
fn settling_a_title_advances_once_and_keeps_the_gap_separate() {
    CLOCK.set(61_000);
    let mut run = run();
    run.settle(now());
    assert_eq!(run.index, 1);
    assert_eq!(run.remaining, 60_000);
    assert!(matches!(run.phase, Phase::Gap(62_000)));
    assert_eq!(run.state, State::Running);
}

#[test]
fn duration_is_bounded_and_defaults_safely() {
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
    assert!(fresh_games.is_empty());
    assert_eq!(fresh_count, 15);

    let (resumed_games, resumed_count) = initial_progress(StartMode::Resume, saved, 15);
    assert_eq!(resumed_games, vec![11, 22]);
    assert_eq!(resumed_count, 15);
}

#[test]
fn resume_caps_saved_progress_at_the_target() {
    let saved = progress::State { games: vec![11], count: 500 };
    let (_, resumed_count) = initial_progress(StartMode::Resume, saved, 0);
    assert_eq!(resumed_count, 101);
}
'''

out = root / "cache/variety-tests"
out.mkdir(parents=True, exist_ok=True)
rs = out / "variety.rs"
rs.write_text(fixture + core + tests)
rustc = os.environ.get("RUSTC", "rustc")
subprocess.run([rustc, "--edition=2024", "--test", str(rs), "-o", str(out / "variety-tests")], check=True)
raise SystemExit(subprocess.run([str(out / "variety-tests"), "--nocapture"]).returncode)
