"""Run the actual panel functions without the SDK's Wasm-only allocator."""
from pathlib import Path
import os
import subprocess

root = Path(__file__).resolve().parents[1]
source = (root / "plugin/src/lib.rs").read_text()
active = source[source.index("#[derive(Clone)]\nstruct Active"):source.index("thread_local! {")]
paused = source[source.index("fn paused("):source.index("fn skipped(")]
panel = source[source.index("fn percent("):source.index("fn preview_view(")]
tests = source[source.index("#[cfg(test)]\nmod regression_tests"):]
quest_source = (root / "plugin/src/quest.rs").read_text()
expiry = quest_source[quest_source.index("pub(crate) fn expiry_ms("):quest_source.index("fn parse_quest(")]
fixture = r'''
#![allow(dead_code, unused_imports)]
use std::cell::{RefCell, Cell};
use std::collections::BTreeMap;
fn stop() { RUNNING.set(false); }
fn toast(_: &str) {}
fn current_user() -> Option<u64> { TEST_USER.get() }
mod sunbird { pub mod plugin { pub mod storage {
   use std::{cell::RefCell, collections::BTreeMap};
   thread_local! { static DATA: RefCell<BTreeMap<String, String>> = RefCell::new(BTreeMap::new()); }
   pub fn get(key: &str) -> Option<String> { DATA.with_borrow(|d| d.get(key).cloned()) }
   pub fn set(key: &str, value: &str) -> Result<(), ()> { DATA.with_borrow_mut(|d| d.insert(key.into(), value.into())); Ok(()) }
}}}
fn now() -> u64 { 1_000 }
mod quest {
   #[derive(Clone, Copy, PartialEq, Eq)]
   pub enum Kind { Video, Activity, Achievement, Game, Stream, Unsupported }
}
struct Panel { image: Option<String>, title: String, subtitle: String, progress: Option<PanelProgress>, buttons: Vec<PanelButton> }
struct PanelProgress { value: f32, start: String, end: String }
struct PanelButton { tag: u64, label: String, icon: Option<String>, active: bool }
enum Hook { Panel }
impl From<Hook> for u64 { fn from(_: Hook) -> Self { 0 } }
const PANEL_NAME: usize = 22;
thread_local! {
   static RUNNING: Cell<bool> = const { Cell::new(false) };
   static SKIPPED: RefCell<Vec<String>> = RefCell::new(Vec::new());
   static STREAM_KEY: RefCell<Option<String>> = const { RefCell::new(None) };
   static LAST_SCAN: Cell<u64> = const { Cell::new(0) };
   static TEST_USER: Cell<Option<u64>> = const { Cell::new(None) };
   static ACTIVE: RefCell<Vec<Active>> = RefCell::new(Vec::new());
   static PAUSED: RefCell<Vec<String>> = RefCell::new(Vec::new());
}
'''
output = root / "cache/panel-tests"
output.mkdir(parents=True, exist_ok=True)
rs = output / "panel.rs"
fixture = fixture.replace("mod quest {", "mod quest {\n" + expiry)
callback = source[source.index("   async fn account_switched("):source.index("   async fn setting_changed(")]
cooldown = (root / "plugin/src/cooldown.rs").read_text() if (root / "plugin/src/cooldown.rs").exists() else ""
rs.write_text(fixture + "mod cooldown {" + cooldown + "}" + active + paused + panel + "struct PhoenixQuests; impl PhoenixQuests {" + callback + "}" + tests)
env = dict(os.environ)
rustc = env.get("RUSTC", "rustc")
subprocess.run([rustc, "--edition=2024", "--test", str(rs), "-o", str(output / "panel-tests")], env=env, check=True)
raise SystemExit(subprocess.run([str(output / "panel-tests"), "--nocapture"], env=env).returncode)
