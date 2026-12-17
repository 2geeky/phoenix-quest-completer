# Use the plugin

Phoenix Quests exposes a local `/orion` command, a status panel, and settings in Sunbird. Both `/orion` and `/phoenix` commands are available and run the same actions. Keep using `/orion` in existing shortcuts and instructions.

## First run

1. Install the component in a [compatible host](BUILDING.md#host-requirements).
2. Open the plugin settings. Review automatic enrollment before starting.
3. Keep automatic reward claims and the achievement fallback off unless you intend to use them.
4. Run `/orion preview` to check the panel. This does not start the engine or send quest progress.
5. Run `/orion start` when ready. Stop with `/orion stop` or the panel's Stop button.

Auto-start is disabled. Starting the engine can enroll available quests with the default settings. The plugin uses the host's signed-in account. It has no separate token setting.

## Commands

These are local Sunbird commands. The examples below show the command and its text arguments.

| Command | Effect |
| --- | --- |
| `/orion start` | Starts the engine. A later tick scans and processes eligible quests. |
| `/orion stop` | Stops scheduling and releases local presence and activity-suppression resources. |
| `/orion status` | Shows the last scan counts, queue entries, failure notes, and pause filters. |
| `/orion preview` | Shows the status panel for 15 seconds while stopped. Does not start quest work. |
| `/orion types` | Fetches quests and groups recognized unsupported task keys. Does not enroll quests. |
| `/orion debug` | Fetches a read-only summary and a sample configuration shape. |
| `/orion pause <quest>` | Adds an exact quest ID or a case-insensitive name fragment to the pause filters. Releases matching lane slots. |
| `/orion resume <quest>` | Removes pause filters contained in the supplied text, ignoring case. Use the same filter text used for pause. |

A broad pause filter can match several quests. Pause filters are held in memory. An account switch clears them. Stop retains the queue and pause filters.

Stop cannot recall an HTTP request already sent. Some request paths also lack the desktop-play cancellation checks. See [stop and account changes](ARCHITECTURE.md#stop-and-account-changes).

## Settings

Defaults below come from `Options` in [lib.rs](../plugin/src/lib.rs). Existing installations can retain saved values.

| Setting | Storage key | Default | Behavior |
| --- | --- | --- | --- |
| Start on load | `autoStart` | `false` | Starts the engine when the plugin loads. |
| Enroll quests | `autoEnroll` | `true` | Accepts eligible quests during a scan. |
| Orb quests only | `orbQuestsOnly` | `false` | Filters out quests without an Orb reward. |
| Hide Activity | `hideActivity` | `false` | Temporarily hides game activity during desktop play and session tails. |
| Play Session Tail | `playSessionTail` | `2.0` minutes | Keeps local RPC presence after desktop play completes. Duration is 40-100% of the value. Values are clamped to 0-8 minutes. Zero disables tails. |
| Game Concurrency | `gameConcurrency` | `1.0` | Number of desktop play, activity, and achievement quests that hold lane slots. Clamped to 1-3. |
| Video Concurrency | `videoConcurrency` | `2.0` | Number of video quests that hold lane slots. Clamped to 1-4. |
| Try To Claim Reward | `tryToClaimReward` | `false` | Attempts reward claims after completion. A claim can require a CAPTCHA. |
| Achievement bypass | `achievementBypass` | `false` | Enables the OAuth fallback for activity achievements. It can create an application grant and attempts to remove newly created grants afterward. |
| Verbose Logging | `verbose` | `false` | Adds per-task write diagnostics. |
| Play Sound | `playSound` | `false` | Requests completion and queue sound cues from the host. |
| Notify | `notify` | `true` | Shows toasts for completion and successful claims. |

The settings UI does not define numeric slider bounds in this plugin. The engine clamps numeric values when it uses them. Higher concurrency does not bypass shared request pacing.

Hide Activity restores the value supplied when the host acquired its first suppression handle. A whole-process crash can prevent restoration. A manual setting change during suppression does not replace that saved value. See [session resources](ARCHITECTURE.md#session-resources).

The achievement fallback uses a separate network path and has narrower cleanup guarantees. Read [achievement authorization](ARCHITECTURE.md#achievement-authorization) before enabling it.

## Status panel

The panel appears above the account row while the engine runs. It shows supported quests remaining, completed quests, failed quests, and a leading quest's percentage. The progress bar counts completed supported quests. Failed and unsupported quests do not count as completed.

Recognized unsupported tasks appear as a separate summary by task key. An enrollment cooldown appears even when the queue is empty. Use `/orion status` for failure details.

The engine can keep scanning after the current queue ends. Stop it explicitly when finished.

## Troubleshooting

| Symptom | Meaning and next step |
| --- | --- |
| Nothing is queued | Check `/orion debug`, enrollment, pause filters, expiry, and the Orb-only setting. Not every quest type is supported. |
| Enrollment cooldown | Discord returned a rate limit. The plugin stores a deadline for that account. Already enrolled quests can continue. |
| Local game session unavailable | RPC IPC failed or its identity checks failed. Desktop REST reporting can continue without local presence. |
| Activity could not be hidden | The plugin could not obtain the setting or suppression resource. It leaves local presence off. REST reporting can continue. |
| No channel for a stream key | Activity tasks need a suitable DM or guild voice channel in the account's accessible channel lists. Desktop play does not. |
| No sound | Enable Play Sound. Check mute and output settings. Linux requires `aplay`. A successful API call does not prove audible playback. |
| Reward needs a CAPTCHA | Complete the claim through Discord. The plugin does not solve CAPTCHAs. |
| Account changed | The plugin stops and clears its queue. Restart Sunbird before starting again, as the plugin's message instructs. |
| Loop stops after an error | Reload the plugin. Start and Stop do not recreate deferred loops after a trap. |

Before reporting a problem, read [how to report a bug](../CONTRIBUTING.md#report-a-bug). Do not publish raw authentication traffic or account data.
