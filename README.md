# Phoenix Quest Completer

A Rust plugin for [Sunbird](https://github.com/sunbird-tools/sunbird) on Discord desktop. Run quests, follow progress and manage rewards from a floating panel.

[Install](docs/INSTALL.md) · [Commands and settings](docs/USAGE.md) · [Panel controls](docs/PANEL-STATES.md) · [Build from source](docs/BUILDING.md) · [Architecture](docs/ARCHITECTURE.md) · [Changelog](CHANGELOG.md)

> [!WARNING]
> The plugin automates activity on your signed-in Discord account. Game Variety reports synthetic play sessions without launching games. Discord's Inauthentic Engagement policy forbids faked Quest completion. Discord detects it, sends warnings and suspends Quest access. No version of this plugin prevents that, and its limits and pauses do not make it safe. Only install a build you trust.

## Install

[Create a fork](https://github.com/2geeky/phoenix-quest-completer/fork), enable **Actions** and run the **build** workflow. Download `phoenix-quests.wasm` from the finished run. In Sunbird, open **Plugins**, select **+ File** and choose the file. See the [installation guide](docs/INSTALL.md) for updates and troubleshooting.

## First run

1. Leave **View only** on to follow your quests without sending any quest progress. It is on by default.
2. Run `/phoenix preview` to see the panel for 15 seconds without sending quest progress.
3. Run `/phoenix start` to read your quest list. Later launches of Discord read it by themselves and show a toast for new quests. Turn **Notify** off to stop that.

To run quests, turn **View only** off, review enrollment and reward claims in **Settings**, and start again. Automated questing can get your Quest access suspended. View only lowers that risk only while it is on.

| Running | Paused |
| :---: | :---: |
| ![Running quests with progress, time left and a pause button](docs/images/panel-running.png) | ![Paused queue with stop and resume buttons](docs/images/panel-paused.png) |

**Start** opens the panel expanded near the center of a 1430 × 1000 window. The position is fixed and can be off-center at other sizes. Drag the header to move it. Progress updates preserve your position until you close the panel or run **Start** again.

![Collapsed header with quest count, time left and Orbs](docs/images/panel-collapsed.png)

Closing the panel stops the run. To keep it running, collapse the panel instead. In view only, closing only hides it, and `/phoenix status` opens it again. If the host lacks floating panels, look beside the account controls.

## Commands at a glance

`/orion` accepts the same actions as `/phoenix`. Choose an action first. For **start**, leave all three optional fields empty.

| Goal | Command | Fields |
| --- | --- | --- |
| Check progress, failures and your Orb balance | `/phoenix status` | None |
| Pause or resume the queue | `/phoenix pause` or `/phoenix resume` | Use `quest` to target an ID or part of a name. |
| Clear the queue and pause filters | `/phoenix stop` | None |
| Report Game Variety sessions | `/phoenix badge games:10` | `games` is required for this action. `hours` defaults to 1 per game. |

Stop the quest queue before using [Game Variety](docs/USAGE.md#game-variety). A completed report means Discord acknowledged the batches. It does not confirm a badge award.

Game Variety is not a quest command. It reads your account's analytics token from Discord, downloads Discord's public game catalog, and posts synthetic game launch and play events to Discord's `/science` analytics endpoint.

## Quest support

| Task | Behavior |
| --- | --- |
| Video | Reports watched time. Up to four video quests can run at once. |
| Desktop play | Sends play heartbeats without launching the game. |
| Activity | Sends heartbeats using a stream key from one of your channels. |
| Activity achievement | Tries heartbeats first. An [optional bypass](docs/USAGE.md#achievement-bypass), off by default, authorizes the quest's app on your account. It can get your Quest access suspended. |
| Streaming, console and in-game achievements | Skips the task and lists the reason in `/phoenix status`. |

A sent heartbeat does not guarantee a finished quest or a reward.

Desktop play, activities and activity achievements share up to three slots. Desktop play quests of the same game share one. A quest with several alternatives can finish through one supported task. See the [support table](docs/ARCHITECTURE.md#task-selection) for details.

## Before you switch accounts

Stop the run first. Neither **Pause** nor **Stop** can recall a request that Discord has already received. Read about [account changes](docs/ARCHITECTURE.md#stop-and-account-changes) and [achievement authorization](docs/ARCHITECTURE.md#achievement-authorization).

## Development

[Build and test locally](docs/BUILDING.md) · [Contribute](CONTRIBUTING.md)

Tests use a fake host. CI builds the component on Linux and macOS and checks that it links against the pinned Sunbird revision. These checks do not verify live Discord behavior.

On macOS, one video quest completed and one desktop play quest advanced in an earlier live check. The current panel layout and Game Variety flow still need live verification.

## Credits and license

[EUPL-1.2](LICENSE), Copyright (c) 2026 2geeky. Code inherited from upstream and releases up to this change stay available under the [MIT license](LICENSE-MIT). Phoenix Quests builds on [nyxxbit's OrionQuests](https://github.com/nyxxbit/discord-quest-completer) and [alunit3's Sunbird Rust port](https://github.com/sunbird-tools/sunbird/pull/604). 2geeky maintains it. See the [credits](docs/CREDITS.md).
