"""Reject unsafe SDK signatures before writing a workspace or invoking Cargo."""
from pathlib import Path
import subprocess
import tempfile

root = Path(__file__).resolve().parents[1]
wit = """
resource activity-suppression;
resource game-session;
suppress-game-activity-for: async func(expected-account: snowflake) -> result<activity-suppression, string>;
start-game-session-protected: async func(application: snowflake, protection: borrow<activity-suppression>) -> result<game-session, string>;
start-game-session: async func(application: snowflake) -> result<game-session, string>;
"""
cache = root / "cache"
cache.mkdir(exist_ok=True)
with tempfile.TemporaryDirectory(dir=cache) as folder:
    sdk = Path(folder)
    (sdk / "crates/plugin-pack/src").mkdir(parents=True)
    (sdk / "crates/plugin-pack/src/main.rs").touch()
    (sdk / "wit").mkdir()
    for invalid in (
        wit.replace("suppress-game-activity-for: async", "suppress-game-activity-for:"),
        wit.replace("borrow<activity-suppression>", "own<activity-suppression>"),
        wit.replace("expected-account: snowflake", "restore-shown: bool"),
    ):
        (sdk / "wit/discord.wit").write_text(invalid)
        result = subprocess.run(
            ["python3", str(root / "build.py"), str(sdk)],
            capture_output=True, text=True, timeout=10,
        )
        assert result.returncode == 2, result.stderr
        assert "required account-bound suppression" in result.stderr, result.stderr
print("3 incompatible SDK signatures rejected before Cargo")
