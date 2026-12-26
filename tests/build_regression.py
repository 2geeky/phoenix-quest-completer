"""Reject a wrong or dirty host checkout before writing a workspace or invoking Cargo."""
from pathlib import Path
import os
import shutil
import subprocess
import sys
import tempfile

root = Path(__file__).resolve().parents[1]
cache = root / "cache"
cache.mkdir(exist_ok=True)


def git(folder, *command):
    identity = ["-c", "user.name=test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgsign=false"]
    result = subprocess.run(["git", "-C", str(folder), *identity, *command], capture_output=True, text=True, check=True)
    return result.stdout.strip()


with tempfile.TemporaryDirectory(dir=cache) as folder:
    project = Path(folder) / "project"
    host = Path(folder) / "host"
    project.mkdir()
    shutil.copy2(root / "build.py", project)
    (host / "crates/plugin-pack/src").mkdir(parents=True)
    (host / "crates/plugin-pack/src/main.rs").touch()
    git(host, "init", "--quiet")
    git(host, "add", ".")
    git(host, "commit", "--quiet", "--no-verify", "-m", "host")
    head = git(host, "rev-parse", "HEAD")

    def rejected(message, *options):
        result = subprocess.run(
            [sys.executable, str(project / "build.py"), str(host), *options],
            capture_output=True, text=True, timeout=10,
            env={**os.environ, "CARGO": "must-not-run", "WASM_OPT": "missing-wasm-opt"},
        )
        assert result.returncode == 2, result.stderr
        assert message in result.stderr, result.stderr
        assert not (project / "cache").exists()

    (project / "sunbird.rev").write_text("0" * 40 + "\n")
    rejected("sunbird.rev requires")
    (project / "sunbird.rev").write_text(head + "\n")
    (project / "sunbird-stock.rev").write_text("1" * 40 + "\n")
    rejected("sunbird-stock.rev requires", "--stock")
    (host / "crates/plugin-pack/src/main.rs").write_text("edited\n")
    rejected("local changes")
    git(host, "checkout", "--quiet", ".")
    (host / "untracked.rs").touch()
    rejected("local changes")
    (host / "untracked.rs").unlink()
    rejected("Binaryen")
print("Wrong revision, edited host, untracked file and missing Binaryen rejected before Cargo")
