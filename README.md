# Phoenix Quest Completer

A Rust/WebAssembly quest plugin for Sunbird Desktop and Discord Phoenix. It reads the signed-in account's quests, reports progress for supported tasks, and shows a status panel with local controls.

This repository contains source code and build instructions. It does not publish prebuilt plugins or include a Discord client.

## Compatibility

Use [the compatible Sunbird fork](https://github.com/2geeky/sunbird). The plugin imports desktop session and sound APIs that stock Sunbird does not yet provide. A matching version number alone does not establish compatibility. See [host requirements](docs/BUILDING.md#host-requirements).

| Task | Current behavior |
| --- | --- |
| Desktop play | Reports progress through Discord REST heartbeats. Attempts a separate local RPC presence session. |
| Video | Reports video timestamps through Discord REST. |
| Activity | Sends activity heartbeats using a channel-derived stream key. |
| Activity achievement | Tries heartbeats first. An optional OAuth fallback is off by default. |
| Streaming, console play, in-game achievement | Does not run these tasks. The panel lists recognized unsupported tasks separately. |

Task selection follows the server's task keys. Generic video and activity keys can also match. See [task selection](docs/ARCHITECTURE.md#task-selection) for the exact order.

Local RPC presence and quest progress are separate. The plugin does not inject native game-detection records. A successful heartbeat or RPC connection does not guarantee quest completion or a reward.

## Get started

1. [Build the plugin](docs/BUILDING.md) with a compatible Sunbird source checkout.
2. In Sunbird, open Plugins and select **+ File**. Choose the generated `phoenix-quests.wasm` component.
3. Review the [settings and their defaults](docs/USAGE.md#settings) before starting. Automatic enrollment is enabled by default.
4. Use `/phoenix preview` to view the panel without starting the engine.
5. Use `/orion start` to start. Select **Pause** on the panel, then **Resume** to continue or **Stop** to clear the queue.
6. Use `/orion variety` to start a fresh `0/101` Variety run. Set the `quest` option to `resume` to continue saved account progress.

Both `/orion` and `/phoenix` run the same commands. `/orion` remains available for compatibility. Auto-start and automatic reward claims are off by default.

## Documentation

- [Build and test](docs/BUILDING.md): toolchain, host checkout, build output, and regression suites.
- [Use the plugin](docs/USAGE.md): commands, settings, panel behavior, and troubleshooting.
- [Glossary](GLOSSARY.md): terms used by Phoenix Quests.
- [Panel states](docs/PANEL-STATES.md): ASCII layouts for queue and variety states.
- [Architecture](docs/ARCHITECTURE.md): modules, scheduler, REST traffic, host resources, and failure limits.
- [Contribute](CONTRIBUTING.md): change scope, validation, and bug reports.
- [Credits](docs/CREDITS.md): source lineage and the scope of each contribution.

## Status and limits

The three regression suites compile selected production Rust functions with host stubs. They do not send Discord requests. They cover panel accounting, desktop play, account changes, and session cleanup. They do not cover every task type or establish live compatibility.

Full quest completion and live behavior on Windows and Linux remain unverified. Read the [cancellation limits](docs/ARCHITECTURE.md#stop-and-account-changes) before changing accounts during a run. Automation can lead to Discord account restrictions.

## License

[MIT](LICENSE). Original copyright notices remain in place. Phoenix Quests builds on nyxxbit's OrionQuests and alunit3's Sunbird Rust port. 2geeky maintains this fork and its extensions. See [credits and attribution](docs/CREDITS.md).
