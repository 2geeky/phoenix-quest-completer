"""Run the actual panel functions without the SDK's Wasm-only allocator."""
from pathlib import Path
import os
import subprocess

root = Path(__file__).resolve().parents[1]
source = (root / "plugin/src/lib.rs").read_text()
active = source[source.index("#[derive(Clone)]\nstruct Active"):source.index("thread_local! {")]
paused = source[source.index("fn paused("):source.index("fn skipped(")]
panel = source[source.index("fn store("):source.index("async fn quest_types(")]
limits = source[source.index("const SCAN_MS:"):source.index("#[derive(sunbird_sdk::Settings)]")]
limits = limits.replace(", sunbird_sdk::Tag", "")
limits += source[source.index("fn random_delay_ms("):source.index("fn paused(")]
limits += source[source.index("/// Upstream floors"):source.index("async fn tick(")]
tests = source[source.index("#[cfg(test)]\nmod regression_tests"):]
quest_source = (root / "plugin/src/quest.rs").read_text()
orbs = quest_source[quest_source.index("/// Discord quotes"):quest_source.index("/// A quest from")]
expiry = quest_source[quest_source.index("pub(crate) fn expiry_ms("):quest_source.index("fn parse_quest(")]
fixture = r'''
#![allow(dead_code, unused_imports)]
use std::cell::{RefCell, Cell};
use std::collections::BTreeMap;
mod sessions { pub fn clear() {} pub fn completed(_: &str) {} pub fn failed() {} }
type Place = ();
mod ui_handler { pub enum Event { Press, Other } }
struct Options { video_concurrency: f64, game_concurrency: f64 }
impl Options {
   fn load() -> Self { Self { video_concurrency: 2.0, game_concurrency: 1.0 } }
}
struct UserPanel;
impl UserPanel { fn update(&self, _: Option<&Panel>) {} }
fn toast(message: &str) { TOASTS.with_borrow_mut(|items| items.push(message.to_owned())); }
fn open_url(_: &str) -> Result<(), ()> { Ok(()) }
fn current_user() -> Option<u64> { TEST_USER.get() }
mod sunbird { pub mod plugin { pub mod storage {
   use std::{cell::RefCell, collections::BTreeMap};
   thread_local! { static DATA: RefCell<BTreeMap<String, String>> = RefCell::new(BTreeMap::new()); }
   pub fn get(key: &str) -> Option<String> { DATA.with_borrow(|d| d.get(key).cloned()) }
   pub fn set(key: &str, value: &str) -> Result<(), ()> { DATA.with_borrow_mut(|d| d.insert(key.into(), value.into())); Ok(()) }
}}}
fn now() -> u64 { CLOCK.get() }
enum Level { Warn }
fn log(_: Level, _: &str) {}
mod quest {
   #[derive(Clone, Copy, PartialEq, Eq)]
   pub enum Kind { Video, Activity, Achievement, Game, Stream, Unsupported }
}
mod variety {
   #[derive(Clone)]
   pub struct Game { pub id: u64, pub name: String }
   #[derive(Clone, Copy, PartialEq, Eq)]
   pub enum State { Loading, Running, Paused, Completed, Failed }
   impl State { pub fn label(self) -> &'static str { match self {
      Self::Loading => "Loading", Self::Running => "Running", Self::Paused => "Paused",
      Self::Completed => "Completed", Self::Failed => "Failed",
   } } }
   #[derive(Clone)]
   pub struct Snapshot {
      pub state: State, pub name: Option<String>, pub number: usize, pub total: usize,
      pub failed: usize, pub advice: Option<&'static str>, pub error: Option<String>,
      pub eta_seconds: Option<u64>, pub progress: f32, pub waiting_seconds: Option<u64>, pub game_seconds: Option<u64>,
   }
   pub fn snapshot() -> Option<Snapshot> { None }
   pub fn present() -> bool { false }
   pub fn clear() {}
   pub fn pause() {}
   pub fn resume() {}
   pub fn hiding_changed() {}
}
struct Panel { image: Option<String>, title: String, subtitle: String, progress: Option<PanelProgress>, buttons: Vec<PanelButton> }
struct PanelProgress { value: f32, start: String, end: String }
struct PanelButton { tag: u64, label: String, icon: Option<String>, active: bool }
impl From<Hook> for u64 { fn from(tag: Hook) -> Self { tag as u64 } }
thread_local! {
   static TOASTS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
   static CLOCK: Cell<u64> = const { Cell::new(1_000) };
   static TEST_USER: Cell<Option<u64>> = const { Cell::new(None) };
   static PANEL: RefCell<Option<UserPanel>> = RefCell::new(Some(UserPanel));
}
'''
output = root / "cache/panel-tests"
output.mkdir(parents=True, exist_ok=True)
rs = output / "panel.rs"
fixture = fixture.replace("mod quest {", "mod quest {\n" + orbs + expiry)
callback = source[source.index("   async fn account_switched("):source.index("   async fn setting_changed(")]
callback += source[source.index("   async fn ui_event("):source.index("   /// The debug shell")]
state = source[source.index("thread_local! {"):source.index("   static COMMAND:")]
state += source[source.index("   static PREVIEW_UNTIL:"):source.index("fn log(")]
cooldown = (root / "plugin/src/cooldown.rs").read_text() if (root / "plugin/src/cooldown.rs").exists() else ""
rs.write_text(fixture + "mod cooldown {" + cooldown + "}" + limits + active + state + paused + panel + "struct PhoenixQuests; impl PhoenixQuests {" + callback + "}" + tests)
env = dict(os.environ)
rustc = env.get("RUSTC", "rustc")
subprocess.run([rustc, "--edition=2024", "--test", str(rs), "-o", str(output / "panel-tests")], env=env, check=True)
raise SystemExit(subprocess.run([str(output / "panel-tests"), "--nocapture"], env=env).returncode)
