# Use the plugin

Use `/phoenix` or `/orion` for the same local commands in Sunbird. Existing `/orion` shortcuts still work.

## First run

1. Install the component in a [compatible host](BUILDING.md#host-requirements).
2. Open the plugin settings. Review automatic enrollment before starting.
3. Keep automatic reward claims and the achievement fallback off unless you intend to use them.
4. Run `/orion preview` to check the panel. This does not start the engine or send quest progress.
5. Run `/orion start` when ready. Select **Pause** to reveal **Resume** and **Stop**.

Auto-start is disabled. Starting the engine can enroll available quests with the default settings. The plugin uses the host's signed-in account. It has no separate token setting.

## Commands

These are local Sunbird commands. The examples below show the command and its text arguments.

| Command | Effect |
| --- | --- |
| `/orion start` | Starts the engine. A later tick scans and processes eligible quests. |
| `/orion pause` | Suspends the whole queue and releases local session resources. |
| `/orion resume` | Continues a paused queue. |
| `/orion stop` | Ends the run immediately and clears the local queue and filters. |
| `/orion status` | Groups quests by state. Shows remaining Orbs, pause filters, failure notes and unsupported task keys. |
| `/orion preview` | Shows the status panel for 15 seconds while stopped. Does not start quest work. |
| `/orion variety` | Starts a fresh `0/101` run with distinct games selected from Discord's detectable-games catalog. |
| `/orion variety` with `quest: resume` | Resumes the saved account progress and runs the remaining distinct games. |
| `/orion types` | Fetches quests and groups recognized unsupported task keys. Does not enroll quests. |
| `/orion debug` | Fetches a read-only summary and a sample configuration shape. |
| `/orion pause <quest>` | Adds an exact quest ID or a case-insensitive name fragment to the pause filters. Releases matching lane slots. |
| `/orion resume <quest>` | Removes pause filters contained in the supplied text, ignoring case. Use the same filter text used for pause. |

A broad pause filter can match several quests. Pause filters are held in memory. A queue pause keeps the filters. Stop and account changes clear them.

Pause and Stop cannot recall an HTTP request already sent. See [stop and account changes](ARCHITECTURE.md#stop-and-account-changes).

`/orion variety` requires a confirmed account and a catalog with enough usable titles to reach 101 games. It clears saved game IDs and starts from the `varietyKnownGames` credited count, which is `0/101` by default. Set the `quest` option to `resume` to keep the saved completed IDs and count, skip those games, and use `varietyKnownGames` when Discord's badge count has not refreshed yet. Set that value to 15 to run the remaining 86 titles. Each title runs for the configured time. Each slot waits between titles. The panel shows one active title and the count. It stays on `Completed` with `Close` after the run. Stop or an account change ends the run.

After a terminal Variety run, `/orion start` also starts a fresh `0/101` Variety run. Active and paused Variety runs keep their existing Resume behavior.

## Settings

Defaults below come from `Options` in [lib.rs](../plugin/src/lib.rs). Existing installations can retain saved values.

| Setting | Storage key | Default | Behavior |
| --- | --- | --- | --- |
| Start on load | `autoStart` | `false` | Starts the engine when the plugin loads. |
| Enroll quests | `autoEnroll` | `true` | Accepts eligible quests during a scan. |
| Orb quests only | `orbQuestsOnly` | `false` | Filters out quests without an Orb reward. |
| Hide Activity | `hideActivity` | `false` | Temporarily hides game activity during desktop play and session tails. |
| Random Delay | `randomDelay` | `15` seconds | Maximum extra delay added to initial parallel starts and enabled session tails. Values are clamped to 0-3600 seconds. |
| Variety Wait Between Games | `varietyGapSeconds` | `20` seconds | Wait in each slot after a Variety game ends. Values are clamped to 0-3600. |
| Variety Seconds per Game | `varietySecondsPerGame` | `60` seconds | Active seconds for each title in `/orion variety`. Values are clamped to 1-3600. The next run reads the setting. |
| Variety Games Already Credited | `varietyKnownGames` | `0` games | Account progress to use while Discord's badge count is delayed. Values are clamped to 0-101. Completed game IDs are stored per account. |
| Variety Game Concurrency | `varietyGameConcurrency` | `2` | Maximum concurrent Variety games, clamped to 1-3. The next run reads the setting. |
| Play Session Tail | `playSessionTail` | `2.0` minutes | Keeps local RPC presence after desktop play completes. Duration is 40-100% of the value plus Random Delay. Values are clamped to 0-8 minutes. Zero disables tails. |
| Game Concurrency | `gameConcurrency` | `1.0` | Number of desktop play, activity, and achievement quests that hold lane slots. Clamped to 1-3. |
| Video Concurrency | `videoConcurrency` | `2.0` | Number of video quests that hold lane slots. Clamped to 1-4. |
| Try To Claim Reward | `tryToClaimReward` | `false` | Attempts reward claims after completion. A claim can require a CAPTCHA. |
| Achievement bypass | `achievementBypass` | `false` | Enables the OAuth fallback for activity achievements. It can create an application grant and attempts to remove newly created grants afterward. |
| Verbose Logging | `verbose` | `false` | Adds per-task write diagnostics. |
| Play Sound | `playSound` | `false` | Requests soft sound cues when activities start, complete, or fail, plus the queue-finished cue, from the host. |
| Notify | `notify` | `true` | Shows toasts for completion and successful claims. |

The settings UI does not define numeric slider bounds in this plugin. The engine clamps numeric values when it uses them. Higher concurrency does not bypass shared request pacing. Initial parallel starts in each lane are spaced by 45 seconds plus Random Delay. Later replacements start when their slot is available. Variety ETA is an estimate and excludes random delays that have not yet been drawn.

Hide Activity restores the value supplied when the host acquired its first suppression handle. A whole-process crash can prevent restoration. A manual setting change during suppression does not replace that saved value. See [session resources](ARCHITECTURE.md#session-resources).

The achievement fallback uses a separate network path and has narrower cleanup guarantees. Read [achievement authorization](ARCHITECTURE.md#achievement-authorization) before enabling it.

## Status panel

Select **Details** for one row per occupied slot. Select **Less** to collapse the quest card. **Pause** keeps the queue and the last progress values. **Resume** continues that run. **Stop** clears the local queue and hides the card. It does not undo progress already recorded by Discord. Variety shows the current title and its remaining active seconds. **Settings** shows where to open the plugin settings without launching another Desktop client.

While stopped, `/phoenix preview` shows the card for 15 seconds. **Close** dismisses it. The preview does not start the engine.

| Label | Meaning |
| --- | --- |
| Left | Unfinished supported quests, including paused ones. |
| ~5m | Estimated time for the queue. Video time counts toward the total. Active timed rows show an hourglass countdown. Unknown estimates stay hidden. |
| Scan in | Time until the next scan is due. A busy engine can start it later. |
| 🍿 and 🎮 | Used slots and limits for videos and games. Desktop play, activities and achievements share game slots. |
| 🔮 | Remaining base Orbs for active and waiting quests. Discord determines any bonus. |
| 🔒 Signups in | Time until the next enrollment attempt after a rate limit. Enrolled quests can continue. |
| Done and failed | Completed quests appear on the left. Failures appear on the right and count toward the total. Unsupported tasks stay outside the bar. |

The Orb total excludes individually paused, completed, failed, claimed and unsupported quests. It disappears at zero. Pausing the whole queue keeps this total and hides the timers and slot counts.

Use `/phoenix status` for full names grouped by state. Empty sections stay hidden.

A console-only quest can appear in the status list with `Requires PlayStation` or `Requires Xbox` and the original task key. The plugin skips that task. If the same quest also offers a supported desktop task, it can use that task.

Slot rows send up to 256 characters of each quest name to Sunbird. The host controls how much fits in the sidebar. Some hosts clip long names without an ellipsis. Use `/phoenix status` to read the full name.

For example, two videos with two and five minutes left can share the next five minutes. A third three-minute video can use the first free slot after two minutes. The estimate for all three is about five minutes. A concurrent seven-minute game brings the estimate to seven minutes.

Estimates assume one second of credit per second for timed tasks. They update from the last recorded progress. Delayed responses, request pacing, final confirmation and new arrivals can change the result. Use `/phoenix status` for full names, unsupported keys and failure notes. Turn off **Notify** if completion messages cover the panel.

## Troubleshooting

| Symptom | Meaning and next step |
| --- | --- |
| Nothing is queued | Check `/orion debug`, enrollment, pause filters, expiry, and the Orb-only setting. Not every quest type is supported. |
| New signups blocked | Discord returned a rate limit. The plugin stores a deadline for that account. Already enrolled quests can continue. |
| Local game session unavailable | RPC IPC failed or its identity checks failed. Desktop REST reporting can continue without local presence. |
| Activity could not be hidden | The plugin could not obtain the setting or suppression resource. It leaves local presence off. REST reporting can continue. |
| No channel for a stream key | Activity tasks need a suitable DM or guild voice channel in the account's accessible channel lists. Desktop play does not. |
| No sound | Enable Play Sound. Check mute and output settings. Linux requires `aplay`. A successful API call does not prove audible playback. |
| Reward needs a CAPTCHA | Complete the claim through Discord. The plugin does not solve CAPTCHAs. |
| Account changed | The plugin stops and clears its queue. Restart Sunbird before starting again, as the plugin's message instructs. |
| Loop stops after an error | Reload the plugin. Start and Stop do not recreate deferred loops after a trap. |

Before reporting a problem, read [how to report a bug](../CONTRIBUTING.md#report-a-bug). Do not publish raw authentication traffic or account data.
