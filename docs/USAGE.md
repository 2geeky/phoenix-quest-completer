# Use the plugin

`/phoenix` and `/orion` are the same local command in Sunbird. This guide uses `/phoenix`.

## First run

1. Install the component in a [compatible host](BUILDING.md#host-requirements).
2. Run `/phoenix preview` to check the panel. This does not start the engine or send quest progress.
3. Run `/phoenix start`. [View only](#view-only) is on by default, so this reads your quest list and sends no quest progress. Select **Pause** to reveal **Resume** and **Stop**.
4. To run quests, open the plugin settings and turn **View only** off. Review automatic enrollment and keep automatic reward claims off unless you intend to use them. Then run `/phoenix start` again.

> [!WARNING]
> Automated questing can get your Quest access suspended. A start with **View only** off shows this warning each time. No other setting lowers that risk.

Running quests on load and automatic enrollment are off by default. [View only](#view-only) starts by itself on load while **Notify** is on. With enrollment on and **View only** off, starting the engine accepts available quests. The plugin uses the host's signed-in account. It has no separate token setting. Start does nothing until the host reports that account, so start again if it says so. Auto-start waits for the account by itself.

## Commands

Choose `action` first. The command picker shows all fields even when the selected action ignores them.

- **Pause and resume** accept an optional `quest` ID or name. Leave it empty to control the whole queue.
- **Badge** requires `games` and accepts an optional `hours` value per game.
- **All other actions** use only `action`. Leave `quest`, `games` and `hours` empty.

| Command | Effect |
| --- | --- |
| `/phoenix start` | Starts the engine. A later tick reads the quest list and, with **View only** off, processes eligible quests. |
| `/phoenix pause` | Suspends the whole queue. |
| `/phoenix resume` | Continues a paused queue or badge run. Otherwise starts nothing and replies `Nothing is paused`. |
| `/phoenix stop` | Ends the run immediately and clears the local queue and filters. |
| `/phoenix status` | Groups quests by state. Shows remaining Orbs, pause filters, failure notes and unsupported task keys. Reads your Orb balance once. If that read fails, the rest still shows. |
| `/phoenix preview` | Shows the status panel for 15 seconds. Does not start quest work. |
| `/phoenix types` | Fetches quests and groups recognized unsupported task keys. Does not enroll quests. |
| `/phoenix debug` | Fetches a read-only summary. |
| `/phoenix badge games:<n> hours:<n>` | Starts a badge run for 1-500 games. `hours` is optional. See [Game Variety](#game-variety). |
| `/phoenix pause <quest>` | Adds an exact quest ID or a case-insensitive name fragment to the pause filters. Releases matching lane slots. A repeated filter, ignoring case, is added once. |
| `/phoenix resume <quest>` | Removes pause filters contained in the supplied text, ignoring case. Use the same filter text used for pause. Replies `No pause filter matches` when nothing was removed. |

With a quest name, `pause` and `resume` add `No current quest matches.` to the reply when the name fits no quest in the queue. The filter is still saved or removed.

A broad pause filter can match several quests. Pause filters are held in memory. A queue pause keeps the filters. It also ends the auto-start wait. Stop and account changes clear them.

Pause and Stop cannot recall an HTTP request already sent. See [stop and account changes](ARCHITECTURE.md#stop-and-account-changes).

## View only

With **View only** on, a run reads the quest list every five minutes and sends nothing else. It does not accept quests, report progress or claim rewards, whatever the other settings say. [Game Variety](#game-variety) is a separate command and still sends its events.

- The panel counts rewards that wait, accepted quests and new quests. It shows up to five of them with progress and time left.
- `/phoenix status` lists all of them with progress, end time and reward.
- With **Notify** on, a toast appears once per quest in a run: when Discord reports it completed, when its reward waits, and when an accepted quest is about to end. **End reminder** sets that time to 24, 6 or 1 hour.
- A new quest gets one toast with its name, reward and end time. Several new quests share one toast with their number. The plugin stores the quest IDs it has seen for each account, so a restart does not announce them again. The first read announces every quest you have not accepted.
- **Notices for Orb quests only** limits these toasts to quests with an Orb reward. The panel and the status still show the others.

With **Notify** on, view only starts by itself when Discord starts. It does not start while Discord suspends quests on the account, and starts again at the first launch after the suspension ends.

Turning the setting on during a run clears the queue and stops quest writes that have not left yet. Turning it off changes nothing until the next `/phoenix start`.

## Game Variety

Stop or close the current run first. Run `/phoenix badge games:100` to report one hour for each of 100 games. Choose 1 to 500 games. The optional `hours` value must be positive and cannot exceed 24. Use `hours:0.5` for 30 minutes per game.

The plugin does the following:

1. Reads your quest list. The badge does not start if Discord reports a suspension or the read fails.
2. Reads the analytics token of your account from Discord.
3. Downloads the public game catalog from Discord's CDN.
4. Posts synthetic events to Discord's `/science` analytics endpoint, up to 50 games per request, with at least 300 ms between batches. No game runs. This may violate Discord's rules and put your account at risk.

The plugin does not wait for the reported play time to pass. Rate limits can extend the run.

A badge that starts replaces a finished or stopped queue and keeps the pause filters. A refused or failed start changes nothing, unless Discord reports a suspension, which stops the run.

Use **Pause**, **Resume** or **Stop** on the panel. Run `/phoenix status` for details. The counter shows sessions in batches that returned HTTP 204. **Completed** means Discord acknowledged all batches. It does not confirm that Discord awarded a badge.

A batch is sent again only after HTTP 429, at most three times in total. Any other failure ends the run.

The plugin remembers acknowledged game IDs for each account. It selects new games first. If there are too few, it fills the remaining slots with the oldest saved games still in the catalog. Repeated games may not increase your variety count. If you stop a badge while a batch is still unanswered, a new badge does not pick the games of that batch.

## Settings

Defaults below come from `Options` in [lib.rs](../plugin/src/lib.rs). Existing installations keep their saved values.

![Plugin settings dialog in Sunbird.](images/settings.png)

*The screenshot shows the saved values of one installation, not the defaults.*

| Setting | Storage key | Default | Behavior |
| --- | --- | --- | --- |
| View only | `viewOnly` | `true` | Reads the quest list and sends no quest requests. See [view only](#view-only). Also on after an update from a version without this setting. |
| Start on load | `autoStart` | `false` | Starts the engine when the plugin loads, or when the host first reports an account. With **View only** off, ignored for an account whose quests Discord has suspended, also after the suspension ends. [View only](#view-only) also starts on load without this setting while **Notify** is on. |
| Enroll quests | `autoEnroll` | `false` | Accepts eligible quests during a scan. Automated questing can get your Quest access suspended. Ignored in view only. Ignored for an account whose quests Discord has suspended, also after the suspension ends. |
| Orb quests only | `orbQuestsOnly` | `false` | Filters out quests without an Orb reward. |
| Random Delay | `randomDelay` | `15` seconds | Maximum extra delay added to initial parallel starts. Values are clamped to 0-3600 seconds. |
| Game Concurrency | `gameConcurrency` | `1.0` | Number of desktop play, activity, and achievement quests that hold lane slots. Desktop play quests of one game share a slot. Clamped to 1-3. |
| Video Concurrency | `videoConcurrency` | `2.0` | Number of video quests that hold lane slots. Clamped to 1-4. |
| Try To Claim Reward | `tryToClaimReward` | `false` | Attempts reward claims after completion. A claim can require a CAPTCHA. |
| Achievement bypass | `achievementBypass` | `false` | **Can get your Quest access suspended.** Finishes activity achievements that heartbeats cannot. See [achievement bypass](#achievement-bypass). |
| Verbose Logging | `verbose` | `false` | Logs each task write, including desktop play and claim posts. The lines name no quest or account and hold no payload or token. |
| Notify | `notify` | `true` | Shows toasts for completion and successful claims, and the [view only](#view-only) notices. Also starts view only on load. The warning at a start always shows. |
| Notices for Orb quests only | `noticeOrbsOnly` | `false` | Limits the view only toasts to quests with an Orb reward. Hides no quest. |
| End reminder | `endReminder` | `24` hours | How long before its end an accepted quest gets a toast in view only: 24, 6 or 1 hour. |

Video Concurrency (1-4) and Game Concurrency (1-3) are sliders. The engine clamps numeric values when it uses them. Higher concurrency does not bypass shared request pacing. Initial parallel starts in each lane are spaced by 45 seconds plus the random delay. Later replacements start when their slot is available.

### Achievement bypass

Some activity achievements refuse heartbeats. With this setting off, such a quest fails, and its failure banner names the setting. With it on, the plugin does the following once per quest and run:

1. Authorizes the quest's app on your account. A toast names the quest.
2. Reports the achievement as done to the activity's own server, although you did not play it.
3. Reads the quest list. Only Discord's list marks the quest as completed.

Before you turn it on:

- Discord can treat this as automation and suspend your Quest access.
- The app keeps access to your account until you remove it in Discord under **User Settings > Authorized Apps**. The plugin does not remove it.
- The activity's server can refuse the report. The quest then fails with the reason.

An update keeps the saved value. If you turned this setting on in version 0.3.6, it is on again in 0.3.7, and the plugin no longer removes the app's access afterward.

The plugin does not use this route in view only or while Discord suspends quests on the account. To retry a failed quest after you turn the setting on, run `/phoenix stop`, then `/phoenix start`.

## Status panel

The panel is a floating window. Drag its header to move it, and use the collapse control to shrink it to that header: the state, the number of finished quests out of the total, the failed count, the estimated time left, the Orbs, and a pause icon, or stop and resume icons while paused. Expanded, it shows one row per running quest with the time it has left, and the progress bar. **pause** keeps the queue, the run count and the last progress values. **resume** continues that run. **stop** clears the local queue and closes the panel. It does not undo progress already recorded by Discord. The run count starts at zero on each new run and leaves out quests that were already completed.

The close control (×) stops the run, like **stop**: it ends quest and badge work, also while paused, and clears the local queue and filters. To keep quests running with less on screen, collapse the panel instead. In [view only](#view-only), × only hides the panel, because notices do not need it. `/phoenix status` opens it again. Use `/phoenix start` to open the panel expanded at its initial position, near the center of a 1430 × 1000 window. The position is fixed, so it can differ from the center on other window sizes. A Discord build without floating panels shows a card beside the account controls instead. On that card, **more** and **less** expand and collapse it. See [panel states](PANEL-STATES.md).

The panel only counts failed quests. The reason for each failure shows in an error banner in the bottom right corner, which stays until you close it. The same banner reports a stop caused by an account change or a quest suspension. The **Notify** setting does not turn these banners off.

`/phoenix preview` shows the panel for 15 seconds. When the engine is stopped, **×** dismisses it sooner. The preview does not start the engine.

| On the panel | Meaning |
| --- | --- |
| 0/9 and N failed | Quests done in this run out of the total, and failures. Unsupported tasks stay outside the count and the bar. |
| ~4m | Estimated time left, for one quest row or, in the header and next to the progress bar, for the queue. A quest row without a known estimate shows none. |
| 700 🔮 | Remaining base Orbs for active and waiting quests. Discord determines any bonus. |
| 🍿 and 🎮 | Video and game quests. The card beside the account controls also shows used slots and limits. Desktop play, activities and achievements share game slots. |
| 🔒 signups in ~15m | Time until the next enrollment attempt after a rate limit. Enrolled quests can continue. |

The Orb total excludes individually paused, completed, failed, claimed and unsupported quests. It disappears at zero. Pausing the whole queue keeps this total and hides the timers and slot counts.

Use `/phoenix status` for full names grouped by state. Empty sections stay hidden.

A console-only quest can appear in the status list with `Requires PlayStation` or `Requires Xbox` and the original task key. The plugin skips that task. If the same quest also offers a supported desktop task, it can use that task.

A quest row holds at most 40 characters, so the plugin shortens a long name with `...`. Use `/phoenix status` to read the full name.

For example, two videos with two and five minutes left can share the next five minutes. A third three-minute video can use the first free slot after two minutes. The estimate for all three is about five minutes. A concurrent seven-minute game brings the estimate to seven minutes.

The queue estimate stays visible while the queue runs and has work left, also while a quest retries or waits for its next progress. It is the longer of the video and game lanes, which run at the same time, not the sum of all quests. An activity achievement counts as one minute. Failed, unsupported, withheld and individually paused quests do not count.

Estimates assume one second of credit per second for timed tasks. They update from the last recorded progress. Delayed responses, request pacing, final confirmation and new arrivals can change the result. Use `/phoenix status` for full names, unsupported keys and failure notes. Turn off **Notify** if completion messages cover the panel.

## Troubleshooting

| Symptom | Meaning and next step |
| --- | --- |
| Quests show but do not progress | **View only** is on. See [view only](#view-only). |
| `Orb balance unavailable` in status | Discord refused the read or sent no number. Nothing else depends on it. |
| Nothing is queued | Check `/phoenix debug`, enrollment, pause filters, expiry, and the Orb-only setting. Not every quest type is supported. |
| Discord has suspended quests | `/quests/@me` reported an enrollment block or an access suspension. The queue and the badge stop, and neither starts until the end time, also after a restart. Without a readable end time, restart Sunbird to check again. |
| Signed out, HTTP 401 | Discord rejected the session. The queue stops, clears and sends no more requests. Explicit commands such as `types`, `debug` and `badge` still send theirs. Sign in again, then run `/phoenix start`. `/phoenix status` shows the reason. |
| Last scan failed, or 5 failures in a row | Claims and quest progress wait until a quest list is read, also after a rate limit. After 5 failed reads in a row the queue stops. Start it again once Discord answers. Rate limits do not count. |
| Waiting for confirmation | Discord did not confirm the last request of a quest. It is not sent again, and the quest counts as neither failed nor completed. The plugin reads the quest list once. Check the quest in Discord. |
| Rate limit with no reachable end | Discord limited every request and named no end. The run stops, Start is refused and `/phoenix status` names the limit. |
| New signups blocked | Discord returned a rate limit. The plugin stores a deadline for that account. Already enrolled quests can continue. A limit with no reachable end stops signups for that run only. |
| No channel for a stream key | Activity tasks need a suitable DM or guild voice channel in the account's accessible channel lists. Desktop play does not. |
| Listed under `WITHHELD` | The latest quest list cannot be trusted for that quest: its entry is unreadable or its ID is listed twice. Nothing is sent for it until a later list is clean. An unfinished quest that stays like this for five quest lists in a row ends as failed with that reason. |
| Discord did not confirm video progress | Five answers in a row showed no higher progress, and no quest list showed any either. The task ended. Check the quest in Discord. |
| Discord did not confirm desktop play progress | Five answers in a row showed no higher progress for this quest, and no other quest of the same game got credit meanwhile. The task ended. |
| Reward needs a CAPTCHA | Complete the claim through Discord. The plugin does not solve CAPTCHAs. |
| `turn on "Achievement bypass"` in a failure | The activity refused heartbeats. Read [achievement bypass](#achievement-bypass) before you turn the setting on. |
| Account changed | The plugin clears the queue, pause filters and badge run of the previous account. If a run ended, restart Sunbird before starting again, as the plugin's message instructs. |
| Loop stops after an error | Reload the plugin. Start and Stop do not recreate deferred loops after a trap. |

Before reporting a problem, read [how to report a bug](../CONTRIBUTING.md#report-a-bug). Do not publish raw authentication traffic or account data.
