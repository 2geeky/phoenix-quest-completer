"""Build the Sunbird port using a separate SDK checkout."""
from pathlib import Path
import argparse
import os
import shutil
import subprocess

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("sdk", type=Path, help="Sunbird checkout with the desktop session extensions")
args = parser.parse_args()
root = Path(__file__).resolve().parent
sdk = args.sdk.resolve()
workspace = root / "cache/build"
plugin = workspace / "phoenix-quests"
if not (sdk / "crates/plugin-pack/src/main.rs").is_file():
    parser.error("The SDK must contain plugin-pack.")
# Check complete signatures. A name match cannot prove the account-bound contract.
wit = "".join((sdk / "wit/discord.wit").read_text().split())
required = (
    "resource activity-suppression;",
    "resource game-session;",
    "suppress-game-activity-for: async func(expected-account: snowflake) -> result<activity-suppression, string>;",
    "start-game-session-protected: async func(application: snowflake, protection: borrow<activity-suppression>) -> result<game-session, string>;",
    "start-game-session: async func(application: snowflake) -> result<game-session, string>;",
)
if any("".join(signature.split()) not in wit for signature in required):
    parser.error("The SDK lacks the required account-bound suppression and protected session signatures.")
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
shutil.copytree(root / "plugin", plugin, dirs_exist_ok=True)
lock = workspace / "Cargo.lock"
shutil.copy2(sdk / "plugins/Cargo.lock", lock)
with lock.open("a") as output:
    output.write('\n[[package]]\nname = "phoenix-quests"\nversion = "0.1.9"\ndependencies = ["sunbird-sdk"]\n')
# Resolve this smaller workspace without upgrading the SDK's locked packages.
subprocess.run([os.environ.get("CARGO", "cargo"), "+nightly-2026-11-20", "metadata", "--offline", "--format-version", "1"], cwd=workspace, stdout=subprocess.DEVNULL, check=True)
pack = sdk / "crates/plugin-pack/src/main.rs"
original = pack.read_text()
modified = original
start = modified.find('   let optimized = target.join(format!("{name}.opt.wasm"));')
if start >= 0:
    end = modified.index("   let listed = manifest(&module)", start)
    modified = modified[:start] + '   let module = std::fs::read(&module_path).with_context(|| module_path.display().to_string())?;\n' + modified[end:]
    modified = modified.replace("fn finish(name: &str, target: &Path, out: &Path, build: Build)", "fn finish(name: &str, target: &Path, out: &Path, _build: Build)")
modified = modified.replace('.arg("build")\n', '.arg("build")\n      .arg("--locked")\n') if '.arg("--locked")' not in modified else modified
pack.write_text(modified)
try:
    subprocess.run([os.environ.get("CARGO", "cargo"), "+nightly-2026-11-20", "run", "--locked", "--profile", "dev-fast", "-p", "plugin-pack", "--", str(plugin), "--out", str(root / "dist")], cwd=sdk, check=True)
finally:
    pack.write_text(original)
