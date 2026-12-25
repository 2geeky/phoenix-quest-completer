"""Build the Sunbird port against a pinned, unmodified host checkout."""
from pathlib import Path
import argparse
import os
import re
import shutil
import subprocess

BINARYEN = "134"
TOOLCHAIN = "+nightly-2026-11-20"

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("sdk", type=Path, help="clean Sunbird checkout at the revision in sunbird.rev")
parser.add_argument("--stock", action="store_true", help="build for upstream Sunbird: no presence or sounds, pins in *-stock files")
parser.add_argument("--update-lock", action="store_true", help="rewrite Cargo.lock from the host's plugin lockfile")
parser.add_argument("--test", action="store_true", help="run the native tests instead of packaging")
args = parser.parse_args()
root = Path(__file__).resolve().parent
sdk = args.sdk.resolve()
suffix = "-stock" if args.stock else ""
workspace = root / f"cache/build{suffix}"
pin = root / f"sunbird{suffix}.rev"
output = root / ("dist/stock" if args.stock else "dist")
plugin = workspace / "phoenix-quests"


def git(*command):
    result = subprocess.run(["git", "-C", str(sdk), *command], capture_output=True, text=True)
    if result.returncode:
        parser.error(f"Cannot inspect the host checkout: {result.stderr.strip()}")
    return result.stdout.strip()


if not (sdk / "crates/plugin-pack/src/main.rs").is_file():
    parser.error("The SDK must contain plugin-pack.")
pinned = pin.read_text().strip()
revision = git("rev-parse", "HEAD")
if revision != pinned:
    parser.error(f"The host is at revision {revision}. {pin.name} requires {pinned}.")
if git("status", "--porcelain"):
    parser.error("The host checkout has local changes. Use a clean checkout.")
wasm_opt = shutil.which(os.environ.get("WASM_OPT", "wasm-opt"))
if not args.test and not wasm_opt:
    parser.error(f"Binaryen {BINARYEN} is required. Put wasm-opt on PATH or set WASM_OPT.")
if not args.test:
    version = subprocess.run([wasm_opt, "--version"], capture_output=True, text=True).stdout
    if not re.search(rf"version {BINARYEN}\b", version):
        parser.error(f"Binaryen {BINARYEN} is required. {wasm_opt} reports: {version.strip() or 'nothing'}")

workspace.mkdir(parents=True, exist_ok=True)
sdk_path = (sdk / "crates/sdk").as_posix().replace('"', '\\"')
(workspace / "Cargo.toml").write_text(
    '[workspace]\nmembers = ["phoenix-quests"]\nresolver = "3"\n'
    '[workspace.package]\nedition = "2024"\npublish = false\n'
    f'[workspace.dependencies]\nsunbird-sdk = {{ path = "{sdk_path}" }}\n'
    '[profile.release]\nopt-level = "z"\nlto = true\npanic = "abort"\nstrip = true\n'
)
shutil.copytree(sdk / "plugins/.cargo", workspace / ".cargo", dirs_exist_ok=True)
shutil.copy2(sdk / "plugins/rust-toolchain.toml", workspace / "rust-toolchain.toml")
shutil.rmtree(plugin, ignore_errors=True)
# Native builds generate the host bindings themselves and read them from here.
shutil.rmtree(workspace / "wit", ignore_errors=True)
shutil.copytree(sdk / "wit", workspace / "wit")
shutil.copytree(root / "plugin", plugin)
if args.stock:
    # plugin-pack takes no feature flags, so turn the default off in the copy.
    manifest = plugin / "Cargo.toml"
    text, found = re.subn(r"(?m)^default = .*$", "default = []", manifest.read_text())
    if found != 1:
        raise SystemExit("plugin/Cargo.toml needs exactly one default feature line.")
    manifest.write_text(text)
lock = workspace / "Cargo.lock"
committed = root / f"Cargo{suffix}.lock"
cargo = os.environ.get("CARGO", "cargo")
resolve = [cargo, TOOLCHAIN, "metadata", "--format-version", "1"]
if args.update_lock:
    # Start from the host's lockfile, so shared packages keep the host's versions.
    shutil.copy2(sdk / "plugins/Cargo.lock", lock)
    subprocess.run(resolve, cwd=workspace, stdout=subprocess.DEVNULL, check=True)
    shutil.copyfile(lock, committed)
shutil.copyfile(committed, lock)
subprocess.run([*resolve, "--locked"], cwd=workspace, stdout=subprocess.DEVNULL, check=True)

if args.test:
    # From outside the workspace, so the wasm target settings in .cargo stay out.
    subprocess.run(
        [cargo, TOOLCHAIN, "test", "--locked", "--manifest-path", str(workspace / "Cargo.toml")],
        cwd=root, check=True,
    )
    raise SystemExit

subprocess.run(
    [cargo, TOOLCHAIN, "run", "--locked", "--profile", "dev-fast", "-p", "plugin-pack", "--",
     str(plugin), "--out", str(output)],
    cwd=sdk, env={**os.environ, "WASM_OPT": wasm_opt}, check=True,
)
# The packager runs cargo without --locked.
if lock.read_bytes() != committed.read_bytes():
    raise SystemExit(f"The build changed Cargo.lock. Run build.py with --update-lock and review {committed.name}.")
