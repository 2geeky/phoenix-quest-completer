//! Build and check the plugin against a pinned, unmodified Sunbird checkout.

use std::{
   env, fs,
   path::{Path, PathBuf},
   process::{Command, Stdio},
};

mod link;
#[cfg(test)]
mod tests;

const BINARYEN: &str = "134";
const TOOLCHAIN: &str = "+nightly-2026-11-20";
const USAGE: &str = "usage: cargo xtask <build|test|link> <Sunbird checkout> [--update-lock]";

type Result<T = ()> = std::result::Result<T, String>;

#[derive(Clone, Copy, PartialEq)]
enum Task {
   /// Package the component into `dist/`.
   Build,
   /// Run the native tests.
   Test,
}

fn main() {
   if let Err(error) = run(env::args().skip(1).collect()) {
      eprintln!("xtask: {error}");
      std::process::exit(1);
   }
}

fn run(args: Vec<String>) -> Result {
   let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().ok_or("xtask has no parent folder")?;
   let update_lock = args.iter().any(|arg| arg == "--update-lock");
   let positional: Vec<&str> = args.iter().map(String::as_str).filter(|arg| *arg != "--update-lock").collect();
   let [task, sdk] = positional[..] else { return Err(USAGE.to_owned()) };
   let sdk = fs::canonicalize(sdk).map_err(|err| format!("Cannot open {sdk}: {err}"))?;
   let wasm_opt = env::var("WASM_OPT").unwrap_or_else(|_| "wasm-opt".to_owned());
   match task {
      "build" => build(root, &sdk, Task::Build, update_lock, &wasm_opt),
      "test" => build(root, &sdk, Task::Test, update_lock, &wasm_opt),
      "link" if !update_lock => link::check(root, &sdk),
      _ => Err(USAGE.to_owned()),
   }
}

/// Checks the host checkout, generates the workspace, then tests or packages.
/// Nothing is written and Cargo does not run until every check passes.
fn build(root: &Path, sdk: &Path, task: Task, update_lock: bool, wasm_opt: &str) -> Result {
   check_host(root, sdk)?;
   let wasm_opt = match task {
      Task::Build => Some(binaryen(wasm_opt)?),
      Task::Test => None,
   };

   let workspace = root.join("cache/build");
   let plugin = workspace.join("phoenix-quests");
   let lock = workspace.join("Cargo.lock");
   let committed = root.join("Cargo.lock");
   generate(root, sdk, &workspace, &plugin)?;

   let resolve = || {
      let mut command = cargo(&workspace);
      command.args(["metadata", "--format-version", "1"]).stdout(Stdio::null());
      command
   };
   if update_lock {
      // Start from the host's lockfile, so shared packages keep the host's versions.
      copy(&sdk.join("plugins/Cargo.lock"), &lock)?;
      succeed(&mut resolve())?;
      copy(&lock, &committed)?;
   }
   copy(&committed, &lock)?;
   succeed(resolve().arg("--locked"))?;

   let Some(wasm_opt) = wasm_opt else {
      // From outside the workspace, so the wasm target settings in .cargo stay out.
      return succeed(cargo(root).args(["test", "--locked", "--manifest-path"]).arg(workspace.join("Cargo.toml")));
   };
   succeed(
      cargo(sdk)
         .args(["run", "--locked", "--profile", "dev-fast", "-p", "plugin-pack", "--"])
         .arg(&plugin)
         .arg("--out")
         .arg(root.join("dist"))
         .env("WASM_OPT", wasm_opt),
   )?;
   // The packager runs cargo without --locked.
   if read(&lock)? != read(&committed)? {
      return Err("The build changed Cargo.lock. Run the build with --update-lock and review Cargo.lock.".to_owned());
   }
   Ok(())
}

fn check_host(root: &Path, sdk: &Path) -> Result {
   if !sdk.join("crates/plugin-pack/src/main.rs").is_file() {
      return Err("The SDK must contain plugin-pack.".to_owned());
   }
   let pinned = pinned(root)?;
   let revision = git(sdk, &["rev-parse", "HEAD"])?;
   if revision != pinned {
      return Err(format!("The host is at revision {revision}. sunbird.rev requires {pinned}."));
   }
   if !git(sdk, &["status", "--porcelain"])?.is_empty() {
      return Err("The host checkout has local changes. Use a clean checkout.".to_owned());
   }
   Ok(())
}

pub(crate) fn pinned(root: &Path) -> Result<String> {
   Ok(String::from_utf8_lossy(&read(&root.join("sunbird.rev"))?).trim().to_owned())
}

