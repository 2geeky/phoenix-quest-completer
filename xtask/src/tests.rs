//! A wrong or dirty host checkout is rejected before a workspace is written or
//! Cargo runs.

use super::*;

struct Scratch(PathBuf);

impl Drop for Scratch {
   fn drop(&mut self) {
      let _ = fs::remove_dir_all(&self.0);
   }
}

fn commit(host: &Path) -> String {
   for args in [&["add", "."][..], &["commit", "--quiet", "--no-verify", "-m", "host"]] {
      let identity = ["-c", "user.name=test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgsign=false"];
      succeed(Command::new("git").arg("-C").arg(host).args(identity).args(args)).unwrap();
   }
   git(host, &["rev-parse", "HEAD"]).unwrap()
}

#[test]
fn a_wrong_or_edited_host_is_rejected_before_cargo() {
   let scratch = Scratch(env::temp_dir().join(format!("phoenix-xtask-{}", std::process::id())));
   let project = scratch.0.join("project");
   let host = scratch.0.join("host");
   let main = host.join("crates/plugin-pack/src/main.rs");
   fs::create_dir_all(&project).unwrap();
   fs::create_dir_all(main.parent().unwrap()).unwrap();
   fs::write(&main, "").unwrap();
   succeed(Command::new("git").args(["init", "--quiet"]).arg(&host)).unwrap();
   let head = commit(&host);
   let rejected = |message: &str| {
      let error = build(&project, &host, Task::Build, false, "missing-wasm-opt").unwrap_err();
      assert!(error.contains(message), "{error}");
      assert!(!project.join("cache").exists());
   };

   fs::write(project.join("sunbird.rev"), "0".repeat(40)).unwrap();
   rejected("sunbird.rev requires");
   fs::write(project.join("sunbird.rev"), format!("{head}\n")).unwrap();
   fs::write(&main, "edited\n").unwrap();
   rejected("local changes");
   fs::write(&main, "").unwrap();
   fs::write(host.join("untracked.rs"), "").unwrap();
   rejected("local changes");
   fs::remove_file(host.join("untracked.rs")).unwrap();
   rejected("Binaryen");
}

#[test]
fn the_broken_copy_differs_only_in_the_renamed_import() {
   let renamed = link::rename_import(b"a sunbird:plugin/storage@1 b".to_vec()).unwrap();
   assert_eq!(renamed, b"a sunbird:plugin/storagx@1 b");
   assert!(link::rename_import(b"no imports".to_vec()).is_err());
}
