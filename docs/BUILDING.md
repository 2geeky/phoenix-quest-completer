# Build and test

Build a Wasm component from this repository and a separate Sunbird checkout. The result is `dist/phoenix-quests.wasm`.

## Host requirements

Use [2geeky/sunbird](https://github.com/2geeky/sunbird). The previous baseline `1016652` cannot load this version. Use the account-bound API from [Sunbird fork PR #7](https://github.com/2geeky/sunbird/pull/7). The verified immutable build revision is recorded in the repair evidence. It includes these extensions:

| Interface | Required addition |
| --- | --- |
| `sunbird:plugin/discord-write` | `start-game-session`, `start-game-session-protected`, `game-session`, `suppress-game-activity-for`, and `activity-suppression` |
| `sunbird:plugin/ui` | `play-sound` and the `sound` enum |
| Plugin metadata | Optional `source` URL support for the plugin page |

The plugin manifest sets `min_sunbird` to `2026.12.17.1900`. This is a version gate. It does not test whether a host contains the extensions. Install a host built from compatible source as well as building against its SDK.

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
rustup run nightly-2026-11-20 python3 tests/play_regression.py
rustup run nightly-2026-11-20 python3 tests/session_regression.py
```

| Suite | Coverage |
| --- | --- |
| Panel, 23 tests | Base Orb totals, pause and resume, late responses, slot occupancy, queue estimates, long names, preview controls, scans, completion and failure counts, unsupported keys, account cooldowns, account switches and UTC expiry. |
| Desktop play, 8 tests | Request shape, task application selection, queued-request cancellation, stale-account responses, server-confirmed completion, and failure handling. |
| Sessions, 29 tests | Presence lifetime, session tails, activity restoration, account checks, IPC failure, and sound opt-out. |

The Python runners extract production functions into small native Rust test programs. They replace host services with fixtures. The tests do not load the complete Wasm plugin. They do not cover the full JSON parser, video and activity flows, OAuth fallback, or reward claims.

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

Offline native tests cover delayed acquisition, concurrent starts, both completion orders, cancellation, stale failures, missing identity, account switching, same-account restart, option changes, tails and audio errors. Native fixtures are separate from Wasm and real-client checks. Live native settings, real RPC, full quest completion and platform audio remain unverified by this repair.

Verified build SDK: [1075d629](https://github.com/2geeky/sunbird/commit/1075d629e7407683896007310f3c3ac5d99f04fd). The timestamp minimum remains `2026.12.17.1900`; the new imports provide the actual capability gate. Run `python3 tests/build_regression.py` to check rejection of incompatible SDK signatures.