/// The full path of a `wasm-opt` of the pinned version.
fn binaryen(wasm_opt: &str) -> Result<PathBuf> {
   let found = if Path::new(wasm_opt).components().count() > 1 {
      fs::canonicalize(wasm_opt).ok()
   } else {
      let name = format!("{wasm_opt}{}", env::consts::EXE_SUFFIX);
      env::split_paths(&env::var_os("PATH").unwrap_or_default())
         .map(|folder| folder.join(&name))
         .find(|path| path.is_file())
   };
   let Some(found) = found else {
      return Err(format!("Binaryen {BINARYEN} is required. Put wasm-opt on PATH or set WASM_OPT."));
   };
   let report = Command::new(&found)
      .arg("--version")
      .output()
      .map_err(|err| format!("Binaryen {BINARYEN} is required. {}: {err}", found.display()))?;
   let report = String::from_utf8_lossy(&report.stdout);
   let version = report.split_once("version ").and_then(|(_, rest)| rest.split_whitespace().next());
   if version != Some(BINARYEN) {
      return Err(format!("Binaryen {BINARYEN} is required. {} reports: {}", found.display(), report.trim()));
   }
   Ok(found)
}

/// Writes the plugin workspace from the host's settings and this repository's source.
fn generate(root: &Path, sdk: &Path, workspace: &Path, plugin: &Path) -> Result {
   fs::create_dir_all(workspace).map_err(|err| format!("Cannot create {}: {err}", workspace.display()))?;
   let sdk_crate = sdk.join("crates/sdk").to_string_lossy().replace('\\', "/").replace('"', "\\\"");
   write(
      &workspace.join("Cargo.toml"),
      &format!(
         r#"[workspace]
members = ["phoenix-quests"]
resolver = "3"
[workspace.package]
edition = "2024"
publish = false
[workspace.dependencies]
sunbird-sdk = {{ path = "{sdk_crate}" }}
[profile.release]
opt-level = "z"
lto = true
panic = "abort"
strip = true
"#
      ),
   )?;
   copy_tree(&sdk.join("plugins/.cargo"), &workspace.join(".cargo"))?;
   copy(&sdk.join("plugins/rust-toolchain.toml"), &workspace.join("rust-toolchain.toml"))?;
   // Native builds generate the host bindings themselves and read them from `wit`.
   for (from, to) in [(sdk.join("wit"), workspace.join("wit")), (root.join("plugin"), plugin.to_path_buf())] {
      if to.exists() {
         fs::remove_dir_all(&to).map_err(|err| format!("Cannot remove {}: {err}", to.display()))?;
      }
      copy_tree(&from, &to)?;
   }
   Ok(())
}

/// The pinned toolchain's Cargo, run in `folder`.
fn cargo(folder: &Path) -> Command {
   let mut command = Command::new("cargo");
   // `cargo xtask` sets these for its own toolchain.
   command.arg(TOOLCHAIN).current_dir(folder).env_remove("CARGO").env_remove("RUSTUP_TOOLCHAIN");
   command
}

pub(crate) fn succeed(command: &mut Command) -> Result {
   let status = command.status().map_err(|err| format!("Cannot run {command:?}: {err}"))?;
   if status.success() { Ok(()) } else { Err(format!("{command:?} failed with {status}")) }
}

fn git(folder: &Path, args: &[&str]) -> Result<String> {
   let output = Command::new("git")
      .arg("-C")
      .arg(folder)
      .args(args)
      .output()
      .map_err(|err| format!("Cannot run git: {err}"))?;
   if !output.status.success() {
      return Err(format!("Cannot inspect the host checkout: {}", String::from_utf8_lossy(&output.stderr).trim()));
   }
   Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

pub(crate) fn read(path: &Path) -> Result<Vec<u8>> {
   fs::read(path).map_err(|err| format!("Cannot read {}: {err}", path.display()))
}

pub(crate) fn write(path: &Path, text: &str) -> Result {
   fs::write(path, text).map_err(|err| format!("Cannot write {}: {err}", path.display()))
}

fn copy(from: &Path, to: &Path) -> Result {
   fs::copy(from, to).map(drop).map_err(|err| format!("Cannot copy {} to {}: {err}", from.display(), to.display()))
}

fn copy_tree(from: &Path, to: &Path) -> Result {
   let list = |err| format!("Cannot list {}: {err}", from.display());
   fs::create_dir_all(to).map_err(|err| format!("Cannot create {}: {err}", to.display()))?;
   for entry in fs::read_dir(from).map_err(list)? {
      let entry = entry.map_err(list)?;
      let target = to.join(entry.file_name());
      if entry.path().is_dir() {
         copy_tree(&entry.path(), &target)?;
      } else {
         copy(&entry.path(), &target)?;
      }
   }
   Ok(())
}
