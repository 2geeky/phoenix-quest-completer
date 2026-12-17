# Phoenix Quest Completer

A Rust and WebAssembly port of OrionQuests for Sunbird Desktop and Discord Phoenix. The plugin reports supported quest progress and provides a status panel and slash commands.

## Host requirements

The plugin requires Sunbird with the desktop session extensions from [the companion host changes](https://github.com/2geeky/sunbird/pull/1). Stock Sunbird does not provide all required APIs. The compatible host replacement is pending review. Use a host that includes those changes.

Desktop play progress uses REST quest heartbeats. Local Discord RPC presence is separate and optional. The plugin does not inject native game-detection records. Video and activity tasks are also supported. Stream and console tasks are skipped. The achievement flow requires an opt-in setting.

The host grants cover Discord writes, HTTP, and gateway stores. Hide Activity uses the cached setting to restore the previous value when its resources are released. A process crash can prevent restoration. The host checks account identity for local sessions. If IPC is unavailable, REST reporting continues without local presence.

## Build and install

Use Python 3, Rust `nightly-2026-11-20`, `rust-src`, and the `wasm32-unknown-unknown` target. Use a separate compatible host checkout with its locked dependencies available. The build script temporarily changes its plugin packager and restores it afterwards. Do not use a checkout with unrelated edits to that file.

```sh
python3 build.py /path/to/compatible-sunbird
```

The component is written to `dist/phoenix-quest-completer.wasm`. In Sunbird, open Plugins and select + File to install it. Auto-start is off by default. The `/orion` command supports `start`, `stop`, `status`, `preview`, `types`, `debug`, `pause`, and `resume`.

## Tests

```sh
rustup run nightly-2026-11-20 python3 tests/panel_regression.py
rustup run nightly-2026-11-20 python3 tests/play_regression.py
rustup run nightly-2026-11-20 python3 tests/session_regression.py
```

These regression tests use host stubs. They do not exercise the full host runtime or send Discord requests. Full quest completion and live Windows and Linux behavior remain unverified. Automation can lead to Discord account restrictions.

## Credits and license

The port builds on [OrionQuests](https://github.com/nyxxbit/discord-quest-completer) by nyxxbit and [the Sunbird Rust port](https://github.com/sunbird-tools/sunbird/pull/604) by alunit3. The Rust fork is maintained by 2geeky. The code is available under the [MIT license](LICENSE).

See [architecture](docs/ARCHITECTURE.md) for the module and host boundaries.
