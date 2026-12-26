# Phoenix Quest Completer

A quest plugin for Sunbird Desktop and Discord Phoenix, written in Rust and built as a WebAssembly component. It works through the quests on the account you are signed in to and shows its progress on a small card next to your account controls.

The repository holds source code only. There are no prebuilt downloads and no Discord client.

## What it does

| Task | How the plugin handles it |
| --- | --- |
| Video | Reports watched time to Discord. |
| Desktop game | Sends play heartbeats, with an optional local game presence. |
| Activity | Sends heartbeats with a stream key taken from one of your channels. |
| Activity achievement | Tries heartbeats. An OAuth fallback exists and is off by default. |
| Streaming, console, in-game achievement | Skipped. The status list shows them separately. |

It also has:

- **Parallel slots.** Up to 4 videos and 3 games run at the same time.
- **A live card.** Running quests, time left, Orbs still to earn, and pause, resume and stop.
- **Rate limit handling.** When Discord refuses new signups, the card counts down and accepted quests keep running.
- **Badge run.** `/phoenix badge games:<1-500>` sends play telemetry for titles this account has not sent before. No game starts. The events are forged, Discord's terms forbid this, and Discord does not confirm that they count toward a badge. [Details](docs/USAGE.md#badge-command).

A sent heartbeat does not guarantee a finished quest or a reward.

## Editions

| Edition | Host | Output | Difference |
| --- | --- | --- | --- |
| Fork | [the compatible Sunbird fork](https://github.com/2geeky/sunbird) | `dist/phoenix-quests.wasm` | All features. |
| Stock | [sunbird-tools/sunbird](https://github.com/sunbird-tools/sunbird) | `dist/stock/phoenix-quests.wasm` | No local game presence, Hide Activity, session tail or sound cues, and no settings for them. The plugin page shows no source link. |

The stock host has no session or sound APIs, so a fork edition does not load on it. Quest progress uses the same requests in both editions. The stock edition is temporary: it can go when [sunbird-tools/sunbird PR 787](https://github.com/sunbird-tools/sunbird/pull/787) merges.

## Get started

1. Pick an [edition](#editions) and install the matching Sunbird.
2. [Build the plugin](docs/BUILDING.md).
3. In Sunbird, open Plugins, select **+ File** and choose that file.
4. Check the [settings](docs/USAGE.md#settings). Automatic enrollment, auto-start and reward claims are off by default.
5. Run `/phoenix start`.

## Commands

`/phoenix` and `/orion` are the same command.

| Command | What it does |
| --- | --- |
| `/phoenix start` | Starts working through quests. |
| `/phoenix pause` / `resume` | Holds the queue, then continues it. Add a quest name to pause only that quest. |
| `/phoenix stop` | Ends the run and clears the queue. |
| `/phoenix status` | Lists quests by state, with failure reasons. |
| `/phoenix preview` | Shows the card for 15 seconds without doing any work. |
| `/phoenix badge games:<1-500>` | Starts a badge run. Stop the quest queue first. |

The [usage guide](docs/USAGE.md) covers the other commands.

## Documentation

- [Usage](docs/USAGE.md): commands, settings, the card and troubleshooting.
- [Building](docs/BUILDING.md): toolchain, host requirements and tests.
- [Panel states](docs/PANEL-STATES.md): what the card shows in each state.
- [Architecture](docs/ARCHITECTURE.md): modules, scheduling, requests and limits.
- [Glossary](GLOSSARY.md)
- [Contributing](CONTRIBUTING.md)

## Limits and risk

Automating quests can get a Discord account restricted, and so can the badge run.

The tests compile parts of the plugin against stubs and never contact Discord. Behavior on Windows and Linux has not been verified live. Before you switch accounts during a run, read [what Stop cannot undo](docs/ARCHITECTURE.md#stop-and-account-changes).

## License and credits

[MIT](LICENSE). Phoenix Quests builds on nyxxbit's OrionQuests and alunit3's Sunbird Rust port, and is maintained by 2geeky. See [credits](docs/CREDITS.md).
