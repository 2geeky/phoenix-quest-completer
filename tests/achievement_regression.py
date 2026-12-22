"""Check the user-facing Discord Says progress failure hint."""
from pathlib import Path
import os
import subprocess

root = Path(__file__).resolve().parents[1]
source = (root / "plugin/src/achievement.rs").read_text()
helper = source[source.index("fn progress_error("):source.index("/// Deletes the grants")]
tests = r'''
#[test]
fn server_errors_suggest_disabling_the_bypass() {
    for status in [500, 503, 599] {
        let message = progress_error(status);
        assert!(message.contains(&format!("HTTP {status}")));
        assert!(message.contains("Turn off Achievement bypass and retry"));
        assert!(message.contains("normal heartbeats may also fail"));
    }
}

#[test]
fn other_errors_keep_their_original_message() {
    assert_eq!(progress_error(403), "discordsays progress returned HTTP 403");
}
'''
output = root / "cache/achievement-tests"
output.mkdir(parents=True, exist_ok=True)
source_file = output / "achievement.rs"
source_file.write_text(helper + tests)
subprocess.run([os.environ.get("RUSTC", "rustc"), "--edition=2024", "--test", str(source_file), "-o", str(output / "achievement-tests")], check=True)
raise SystemExit(subprocess.run([str(output / "achievement-tests")]).returncode)
