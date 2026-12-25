# Build and test

Build a Wasm component from this repository and a separate Sunbird checkout. The result is `dist/phoenix-quests.wasm`.

## Host requirements

Use [2geeky/sunbird](https://github.com/2geeky/sunbird). The previous baseline `1016652` cannot load this version. Use the account-bound API from [Sunbird fork PR #7](https://github.com/2geeky/sunbird/pull/7). The verified immutable build revision is recorded in the repair evidence. It includes these extensions:

| Interface | Required addition |
| --- | --- |
| `sunbird:plugin/discord-write` | `start-game-session`, `start-game-session-protected`, `game-session`, `suppress-game-activity-for`, and `activity-suppression` |
| `sunbird:plugin/ui` | `play-sound` and the `sound` enum |
| Plugin metadata | Optional `source` URL support for the plugin page |

The plugin manifest sets `min_sunbird` to `2026.12.19.2012`, the first host with the settings sliders and section headers. This is a version gate. It does not test whether a host contains the extensions. Install a host built from compatible source as well as building against its SDK.

Building the plugin does not build, install, or update Sunbird. Use the host repository's own instructions for that separate task.

## Prerequisites

- Python 3.
- Rust `nightly-2026-11-20` with the `rust-src` component.
- The `wasm32-unknown-unknown` target.
- A C compiler and the native build tools needed by Sunbird's packager.
- Cached Cargo dependencies for the host workspace and its plugin workspace.

The script resolves plugin metadata in offline mode. It cannot start from an empty dependency cache. Prepare dependencies using the host's build instructions before running it. Set `CARGO_NET_OFFLINE=true` to prevent network access during the complete build.

## Build the component

Keep the two checkouts separate. For example, place `phoenix-quest-completer` and `sunbird` beside each other. Run this command from the Phoenix Quests source checkout:

```sh
CARGO_NET_OFFLINE=true python3 build.py ../sunbird
```

The script checks for the host packager and the session API. It then:

1. Creates a workspace under `cache/build/`.
2. Copies the plugin source and the host's plugin toolchain configuration.
3. Copies the host's plugin lockfile and resolves the smaller workspace offline.
4. Invokes the host packager with locked dependencies.
5. Writes the component to `dist/phoenix-quests.wasm`.

The build currently skips the packager's Binaryen optimization stage. It retains component creation and validation. See [build boundaries](ARCHITECTURE.md#build-boundaries).

The script temporarily edits `crates/plugin-pack/src/main.rs` in the host checkout. It restores the original text in a `finally` block. Use a dedicated checkout with no edits to that file. Do not run another build or edit that file at the same time. A forced process termination can prevent restoration. Check the host's Git diff after an interrupted build.

`CARGO` can select the Cargo executable. The script still selects the pinned nightly toolchain. Generated files stay in the ignored `cache/` and `dist/` directories.

## Install the result

Open Plugins in the compatible Sunbird client. Select **+ File** and choose the component. Review the requested grants and [first-run settings](USAGE.md#first-run).

The repository provides no prebuilt Wasm downloads. Do not install a raw `cdylib` from an intermediate Cargo output directory. Install the component produced in `dist/`.

## Run the regression suites

Run these commands from the repository root. They use the installed toolchain and local stubs. They do not require a running Discord client.

```sh
rustup run nightly-2026-11-20 python3 tests/panel_regression.py
rustup run nightly-2026-11-20 python3 tests/scheduler_regression.py
rustup run nightly-2026-11-20 python3 tests/video_regression.py
rustup run nightly-2026-11-20 python3 tests/play_regression.py
rustup run nightly-2026-11-20 python3 tests/session_regression.py
rustup run nightly-2026-11-20 python3 tests/badge_regression.py
rustup run nightly-2026-11-20 python3 tests/progress_regression.py
rustup run nightly-2026-11-20 python3 tests/traffic_regression.py
rustup run nightly-2026-11-20 python3 tests/suspension_regression.py
rustup run nightly-2026-11-20 python3 tests/achievement_regression.py
rustup run nightly-2026-11-20 python3 tests/achievement_fallback_regression.py
rustup run nightly-2026-11-20 python3 tests/build_regression.py
```

| Suite | Coverage |
| --- | --- |
| Panel, 38 tests | Base Orb totals, per-run counts, pause and resume, late responses, slot occupancy, queue estimates, long names, preview controls, scans, completion and failure counts, unsupported keys, account cooldowns, account switches, badge card states and UTC expiry. |
| Scheduler, 1 test | Initial start timing after a delayed scan. |
| Video, 1 test | Pending response after a single-quest pause and resume. |
| Desktop play, 9 tests | Opening heartbeat, request shape, task application selection, queued-request cancellation, stale-account responses, server-confirmed completion, and failure handling. |
| Sessions, 37 tests | Presence lifetime, session tails, activity restoration, account checks, IPC failure, and sound opt-out. |
| Badge, 9 tests | Title selection, batching, request JSON, rate limits, pause, stop, late responses and account changes. |
| Badge progress, 1 test | Account-scoped saved game IDs. |
| Traffic, 3 tests | Write pacing and rate limit cooldowns. |
| Suspension, 4 tests | No quest requests after Discord restricts the account, including queued writes. |
| Achievement, 3 tests | Achievement request handling. |
| Achievement fallback, 2 tests | Retry state of the OAuth fallback. |
| Build | Rejection of incompatible SDK signatures. |

The Python runners extract production functions into small native Rust test programs. They replace host services with fixtures. The tests do not load the complete Wasm plugin. They do not cover the full JSON parser, complete video and activity flows, OAuth fallback, or reward claims.

Host runtime tests, platform builds, and live client checks are separate. Report them separately in a contribution. A successful local test run does not establish full quest completion.

## Build problems

| Symptom | Action |
| --- | --- |
| `The SDK must contain plugin-pack` | Pass the Sunbird repository root, not its `plugins/` or `crates/sdk/` directory. |
| Missing desktop session extensions | Use the compatible host baseline. Stock Sunbird is insufficient. |
| Offline package resolution fails | Prepare the host's locked dependencies. Do not update lockfiles merely to hide the failure. |
| Rust source or target is missing | Check the pinned toolchain's installed components and targets. |
| Host packager changed after an interrupted build | Inspect its diff and restore only the temporary build-script edits. Preserve unrelated work. |

## Account-bound presence repair

This version requires the additive `suppress-game-activity-for(expected-account)` and `start-game-session-protected(application, protection)` imports. A host version number alone cannot establish compatibility. The build checks their full WIT signatures. Rust compilation checks the SDK-generated bindings. Old hosts reject the component before activation because these imports are absent.

Hide Activity uses the host's account-bound native acquisition. The plugin no longer reads a cached settings snapshot or guesses a default visibility. The host currently supports safe acquisition only on recognized arm64 desktop layouts. Unknown layouts and other architectures return an error. When hiding is requested but unavailable, local presence stays off. REST quest behavior remains unchanged. The plugin never retries through legacy suppression or visible presence.

Protection belongs to one account and one session context. Stop, account changes, missing identity and hiding changes invalidate pending work. A same-account restart gets a new context. Pending starts reserve the quest until completion or cancellation. Late results cannot replace a new session or mark a new run failed. A per-quest pause observed by session synchronization also invalidates that pending reservation.

Every Hide Activity notification invalidates the session context, even when queued changes return the option to its previous value. A hiding change closes associated sessions before releasing protection. Existing live sessions and tails can reopen in the requested mode. The invalidated context retains its account marker until synchronization discards tails owned by a different account. Tail deadlines do not reset. Pending protected RPC work retains host protection until that operation settles or is cancelled. Unload and traps rely on the host's explicit protected-session ownership. A resource drop attempts RPC clear and closes the connection. It does not guarantee a Discord acknowledgement or cleanup after a process crash.

The settings, persistent keys, plugin identity, panel controls, quest credit and reward logic retain their existing behavior. Session acquisition or audio failure does not stop REST reporting. A failed presence attempt stays suppressed for that quest until the session context changes. Stop and restart or changing Hide Activity permits a new attempt.

Offline native tests cover delayed acquisition, concurrent starts, both completion orders, cancellation, stale failures, missing identity, account switching, same-account restart, option changes, tails and audio errors. These fixtures use synthetic identities. They do not establish live logout/login behavior. The account-bound presence safeguards do not make all REST operations transactional. Some generic retry paths lack equivalent checks at every wait and response, and Stop cannot recall an in-flight request. See [the account boundary](ARCHITECTURE.md#stop-and-account-changes) for the surrounding request behavior.

### Recorded verification, 2026-12-18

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

Verified build SDK: [1075d629](https://github.com/2geeky/sunbird/commit/1075d629e7407683896007310f3c3ac5d99f04fd). The timestamp minimum is `2026.12.19.2012`; the new imports provide the actual capability gate. Run `python3 tests/build_regression.py` to check rejection of incompatible SDK signatures.
