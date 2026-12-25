"""Link built components against upstream Sunbird's own plugin loader.

The stock edition must link and the fork edition must not, so the check cannot
pass by accepting everything. The host checkout is copied, never changed.
"""
from pathlib import Path
import argparse
import os
import subprocess
import tempfile

TEST = r'''
#[cfg(test)]
mod phoenix_link {
   #[test]
   fn phoenix_editions_link_as_expected() {
      let home = std::env::temp_dir().join("phoenix-link");
      let host = super::start(&home).unwrap();
      let read = |key| std::fs::read(std::env::var(key).unwrap()).unwrap();
      if let Err(err) = host.check("phoenix-quests", &read("PHOENIX_STOCK_WASM")).map(|_| ()) {
         panic!("the stock edition does not load: {err}");
      }
      let fork = host.check("phoenix-quests", &read("PHOENIX_FORK_WASM")).map(|_| ());
      match fork {
         Err(super::WasmError::Outdated { detail, .. }) => println!("fork edition rejected: {detail}"),
         other => panic!("the fork edition must fail to link, got {:?}", other.map_err(|err| err.to_string())),
      }
   }
}
'''

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("sdk", type=Path, help="upstream Sunbird checkout at the revision in sunbird-stock.rev")
args = parser.parse_args()
root = Path(__file__).resolve().parent.parent
wasm = {"PHOENIX_STOCK_WASM": root / "dist/stock/phoenix-quests.wasm",
        "PHOENIX_FORK_WASM": root / "dist/phoenix-quests.wasm"}
for path in wasm.values():
    if not path.is_file():
        raise SystemExit(f"Build both editions first. {path} is missing.")

with tempfile.TemporaryDirectory() as scratch:
    host = Path(scratch) / "host"
    subprocess.run(["git", "clone", "-q", "--shared", "--no-checkout", str(args.sdk.resolve()), str(host)], check=True)
    revision = (root / "sunbird-stock.rev").read_text().strip()
    subprocess.run(["git", "-C", str(host), "checkout", "-q", "--detach", revision], check=True)
    with (host / "crates/runtime/src/wasm/mod.rs").open("a") as source:
        source.write(TEST)
    env = {**os.environ, **{key: str(path) for key, path in wasm.items()},
           "CARGO_TARGET_DIR": str(root / "cache/link-target"),
           "CARGO_PROFILE_DEV_DEBUG": "0", "CARGO_INCREMENTAL": "0"}
    # rustup reads the host's own toolchain file.
    env.pop("RUSTUP_TOOLCHAIN", None)
    result = subprocess.run(
        ["cargo", "test", "--locked", "-p", "phoenix-runtime", "--lib", "phoenix_link::", "--", "--nocapture"],
        cwd=host, env=env, capture_output=True, text=True,
    )
    print(result.stdout[-3000:])
    if result.returncode or "1 passed" not in result.stdout:
        raise SystemExit(result.stderr[-4000:])
