# Build and test

Build a Wasm component from this repository and a separate Sunbird checkout. The result is `dist/phoenix-quests.wasm`, or `dist/stock/phoenix-quests.wasm` for the [stock edition](#stock-edition).

## Host requirements

Use [2geeky/sunbird](https://github.com/2geeky/sunbird) at the revision in [`sunbird.rev`](../sunbird.rev). The build rejects another revision, a modified checkout and untracked files. The pinned revision includes these extensions:

| Interface | Required addition |
| --- | --- |
| `sunbird:plugin/discord-write` | `start-game-session`, `start-game-session-protected`, `game-session`, `suppress-game-activity-for`, and `activity-suppression` |
| `sunbird:plugin/ui` | `play-sound` and the `sound` enum |
| Plugin metadata | Optional `source` URL support for the plugin page |

The plugin manifest sets `min_sunbird` to `2026.12.19.2012`, the first host with the settings sliders and section headers. This is a version gate. It does not test whether a host contains the extensions. Install a host built from compatible source as well as building against its SDK.

Building the plugin does not build, install, or update Sunbird. Use the host repository's own instructions for that separate task.

## Stock edition

The stock edition loads on unmodified [sunbird-tools/sunbird](https://github.com/sunbird-tools/sunbird). Check out a separate clean copy at the revision in [`sunbird-stock.rev`](../sunbird-stock.rev), then:

```sh
python3 build.py ../sunbird-stock --stock
```

`--stock` turns off the plugin's `presence` Cargo feature. It uses its own lockfile, [`Cargo-stock.lock`](../Cargo-stock.lock), and writes to `dist/stock/`. It combines with `--test` and `--update-lock`.

Without the feature the component imports no session, activity suppression or sound API, declares no `source` metadata and has no `hideActivity`, `playSessionTail` or `playSound` settings. [`sessions_off.rs`](../plugin/src/sessions_off.rs) replaces the session module and sends no request.

After building both editions, check them against the stock plugin loader:

```sh
python3 tests/stock_link.py ../sunbird-stock
```

The check copies the host, links the stock component and requires the fork component to be rejected. It does not start the plugin or contact Discord.

## Prerequisites

- Python 3 and Git.
- Rust `nightly-2026-11-20` with the `rust-src` component.
- The `wasm32-unknown-unknown` target.
- A C compiler and the native build tools needed by Sunbird's packager.
- [Binaryen 134](https://github.com/WebAssembly/binaryen/releases). Put `wasm-opt` on `PATH`, or set `WASM_OPT` to its path. The build rejects another version.

## Build the component

Keep the two checkouts separate. For example, place `phoenix-quest-completer` and `sunbird` beside each other. Check out the pinned host revision:

```sh
git -C ../sunbird checkout "$(cat sunbird.rev)"
```

Then build from the Phoenix Quests source checkout:

```sh
python3 build.py ../sunbird
```

Set `CARGO_NET_OFFLINE=true` to prevent network access. The Cargo cache must then already contain the dependencies.

The script:

1. Checks the host revision, that the host checkout is clean, and the Binaryen version.
2. Creates a workspace under `cache/build/`.
3. Copies the plugin source, the host's plugin toolchain configuration and this repository's [`Cargo.lock`](../Cargo.lock).
4. Runs the host packager, which optimizes the module with `wasm-opt`, wraps it as a component and validates it.
5. Writes the component to `dist/phoenix-quests.wasm`.
6. Fails if the build changed the lockfile.

The script does not edit the host checkout. Cargo writes the packager's own build output to the host's ignored `target/` directory.

`CARGO` can select the Cargo executable. The script still selects the pinned nightly toolchain. Generated files stay in the ignored `cache/` and `dist/` directories.

## Update the pinned host or the lockfile

1. Write the new full commit hash to `sunbird.rev`.
2. Check out that revision in the host.
3. Run `python3 build.py ../sunbird --update-lock`. This starts from the host's plugin lockfile and rewrites `Cargo.lock`.
4. Review the diff of `Cargo.lock` and run the suites.

The stock edition follows the same steps with `sunbird-stock.rev`, `--stock` and `Cargo-stock.lock`. A change of the plugin version also needs `--update-lock`, once per edition.

## Install the result

Open Plugins in the compatible Sunbird client. Select **+ File** and choose the component. Review the requested grants and [first-run settings](USAGE.md#first-run).

There are no releases. [CI](../.github/workflows/check.yml) uploads both editions as artifacts on each successful run. GitHub requires a login to download them and deletes them after a while.

Do not install a raw `cdylib` from an intermediate Cargo output directory. Install the component produced in `dist/`.

## Run the tests

Run these commands from the repository root. They do not require a running Discord client.

```sh
python3 build.py ../sunbird --test
```

```sh
python3 tests/build_regression.py
```

The first command needs the same clean host checkout as a build, but not Binaryen. It runs `cargo test` on the plugin crate. A native build takes its host calls from an in-memory fake in [`plugin/src/host/fake.rs`](../plugin/src/host/fake.rs); a Wasm build takes them from the SDK. The second command tests `build.py` itself.

| Module | Coverage |
| --- | --- |
| Panel, `regression_tests` | Base Orb totals, per-run counts, pause and resume, late responses, slot occupancy, queue estimates, long names, preview controls, scans, completion and failure counts, unsupported keys, account cooldowns, account switches, the floating panel and its docked fallback, badge card states and UTC expiry. |
| Engine, `engine_tests` | Achievement fallback retry state, a late video response after pause and resume, and initial start timing after a delayed scan. |
| Desktop play, `play_tests` | Opening heartbeat, request shape, task application selection, queued-request cancellation, stale-account responses, server-confirmed completion, and failure handling. |
| `sessions` | Presence lifetime, session tails, activity restoration, account checks, IPC failure, and sound opt-out. |
| `badge` | Title selection, batching, request JSON, rate limits, pause, stop, late responses and account changes. |
| `progress` | Account-scoped saved game IDs. |
| `traffic` | Write pacing and rate limit cooldowns. |
| `quest` | No quest requests after Discord restricts the account, including queued writes. |
| `achievement` | Achievement request handling. |
| `request_tests` | Request sequences against a scripted fake server: video enrollment, progress and claim, heartbeats, the achievement grant chain, badge batches, rate limits, and dropped writes after pause, stop or an account switch. |
| Build | Rejection of a wrong revision, a modified host checkout and a missing Binaryen. |

The tests do not load the Wasm component. The fake host parses JSON with `serde_json`, not with the host's parser. The fake server returns scripted responses, so the tests do not show how Discord answers these requests.

[CI](../.github/workflows/check.yml) runs these tests, the component build and Wasm Clippy on Linux and macOS, for both editions, links both against the stock loader, and uploads both components.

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

## Account-bound presence repair

This version requires the additive `suppress-game-activity-for(expected-account)` and `start-game-session-protected(application, protection)` imports. A host version number alone cannot establish compatibility. The pinned host revision contains them. Rust compilation checks the SDK-generated bindings. Old hosts reject the component before activation because these imports are absent.

Hide Activity uses the host's account-bound native acquisition. The plugin no longer reads a cached settings snapshot or guesses a default visibility. The host currently supports safe acquisition only on recognized arm64 desktop layouts. Unknown layouts and other architectures return an error. When hiding is requested but unavailable, local presence stays off. REST quest behavior remains unchanged. The plugin never retries through legacy suppression or visible presence.

Protection belongs to one account and one session context. Stop, account changes, missing identity and hiding changes invalidate pending work. A same-account restart gets a new context. Pending starts reserve the quest until completion or cancellation. Late results cannot replace a new session or mark a new run failed. A per-quest pause observed by session synchronization also invalidates that pending reservation.

Every Hide Activity notification invalidates the session context, even when queued changes return the option to its previous value. A hiding change closes associated sessions before releasing protection. Existing live sessions and tails can reopen in the requested mode. The invalidated context retains its account marker until synchronization discards tails owned by a different account. Tail deadlines do not reset. Pending protected RPC work retains host protection until that operation settles or is cancelled. Unload and traps rely on the host's explicit protected-session ownership. A resource drop attempts RPC clear and closes the connection. It does not guarantee a Discord acknowledgement or cleanup after a process crash.

The settings, persistent keys, plugin identity, panel controls, quest credit and reward logic retain their existing behavior. Session acquisition or audio failure does not stop REST reporting. A failed presence attempt stays suppressed for that quest until the session context changes. Stop and restart or changing Hide Activity permits a new attempt.

Offline native tests cover delayed acquisition, concurrent starts, both completion orders, cancellation, stale failures, missing identity, account switching, same-account restart, option changes, tails and audio errors. These fixtures use synthetic identities. They do not establish live logout/login behavior. The account-bound presence safeguards do not make all REST operations transactional. Stop cannot recall an in-flight request. See [the account boundary](ARCHITECTURE.md#stop-and-account-changes) for the surrounding request behavior.

### Recorded verification, 2026-12-18

This is a historical record. It does not cover later changes.

Phoenix 0.1.8 working checkout is based on source revision `4f2eadf7b5881308930e334f82d158bd19197a47`. The matching host revision is `1075d629e7407683896007310f3c3ac5d99f04fd`. The upstream host was checked at `35ee28abfe9cbb7399bf32eb6f5f6635e234a05b`.

| Layer | Result and scope |
| --- | --- |
| Consumer regressions | 33 session, 23 panel and 8 desktop play tests pass. Build-signature checks pass. |
| Full component | Release Wasm validation and strict Wasm Clippy pass. Full components link and instantiate on both reviewed hosts. These linker checks do not call full-plugin init. |
| Trap cleanup | Final-component teardown checks pass on the matching fork. They test host cleanup, without assuming guest destructors execute after a trap. |
| Account/session isolation | Controlled fixtures cover account changes during acquisition and RPC, missing identity, cancellation, duplicate starts, stale results after Stop/restart and previous-account tails after a hiding callback. No live account switching was performed. |
| Native privacy | Real-client checks verify idle-disable release staying off and explicit-enable release restoring on. The host owns these observations; they are separate from consumer fixture results. |
| Full plugin live run | A real local start command ran and server responses accepted desktop and video progress. The final account-marker repair also received a successful heartbeat during a separate short native auto-start run. |

The real-client environment was Sunbird desktop on macOS 27.2.1 (26B131), arm64. Client Settings reported stable 687742 (`66c2368`), desktop `0.0.421 arm64`. Native bundle metadata separately reported `2.0.100825`. The relevant native and host import files matched the reviewed upstream revision byte for byte.

Automatic reward claims stayed off during the bounded runs. Unload and reload succeeded. The final reload used auto-start off, preserved settings were restored, and a later 355-second observation window contained no plugin quest POSTs. This is a bounded REST observation, not proof of local RPC publication or an acknowledged RPC clear.

The live privacy test is documented in the [host review evidence](https://github.com/sunbird-tools/sunbird/pull/787#discussion_r4972927549). The host guide owns the [API security boundary](https://github.com/2geeky/sunbird/blob/main/docs/desktop-plugin-sessions.md). Local RPC publication, an acknowledged RPC clear, full quest completion from start to finish and audible playback remain unverified. Other platforms, native layouts and client builds were not tested live. Earlier mutation and synthetic production-session Wasm checks were not repeated after the final callback repairs.

Verified build SDK: [1075d629](https://github.com/2geeky/sunbird/commit/1075d629e7407683896007310f3c3ac5d99f04fd). The timestamp minimum is `2026.12.19.2012`; the new imports provide the actual capability gate. The current build pins the host revision in `sunbird.rev`.
