# Phoenix Quest Completer

A Discord quest plugin for [Sunbird Desktop](https://github.com/sunbird-tools/sunbird), written in Rust and built as a WebAssembly component. It works through the quests on the account you are signed in to and shows its progress in a floating panel that you can drag.

> [!WARNING]
> Automating quests breaks Discord's terms and can get your account restricted. The same applies to the `badge` command, which sends forged telemetry.

```text
+-----------------------------------------------------------------+
| running  · 0/9 · ~7m · 700 🔮  ‖                        –  × |
| 🎮 18% · werewolf · ~4m                                         |
| 🍿 62% · trailer · <1m                                          |
| [ 0/9 · ~7m ]                                                   |
+-----------------------------------------------------------------+
```

## What it does

| Task | How the plugin handles it |
| --- | --- |
| Video | Reports watched time to Discord. |
| Desktop game | Sends play heartbeats. No game runs. The fork edition can also show a local game presence. |
| Activity | Sends heartbeats with a stream key taken from one of your channels. |
| Activity achievement | Tries heartbeats. An OAuth fallback exists and is off by default. |
| Streaming, console, in-game achievement | Skips the task. `/phoenix status` lists it with the reason. |

- **Parallel slots.** Up to 4 video quests and 3 game quests run at the same time.
- **Quest panel.** See what runs, the time left and the Orbs still to earn. Drag the panel, collapse it, and pause or resume from its header.
- **Rate limit handling.** When Discord refuses new signups, the panel counts down and accepted quests keep running.
- **Opt-in actions.** Automatic enrollment, auto-start, reward claims and the achievement fallback are all off until you turn them on.
- **Badge run.** `/phoenix badge games:<1-500>` sends play telemetry for titles this account has not sent before. No game starts. Discord does not confirm that these events count toward a badge. [Details](docs/USAGE.md#badge-command).

A sent heartbeat does not guarantee a finished quest or a reward.

## Editions

| | Fork edition | Stock edition |
| --- | --- | --- |
| Host | [2geeky/sunbird](https://github.com/2geeky/sunbird) | [sunbird-tools/sunbird](https://github.com/sunbird-tools/sunbird) |
| File | `dist/phoenix-quests.wasm` | `dist/stock/phoenix-quests.wasm` |
| Quest progress and badge run | Yes | Yes |
| Local game presence, **Hide Activity**, session tail | Yes | No |
| Sound cues | Yes | No |
| Source link on the plugin page | Yes | No |

Use the stock edition if you run unmodified Sunbird. Use the fork edition if you want presence or sounds. Both send the same quest progress requests.

The fork edition does not load on the stock host, because the stock host lacks the session and sound APIs. The stock edition is temporary. It can go when [sunbird-tools/sunbird#787](https://github.com/sunbird-tools/sunbird/pull/787) merges.

CI checks that the stock edition links against the pinned stock revision.

## Install

This project has no releases. You get the plugin in one of two ways:

- **Build it.** Follow the [build guide](docs/BUILDING.md). The fork edition needs the pinned host checkout, and the stock edition needs the pinned stock checkout.
- **Download a CI build.** Open a successful run of the [check workflow](https://github.com/2geeky/phoenix-quest-completer/actions/workflows/check.yml) and download the artifact for your edition. GitHub requires a login and deletes artifacts after a while.

You also need a matching Sunbird. The 2geeky fork publishes no builds, so build it from source.

Then:

1. In Sunbird, open Plugins, select **+ File** and choose the `.wasm` file.
2. Review the requested grants and the [settings](docs/USAGE.md#settings).
3. Run `/phoenix preview` to check that the panel appears.
4. Run `/phoenix start`.

Automatic enrollment is off, so a first run works only on quests you already accepted.

## Commands

`/phoenix` and `/orion` are the same command.

| Command | What it does |
| --- | --- |
| `/phoenix start` | Starts working through quests. |
| `/phoenix pause` | Holds the queue. Add a quest name to pause only that quest. |
| `/phoenix resume` | Continues the queue. Add a quest name to resume only that quest. |
| `/phoenix stop` | Ends the run and clears the queue. |
| `/phoenix status` | Lists quests by state, with failure reasons. |
| `/phoenix preview` | Shows the panel for 15 seconds without doing any work. |
| `/phoenix badge games:<1-500>` | Starts a badge run. Stop the quest queue first. |
| `/phoenix types` | Lists unsupported task types. |
| `/phoenix debug` | Shows a read-only summary. |

The [usage guide](docs/USAGE.md#commands) has the exact arguments.

## Quest panel

The panel is a floating window. It opens collapsed to its header at the bottom right. The header shows the state, the finished count out of the total, the failed count, the time left, the Orbs and a **pause** icon. While paused it shows **resume** and **stop** icons. Expand it to see one row per running quest and the progress bar, as in the mockup at the top. **close** appears when a run ends.

The close control (×) hides the panel and leaves the run alone. `/phoenix status` opens it again. A Discord build without floating panels shows a card next to your account controls instead. Failure reasons appear in error banners. See [every panel state](docs/PANEL-STATES.md).

## Known limitations

- Streaming, console and in-game achievement tasks are skipped.
- Activity tasks need a DM or a guild voice channel that the account can see.
- The plugin does not solve CAPTCHAs. A claim that asks for one is yours to finish.
- **Hide Activity** works only on the arm64 desktop layouts that the host recognizes. On other layouts, the plugin leaves presence off.
- **Stop** and **pause** cannot recall a request that was already sent. Read [stop and account changes](docs/ARCHITECTURE.md#stop-and-account-changes) before you switch accounts during a run.
- The panel does not save its position or collapsed state. A new panel opens collapsed at the bottom right of a window about 1430 by 1000 points.

## What was verified

Tests run the plugin code against a fake host and never contact Discord. CI builds both editions on Linux and macOS.

Live checks are limited. On 2026-12-26 the stock edition ran on unmodified Sunbird on macOS: one video quest completed and one desktop play quest advanced, but its completion was not observed. The [recorded client run](docs/BUILDING.md#recorded-verification-2026-12-18) covers an older plugin version on macOS arm64. Later panel layout changes, Windows, Linux and audible sound have not been verified live.

## Documentation

- [Usage](docs/USAGE.md): commands, settings, the panel and troubleshooting
- [Building](docs/BUILDING.md): toolchain, host requirements and tests
- [Panel states](docs/PANEL-STATES.md): the panel in each state
- [Architecture](docs/ARCHITECTURE.md): modules, scheduling, requests and limits
- [Glossary](GLOSSARY.md)
- [Contributing](CONTRIBUTING.md)

## Credits and license

[MIT](LICENSE). Phoenix Quests builds on [nyxxbit's OrionQuests](https://github.com/nyxxbit/discord-quest-completer) and [alunit3's Sunbird Rust port](https://github.com/sunbird-tools/sunbird/pull/604). 2geeky maintains it. See the [credits](docs/CREDITS.md).
