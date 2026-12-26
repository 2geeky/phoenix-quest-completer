# Use the plugin

`/phoenix` and `/orion` are the same local command in Sunbird. This guide uses `/phoenix`.

## First run

1. Install the component in a [compatible host](BUILDING.md#host-requirements).
2. Open the plugin settings. Review automatic enrollment before starting.
3. Keep automatic reward claims and the achievement fallback off unless you intend to use them.
4. Run `/phoenix preview` to check the panel. This does not start the engine or send quest progress.
5. Run `/phoenix start` when ready. Select **Pause** to reveal **Resume** and **Stop**.

Auto-start and automatic enrollment are off by default. With enrollment on, starting the engine accepts available quests. The plugin uses the host's signed-in account. It has no separate token setting.

## Commands

These are local Sunbird commands. `action` is the first argument. `pause` and `resume` take an optional `quest`, and `badge` takes `games`.

| Command | Effect |
| --- | --- |
| `/phoenix start` | Starts the engine. A later tick scans and processes eligible quests. |
| `/phoenix pause` | Suspends the whole queue and releases local session resources. |
| `/phoenix resume` | Continues a paused queue. |
| `/phoenix stop` | Ends the run immediately and clears the local queue and filters. |
| `/phoenix status` | Groups quests by state. Shows remaining Orbs, pause filters, failure notes and unsupported task keys. |
| `/phoenix preview` | Shows the status panel for 15 seconds. Does not start quest work. |
| `/phoenix badge games:<count>` | Sends game telemetry for that many distinct games, from 1 to 500. See [the badge command](#badge-command). |
| `/phoenix types` | Fetches quests and groups recognized unsupported task keys. Does not enroll quests. |
| `/phoenix debug` | Fetches a read-only summary and a sample configuration shape. |
| `/phoenix pause <quest>` | Adds an exact quest ID or a case-insensitive name fragment to the pause filters. Releases matching lane slots. |
| `/phoenix resume <quest>` | Removes pause filters contained in the supplied text, ignoring case. Use the same filter text used for pause. |

A broad pause filter can match several quests. Pause filters are held in memory. A queue pause keeps the filters. Stop and account changes clear them.

Pause and Stop cannot recall an HTTP request already sent. See [stop and account changes](ARCHITECTURE.md#stop-and-account-changes).

## Badge command

`badge` downloads the public detectable-games catalog, reads the account's
analytics token, and posts forged game events to Discord's `/science` endpoint.
It starts no game session and shows no presence. Each title gets an opening
heartbeat, a launch event and a final heartbeat that reports one hour. One
request carries 50 titles.

Discord's terms forbid this, so the account can be penalized. Discord does not
confirm that an accepted event counts toward a badge.

A run takes only titles with a Windows executable that this account has not
sent before. The plugin saves sent IDs after each accepted batch, so a repeated
command continues with new titles. A rate-limited batch is sent again up to
three times. Any other error ends the run. Stop cannot recall a request already
sent. Stop the quest queue before starting a run.

## Settings

Defaults below come from `Options` in [lib.rs](../plugin/src/lib.rs). Existing installations keep their saved values.

The [stock edition](BUILDING.md#stock-edition) has no Hide Activity, Play Session Tail or Play Sound settings, shows no local game presence and plays no sounds.

| Setting | Storage key | Default | Behavior |
| --- | --- | --- | --- |
| Start on load | `autoStart` | `false` | Starts the engine when the plugin loads. |
| Enroll quests | `autoEnroll` | `false` | Accepts eligible quests during a scan. |
| Orb quests only | `orbQuestsOnly` | `false` | Filters out quests without an Orb reward. |
| Hide Activity | `hideActivity` | `false` | Temporarily hides game activity during desktop play and session tails. |
| Random Delay | `randomDelay` | `15` seconds | Maximum extra delay added to initial parallel starts and enabled session tails. Values are clamped to 0-3600 seconds. |
| Play Session Tail | `playSessionTail` | `2.0` minutes | Keeps local RPC presence after desktop play completes. Duration is 40-100% of the value plus Random Delay. Values are clamped to 0-8 minutes. Zero disables tails. |
| Game Concurrency | `gameConcurrency` | `1.0` | Number of desktop play, activity, and achievement quests that hold lane slots. Clamped to 1-3. |
| Video Concurrency | `videoConcurrency` | `2.0` | Number of video quests that hold lane slots. Clamped to 1-4. |
| Try To Claim Reward | `tryToClaimReward` | `false` | Attempts reward claims after completion. A claim can require a CAPTCHA. |
| Achievement bypass | `achievementBypass` | `false` | Enables the OAuth fallback for activity achievements. It can create an application grant and attempts to remove newly created grants afterward. |
| Verbose Logging | `verbose` | `false` | Adds per-task write diagnostics. |
| Play Sound | `playSound` | `false` | Requests soft sound cues when activities start, complete, or fail, plus the queue-finished cue, from the host. |
| Notify | `notify` | `true` | Shows toasts for completion and successful claims. |

Video Concurrency (1-4) and Game Concurrency (1-3) are sliders. The engine clamps numeric values when it uses them. Higher concurrency does not bypass shared request pacing. Initial parallel starts in each lane are spaced by 45 seconds plus the random delay. Later replacements start when their slot is available.

Hide activity restores the value supplied when the host acquired its first suppression handle. A whole-process crash can prevent restoration. A manual setting change during suppression does not replace that saved value. See [session resources](ARCHITECTURE.md#session-resources).

The achievement fallback uses a separate network path and has narrower cleanup guarantees. Read [achievement authorization](ARCHITECTURE.md#achievement-authorization) before enabling it.

## Status panel

The panel is a floating window. Drag its header to move it, and use the collapse control to shrink it to that header: the state, the number of finished quests out of the total, the failed count, the estimated time left, the Orbs, and a pause icon, or resume and stop icons while paused. Expanded, it shows one row per running quest with the time it has left, the progress bar, and **close** when a run ends. **pause** keeps the queue, the run count and the last progress values. **resume** continues that run. **stop** clears the local queue and closes the panel. It does not undo progress already recorded by Discord. The run count starts at zero on each new run and leaves out quests that were already completed.

The close control (×) hides the panel without stopping the run. `/phoenix status` opens it again. The panel's position and collapsed state are not saved: it opens collapsed each time, at the bottom right of a window about 1430 by 1000 points. A Discord build without floating panels shows a card beside the account controls instead. On that card, **more** and **less** expand and collapse it. See [panel states](PANEL-STATES.md).

The panel only counts failed quests. The reason for each failure shows in an error banner in the bottom right corner, which stays until you close it. The same banner reports a stop caused by an account change or a quest suspension. The **Notify** setting does not turn these banners off.

`/phoenix preview` shows the panel for 15 seconds. When the engine is stopped, **close** dismisses it. The preview does not start the engine.

| On the panel | Meaning |
| --- | --- |
| 0/9 and N failed | Quests done in this run out of the total, and failures. Unsupported tasks stay outside the count and the bar. |
| ~4m | Estimated time left, for one quest row or, in the header and next to the progress bar, for the queue. Unknown estimates stay hidden. |
| 700 🔮 | Remaining base Orbs for active and waiting quests. Discord determines any bonus. |
| 🍿 and 🎮 | Video and game quests. The card beside the account controls also shows used slots and limits. Desktop play, activities and achievements share game slots. |
| 🔒 signups in ~15m | Time until the next enrollment attempt after a rate limit. Enrolled quests can continue. |

The Orb total excludes individually paused, completed, failed, claimed and unsupported quests. It disappears at zero. Pausing the whole queue keeps this total and hides the timers and slot counts.

Use `/phoenix status` for full names grouped by state. Empty sections stay hidden.

A console-only quest can appear in the status list with `Requires PlayStation` or `Requires Xbox` and the original task key. The plugin skips that task. If the same quest also offers a supported desktop task, it can use that task.

A quest row holds at most 40 characters, so the plugin shortens a long name with `...`. Use `/phoenix status` to read the full name.

For example, two videos with two and five minutes left can share the next five minutes. A third three-minute video can use the first free slot after two minutes. The estimate for all three is about five minutes. A concurrent seven-minute game brings the estimate to seven minutes.

Estimates assume one second of credit per second for timed tasks. They update from the last recorded progress. Delayed responses, request pacing, final confirmation and new arrivals can change the result. Use `/phoenix status` for full names, unsupported keys and failure notes. Turn off **Notify** if completion messages cover the panel.

## Troubleshooting

| Symptom | Meaning and next step |
| --- | --- |
| Nothing is queued | Check `/phoenix debug`, enrollment, pause filters, expiry, and the Orb-only setting. Not every quest type is supported. |
| Discord has suspended quests | `/quests/@me` reported an enrollment block or an access suspension. The queue stops and sends no more quest requests until the end time. Without a readable end time, restart Sunbird to check again. |
| New signups blocked | Discord returned a rate limit. The plugin stores a deadline for that account. Already enrolled quests can continue. |
| Local game session unavailable | RPC IPC failed or its identity checks failed. Desktop REST reporting can continue without local presence. |
| Activity could not be hidden | The plugin could not obtain the setting or suppression resource. It leaves local presence off. REST reporting can continue. |
| No channel for a stream key | Activity tasks need a suitable DM or guild voice channel in the account's accessible channel lists. Desktop play does not. |
| No sound | Turn on **Play Sound**. The stock edition has no sounds. Check mute and output settings. Linux requires `aplay`. A successful API call does not prove audible playback. |
| Reward needs a CAPTCHA | Complete the claim through Discord. The plugin does not solve CAPTCHAs. |
| Account changed | The plugin stops and clears its queue. Restart Sunbird before starting again, as the plugin's message instructs. |
| Loop stops after an error | Reload the plugin. Start and Stop do not recreate deferred loops after a trap. |

Before reporting a problem, read [how to report a bug](../CONTRIBUTING.md#report-a-bug). Do not publish raw authentication traffic or account data.
