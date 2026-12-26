# Build and test

Build a Wasm component from this repository and a separate Sunbird checkout. The result is `dist/phoenix-quests.wasm`.

## Host requirements

Use [sunbird-tools/sunbird](https://github.com/sunbird-tools/sunbird) at the revision in [`sunbird.rev`](../sunbird.rev). The build rejects another revision, a modified checkout and untracked files.

The plugin manifest sets `min_sunbird` to `2026.12.19.2012`, the first host with the settings sliders and section headers. This is a version gate only.

Building the plugin does not build, install, or update Sunbird. Use the host repository's own instructions for that separate task.

## Prerequisites

- Git.
- Rust `nightly-2026-11-20` with the `rust-src` component.
- The `wasm32-unknown-unknown` target.
- A C compiler and the native build tools needed by Sunbird's packager.
- [Binaryen 134](https://github.com/WebAssembly/binaryen/releases). Put `wasm-opt` on `PATH`, or set `WASM_OPT` to its path. The build rejects another version.

## Build the component

Keep the two checkouts separate. For example, place `phoenix-quest-completer` and `sunbird` beside each other. Check out the pinned host revision:

```sh
git -C ../sunbird checkout "$(cat sunbird.rev)"
```

Then build from the root of this repository:

```sh
cargo xtask build ../sunbird
```

Set `CARGO_NET_OFFLINE=true` to prevent network access. The Cargo cache must then already contain the dependencies.

`cargo xtask` is an alias in [`.cargo/config.toml`](../.cargo/config.toml) for the build tool in [`xtask/`](../xtask). The build:

1. Checks the host revision, that the host checkout is clean, and the Binaryen version.
2. Creates a workspace under `cache/build/`.
3. Copies the plugin source, the host's plugin toolchain configuration and this repository's [`Cargo.lock`](../Cargo.lock).
4. Runs the host packager, which optimizes the module with `wasm-opt`, wraps it as a component and validates it.
5. Writes the component to `dist/phoenix-quests.wasm`.
6. Fails if the build changed the lockfile.

The tool does not edit the host checkout. Cargo writes the packager's own build output to the host's ignored `target/` directory. The pinned nightly toolchain builds the plugin. Generated files stay in the ignored `cache/` and `dist/` directories.

## Update the pinned host or the lockfile

1. Write the new full commit hash to `sunbird.rev`.
2. Check out that revision in the host.
3. Run `cargo xtask build ../sunbird --update-lock`. This starts from the host's plugin lockfile and rewrites `Cargo.lock`.
4. Review the diff of `Cargo.lock` and run the tests.

A change of the plugin version also needs `--update-lock`.

## Install the result

Open Plugins in the compatible Sunbird client. Select **+ File** and choose the component. Review the requested grants and [first-run settings](USAGE.md#first-run).

There are no releases. [CI](../.github/workflows/check.yml) uploads the component as an artifact on each successful run. GitHub requires a login to download them and deletes them after a while.

Do not install a raw `cdylib` from an intermediate Cargo output directory. Install the component produced in `dist/`.

## Run the tests

Run these commands from the repository root. They do not require a running Discord client.

```sh
cargo xtask test ../sunbird
```

```sh
cargo test --locked --manifest-path xtask/Cargo.toml
```

```sh
cargo xtask link ../sunbird
```

The first command needs the same clean host checkout as a build, but not Binaryen. It runs `cargo test` on the plugin crate. A native build takes its host calls from an in-memory fake in [`plugin/src/host/fake.rs`](../plugin/src/host/fake.rs); a Wasm build takes them from the SDK. The second command tests the build tool itself. The third needs a built component. It copies the host, links the component with the host's plugin loader, and requires a copy with one renamed import to be rejected. It does not start the plugin or contact Discord.

| Module | Coverage |
| --- | --- |
| Panel, `regression_tests` | Base Orb totals, per-run counts, pause and resume, late responses, slot occupancy, queue estimates, long names, preview controls, scans, completion and failure counts, unsupported keys, account cooldowns, account switches, the floating panel and its docked fallback, badge card states and UTC expiry. |
| Engine, `engine_tests` | Achievement fallback retry state, a late video response after pause and resume, and initial start timing after a delayed scan. |
| Desktop play, `play_tests` | Opening heartbeat, request shape, task application selection, queued-request cancellation, stale-account responses, server-confirmed completion, and failure handling. |
| `badge` | Title selection, batching, request JSON, rate limits, pause, stop, late responses and account changes. |
| `progress` | Account-scoped saved game IDs. |
| `traffic` | Write pacing and rate limit cooldowns. |
| `quest` | No quest requests after Discord restricts the account, including queued writes. |
| `achievement` | Achievement request handling. |
| `request_tests` | Request sequences against a scripted fake server: video enrollment, progress and claim, heartbeats, the achievement grant chain, badge batches, rate limits, and dropped writes after pause, stop or an account switch. |
| Build tool | Rejection of a wrong revision, a modified host checkout and a missing Binaryen. |

The native tests do not load the Wasm component. The fake host parses JSON with `serde_json`, not with the host's parser. The fake server returns scripted responses, so the tests do not show how Discord answers these requests.

[CI](../.github/workflows/check.yml) runs these tests, the component build, Wasm Clippy and the link check on Linux and macOS, and uploads the component.

Host runtime tests and live client checks are separate. Report them separately in a contribution. A successful local test run does not establish full quest completion.

## Build problems

| Symptom | Action |
| --- | --- |
| `The SDK must contain plugin-pack` | Pass the Sunbird repository root, not its `plugins/` or `crates/sdk/` directory. |
| Wrong host revision | Check out the revision in `sunbird.rev`. |
| Host checkout has local changes | Use a separate clean checkout or worktree. |
| Binaryen is required | Install the version that the message names, or set `WASM_OPT`. |
| `--locked` fails | The lockfile does not match the workspace. See [the update steps](#update-the-pinned-host-or-the-lockfile). |
| Offline package resolution fails | Unset `CARGO_NET_OFFLINE` for one build. |
| Rust source or target is missing | Check the pinned toolchain's installed components and targets. |
