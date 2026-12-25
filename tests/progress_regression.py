"""Exercise account-scoped Variety progress persistence at the storage seam."""
from pathlib import Path
import os
import subprocess

root = Path(__file__).resolve().parents[1]
source = (root / "plugin/src/progress.rs").read_text()
fixture = r'''
#![allow(dead_code, unused_imports)]
use std::cell::RefCell;
use std::collections::BTreeMap;
#[derive(Clone)] pub struct Value;
impl Value {
    fn parse(_: &str) -> Option<Self> { None }
    fn get(&self, _: &str) -> Option<Self> { None }
    fn items(&self) -> Vec<Self> { vec![] }
    fn unsigned(&self) -> Option<u64> { None }
}
mod sunbird { pub mod plugin { pub mod json { pub use super::super::super::Value; }
    pub mod storage {
        use super::super::super::{BTreeMap, RefCell};
        thread_local! { static DATA: RefCell<BTreeMap<String, String>> = RefCell::new(BTreeMap::new()); }
        pub fn get(key: &str) -> Option<String> { DATA.with_borrow(|data| data.get(key).cloned()) }
        pub fn set(key: &str, value: &str) -> Result<(), ()> {
            DATA.with_borrow_mut(|data| { data.insert(key.to_owned(), value.to_owned()); }); Ok(())
        }
        pub fn saved(key: &str) -> Option<String> { get(key) }
    }
}}
'''
tests = r'''
#[test]
fn configured_progress_is_finite_and_bounded() {
    assert_eq!(production::count_setting(15.9), 15);
    assert_eq!(production::count_setting(999.0), 101);
    assert_eq!(production::count_setting(f64::NAN), 0);
}

#[test]
fn saved_progress_uses_the_account_key_and_json_count() {
    production::save(7, &[11, 12], 15).unwrap();
    assert_eq!(sunbird::plugin::storage::saved("variety-progress:7").as_deref(),
        Some(r#"{"count":15,"games":[11,12]}"#));
    assert!(sunbird::plugin::storage::saved("variety-progress:8").is_none());
}
'''
out = root / "cache/progress-tests"
out.mkdir(parents=True, exist_ok=True)
rs = out / "progress.rs"
rs.write_text(fixture + "mod production {\n" + source + "\n}\n" + tests)
rustc = os.environ.get("RUSTC", "rustc")
subprocess.run([rustc, "--edition=2024", "--test", str(rs), "-o", str(out / "progress-tests")], check=True)
raise SystemExit(subprocess.run([str(out / "progress-tests"), "--nocapture"]).returncode)
