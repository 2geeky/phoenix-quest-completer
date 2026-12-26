//! Links the built component against Sunbird's own plugin loader.
//!
//! A copy with one import renamed must be refused, so the check cannot pass by
//! accepting everything. The host checkout is cloned, never changed.

use crate::{Result, pinned, read, succeed};
use std::{fs, io::Write as _, path::Path, process::Command};

const IMPORT: &[u8] = b"sunbird:plugin/storage";
const MISSING_IMPORT: &[u8] = b"sunbird:plugin/storagx";

const HOST_TEST: &str = r#"
#[cfg(test)]
mod phoenix_link {
   #[test]
   fn phoenix_component_links() {
      let home = std::env::temp_dir().join("phoenix-link");
      let host = super::start(&home).unwrap();
      let read = |key| std::fs::read(std::env::var(key).unwrap()).unwrap();
      if let Err(err) = host.check("phoenix-quests", &read("PHOENIX_WASM")).map(|_| ()) {
         panic!("the component does not load: {err}");
      }
      match host.check("phoenix-quests", &read("PHOENIX_BROKEN_WASM")).map(|_| ()) {
         Err(err) if err.to_string().contains("sunbird:plugin/storagx") => println!("renamed import rejected: {err}"),
         other => panic!("the renamed import must be refused, got {:?}", other.map_err(|err| err.to_string())),
      }
   }
}
"#;

pub fn check(root: &Path, sdk: &Path) -> Result {
   let wasm = root.join("dist/phoenix-quests.wasm");
   let built = read(&wasm).map_err(|err| format!("Build the component first. {err}"))?;
   let broken = root.join("cache/link-broken.wasm");
   fs::create_dir_all(root.join("cache")).map_err(|err| format!("Cannot create cache: {err}"))?;
   fs::write(&broken, rename_import(built)?).map_err(|err| format!("Cannot write {}: {err}", broken.display()))?;

   let host = root.join("cache/link-host");
   if host.exists() {
      fs::remove_dir_all(&host).map_err(|err| format!("Cannot remove {}: {err}", host.display()))?;
   }
   succeed(Command::new("git").args(["clone", "-q", "--shared", "--no-checkout"]).arg(sdk).arg(&host))?;
   succeed(Command::new("git").arg("-C").arg(&host).args(["checkout", "-q", "--detach", &pinned(root)?]))?;
   fs::OpenOptions::new()
      .append(true)
      .open(host.join("crates/runtime/src/wasm/mod.rs"))
      .and_then(|mut source| source.write_all(HOST_TEST.as_bytes()))
      .map_err(|err| format!("Cannot add the link test to the host copy: {err}"))?;

   let output = Command::new("cargo")
      .args(["test", "--locked", "-p", "phoenix-runtime", "--lib", "phoenix_link::", "--", "--nocapture"])
      .current_dir(&host)
      .env("PHOENIX_WASM", &wasm)
      .env("PHOENIX_BROKEN_WASM", &broken)
      .env("CARGO_TARGET_DIR", root.join("cache/link-target"))
      .env("CARGO_PROFILE_DEV_DEBUG", "0")
      .env("CARGO_INCREMENTAL", "0")
      // rustup reads the host's own toolchain file.
      .env_remove("RUSTUP_TOOLCHAIN")
      .env_remove("CARGO")
      .env_remove("CARGO_MANIFEST_DIR")
      .output()
      .map_err(|err| format!("Cannot run cargo: {err}"))?;
   let report = String::from_utf8_lossy(&output.stdout);
   println!("{}", report.trim());
   if !output.status.success() || !report.contains("1 passed") {
      let errors = String::from_utf8_lossy(&output.stderr);
      let tail = errors.lines().rev().take(60).collect::<Vec<_>>();
      return Err(tail.into_iter().rev().collect::<Vec<_>>().join("\n"));
   }
   Ok(())
}

/// Renames one import everywhere, without changing any length.
pub(crate) fn rename_import(mut wasm: Vec<u8>) -> Result<Vec<u8>> {
   let found: Vec<usize> = wasm
      .windows(IMPORT.len())
      .enumerate()
      .filter_map(|(at, window)| (window == IMPORT).then_some(at))
      .collect();
   if found.is_empty() {
      return Err("The component has no storage import to rename.".to_owned());
   }
   for at in found {
      wasm[at..at + MISSING_IMPORT.len()].copy_from_slice(MISSING_IMPORT);
   }
   Ok(wasm)
}
