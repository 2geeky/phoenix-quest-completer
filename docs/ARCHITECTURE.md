# Architecture

Phoenix Quests is a Rust WebAssembly component hosted by Sunbird Desktop. It uses Sunbird for authenticated Discord requests, generic HTTP, JSON, storage, timers, settings, commands, and UI.

The plugin has no standalone executable or backend service. It does not ask users to paste a Discord token. Public entry points are lifecycle callbacks, the local `/orion` and `/phoenix` commands, and the settings and panel handlers.

## System boundaries

```mermaid
flowchart LR
    User[Commands and settings] --> Engine[Quest engine in Wasm]
    Engine --> Host[Sunbird SDK and host]
    Host --> REST[Discord REST: quest state and progress]
    Host --> UI[Panel and toasts]
    Host --> Storage[Plugin settings and cooldown storage]
```

REST responses supply quest credit. The plugin starts no game and opens no local RPC connection.

The [build guide](BUILDING.md#host-requirements) owns the compatible host revision and required interfaces. The [usage guide](USAGE.md#commands) owns the command reference. [Settings](USAGE.md#settings) lists every storage key and default.

## Modules

| File | Responsibility | Main dependencies |
| --- | --- | --- |
| [lib.rs](../plugin/src/lib.rs) | Plugin manifest, settings, lifecycle, and command handler. | All local modules and the SDK. |
| [commands.rs](../plugin/src/commands.rs) | Start, pause, resume, stop, and panel button events. | `state`, `quest`, and `panel`. |
| [state.rs](../plugin/src/state.rs) | `RunState`: the engine, queue, filters, account and scan state, and their transitions. | `quest`. |
| [scan.rs](../plugin/src/scan.rs) | Quest refresh and reward claims. | `quest`, `state`, and `cooldown`. |
| [scheduler.rs](../plugin/src/scheduler.rs) | The engine tick, concurrency lanes, and start timing. | `scan`, `process`, and `state`. |
| [watch.rs](../plugin/src/watch.rs) | View only: reads the quest list, announces changes, and supplies the panel and status text. | `quest` and `state`. |
| [process.rs](../plugin/src/process.rs) | Progress for one quest: video, desktop play, activity, and achievement heartbeats. | `quest`, `achievement`, and `traffic`. |
| [achievement.rs](../plugin/src/achievement.rs) | The opt-in achievement bypass: one authorization and one report to the activity. | `traffic` and host HTTP. |
| [panel.rs](../plugin/src/panel.rs) | Panel content and status command text. Draws the docked card when the floating panel is refused. | `state`, `floating`, and host UI. |
| [floating.rs](../plugin/src/floating.rs) | The floating panel: layout, in-place redraw, and the closed state. | `panel` and host UI. |
| [quest.rs](../plugin/src/quest.rs) | Quest parsing, task selection, progress and claim requests, and channel-derived stream keys. | Host JSON and Discord reads, plus `traffic`. |
| [traffic.rs](../plugin/src/traffic.rs) | Shared write pacing, rate-limit cooldowns, and guarded single-attempt writes. | Host clock, sleep, and Discord writes. |
| [cooldown.rs](../plugin/src/cooldown.rs) | Enrollment deadlines stored by account. | Host plugin storage. |
| [host.rs](../plugin/src/host.rs) | The single entry point for host calls. A native test build gets [a fake host](../plugin/src/host/fake.rs). | The SDK bindings. |

The SDK is the plugin crate's only direct dependency. The host defines the imported interfaces and generates the bindings.

## Lifecycle and state

Initialization declares `/orion` and `/phoenix`, attempts to create the docked card, reads settings, and schedules a deferred callback. With auto-start on, or in view only with notices on, the engine starts at load if the host already reports an account. Otherwise it waits for the first account and starts once. A Start or Stop before then ends the wait. The settings are read again when the wait ends, so a wait for view only never starts quests.

The callback normally waits one second between turns. During a Game Variety run it processes one batch per turn and waits 300 ms between batches. It scans when due, attempts configured reward claims, processes ready quests, and redraws the panel. Start, Pause, Resume and Stop change state. They do not create new loop instances. Reload the plugin if the deferred loop traps.

`RunState` owns everything one run needs: the engine state, the queue, the pause and skip filters, the account, and the scan state. Start, Pause, Stop and an account switch are its methods. Each Pause and Stop raises a generation number. A response that belongs to a tick from an older generation is dropped, except a claim answer: while the account and run are still the same, its result is recorded even after a pause, and the claim is not sent again. A separate run number rises on Stop and on a new run, but not on Pause. A request holds a lease of the account and run number. A request whose lease is no longer valid is not sent, and its answer cannot halt or change a later run. A diagnostic read returns as cancelled then, whatever the answer. A restriction it carries is still recorded. Quest suspensions are kept per account, in memory and in storage, so a reload does not lift one. The record never clears: `autoEnroll` is ignored for that account from then on, and so is `autoStart` unless the run is view only. View only starts on load again once the suspension ends. Logs name no quest, account, channel or server message.

The queue is an in-memory vector of `Active` entries. Each entry holds the selected task, application ID, target, progress, next due time, failure count, lane state, completion state, claim state, and a status note.

`done`, `completed`, and `claimed` are separate flags:

- `done` means the scheduler will not process the entry again. It can mean failure.
- `completed` means Discord reported a readable `completed_at`, in a response to a task request or in a later quest scan.
- `claimed` means a claim response or scan reports that the reward was claimed.

The [status panel](USAGE.md#status-panel) and status command share a read-only view of the queue. It groups supported entries by completion, failure, pause, held slot or waiting state. The scan flag distinguishes an active request from a scheduled scan and a failed scan.

For timed tasks, the estimate uses the larger of remaining target seconds and the delay until the next scheduled update. Each lane reserves held slots first. Quests of one game count one after another. Waiting tasks go to the earliest free slot in queue order. The slower lane determines the queue estimate. Unknown durations and over-capacity lanes suppress the total. The account enrollment deadline is independent of this estimate.

Queue entries, pause filters, skipped quest IDs, and cached stream keys are transient. Enrollment cooldowns use persistent plugin storage under `enroll-after:<account>`. View only stores the last 500 quest IDs it has seen under `seen-quests:<account>`. Settings use the host's settings storage. The plugin does not store a separate authentication token.

## View only

`viewOnly` is on by default. Such a run keeps the listed quests apart from the queue, so the scheduler has no work to start. The tick returns after the read, before claims and jobs, and the run does not finish by itself. It reads every five minutes. `traffic` also refuses every write under `/quests/` while the setting or the run is view only. It checks after pacing, so a write that waited when the setting was turned on never leaves. The setting takes effect at once when turned on, and with the next Start when turned off.

## Discovery and parsing

A scan fetches `GET /quests/@me`. The parser accepts a `quests` array in an object or a bare array. Any other shape is a failed read. It accepts snake_case and camelCase variants for selected fields. Null snake_case values allow a camelCase fallback.

The parser reads the quest name, enrollment and completion timestamps, Orb amounts, task targets, application IDs, progress values, and sealed traffic metadata. A task-specific application ID takes precedence over the quest application ID. A task that the plugin cannot run and that has no readable target is ignored.

Each reward contributes its base quantity to one total and its boosted quantity to another. When the boosted quantity is absent or zero, that entry contributes its base amount to both. The panel and status command show only the base total from the existing scan. They make no extra account requests to infer boost eligibility. The status command reads the Orb balance, once per command.

A broken entry does not hide the others. An entry is unreadable when its ID, end time, completion time, claim time, task configuration or a task target cannot be read; it is not treated as a removed or unsupported quest. A quest with a readable task that the plugin cannot run is unsupported, which is a different thing.

Only the latest accepted list allows work. An unfinished row that the list no longer holds, or that no longer passes the settings, is dropped. A finished row stays for display but is claimed only while listed. A row whose entry is unreadable, or whose ID is listed more than once, stays and is shown as withheld with the reason, and nothing is written for it. This includes a completed row with an open claim. Duplicate IDs are counted over all entries, before expired or filtered copies are dropped. A duplicate with no row gets one only if the run would work on that quest. An unfinished row that five accepted lists in a row withhold ends as failed with the reason; a clean list in between resets the count. A paused row follows the list and resumes on the new state. An unfinished row that leaves the list and returns with the same task in the same run keeps its sent position and failure count. A changed task, target or application under one ID starts the row anew; a claim already sent is still not sent again, and the row keeps the claim result or the reason why no claim follows. A row that waits for confirmation takes its completion from the list before any filter can drop it.

Incomplete quests with a recognized expired UTC timestamp are excluded. The expiry parser accepts `Z` and any `+HH:MM` or `-HH:MM` offset. An end date that cannot be read makes the entry unreadable, so it is not eligible. Tasks with a readable target that is not positive are excluded.

Scans run approximately every 30 seconds while the engine is active, and every five minutes in view only. A scan can enroll eligible quests, retain terminal entries, update credited progress, and add new queue entries. Timing depends on request latency and pacing.

## Task selection

A quest can offer several tasks. `quest::pick` selects one in this order:

1. `ACHIEVEMENT_IN_ACTIVITY`.
2. `PLAY_ACTIVITY`.
3. `WATCH_VIDEO`.
4. `WATCH_VIDEO_ON_MOBILE`.
5. Another key containing `VIDEO`.
6. `PLAY_ON_DESKTOP`.
7. Another key starting with `PLAY`, classified as unsupported.
8. A key starting with `STREAM`, classified as unsupported streaming.
9. Another key containing `ACTIVITY`.
10. A blocked console or in-game achievement task, retained for unsupported-task reporting.

`PLAY_ON_XBOX`, `PLAY_ON_PLAYSTATION`, and `ACHIEVEMENT_IN_GAME` are blocked before generic matching. Unsupported entries remain visible but hold no scheduler lane.

## Scheduler

The engine has separate video and game lanes. Activity and achievement tasks share game lanes with desktop play. Desktop play quests with the same application ID form one session and hold one slot together. A quest joins a running session without the startup spacing. A started quest keeps its lane while waiting for its next request. Completion, failure, a per-quest pause or Stop frees the slot. A global pause preserves the slot assignment.

The engine polls ready jobs together through a small future join loop. Shared request pacing still applies across lanes. Initial starts in each lane are spaced by 45 seconds plus a bounded random delay. Later replacements use free slots without that startup spacing. The settings define concurrency limits, with engine-side clamping.

| Operation | Nominal cadence |
| --- | --- |
| Quest scan | 30 seconds. |
| Desktop play heartbeat | 60 seconds after a successful response. |
| Video progress | 7 seconds plus up to about 2.5 seconds of clock-derived jitter. |
| Activity or achievement heartbeat | 19 seconds plus up to about 3 seconds of clock-derived jitter. |
| Activity terminal heartbeat | About 500 ms after credited progress reaches its target. |

Cadences use the host clock and can be extended by pacing, rate limits, or a busy iteration. Jitter is derived from the clock. It is not cryptographic randomness.

## REST traffic and completion

| Route | Purpose | Completion evidence |
| --- | --- | --- |
| `GET /quests/@me` | Refresh quest state. | Server completion and claim timestamps. |
| `POST /quests/{id}/enroll` | Accept a quest. | Successful HTTP response permits local enrollment. |
| `POST /quests/{id}/video-progress` | Submit a video timestamp. | A completion timestamp in the response. A local target alone is insufficient. |
| `POST /quests/{id}/heartbeat` for desktop play | Report the selected application without a voice-channel key. | A completion timestamp in the response. The final terminal beat is best effort. |
| `POST /quests/{id}/heartbeat` for activities | Report an application and channel-derived stream key. | Credited progress reaches the target, followed by a successful terminal heartbeat, and a readable completion timestamp (`completed_at`). |
| `POST /quests/{id}/claim-reward` | Attempt a configured reward claim. | A claim timestamp. CAPTCHA fields are reported separately. |
| `POST /oauth2/authorize` | Achievement bypass only: authorize the quest's application. | None. |
| `POST /applications/{id}/proxy-tickets` | Achievement bypass only: get a ticket for the activity's proxy. | None. |
| `POST https://{id}.discordsays.com/.proxy/acf/authorize` and `/quest/progress` | Achievement bypass only: get the activity's token, then report the target. | None. The next quest scan decides. |
| `GET /users/@me/virtual-currency/balance` | Status command: read the Orb balance. | None. |
| `GET /users/@me/channels` | Find a DM channel for an activity stream key. | None. |
| `GET /users/@me/guilds` and `GET /guilds/{id}/channels` | Find a voice channel for an activity stream key. | None. |
| `GET /users/@me?with_analytics_token=true` | Badge command: read the account's analytics token. | None. |
| `GET https://cdn.discordapp.com/detectables/games.json` | Badge command: download the public game catalog, without account credentials. | None. |
| `POST /science` | Badge command: send synthetic game launch and play events. | HTTP 204. |

Video timestamps advance from credited progress and elapsed time. Within a run the timestamp never goes back and rises no faster than real time. A scan moves the position only when the server credit is above it. Only a readable server value counts as progress; a submitted timestamp is never shown as credit. Five answers in a row without higher progress end the task with a reason, at the usual posting pace. A scan that shows more server progress than before resets that count.

Desktop play retains the greatest credited value. Repeated successful responses with no new credit count toward the failure limit, unless another quest of the same game got credit within the last two minutes. Discord can credit such quests in turns. The terminal heartbeat is sent only when no other quest of that game still runs. Reaching the numeric target without server completion does not mark the quest complete.

Activities and activity achievements use a stream key built from an accessible DM or guild voice channel. The lookup can inspect up to 20 guilds. The first denied or failed read ends the walk, and only one walk runs at a time. It caches a key, the finding that no channel exists, or a permanent denial until the run stops. Desktop play does not use this key.

The final write of a timed task is not proof and is not sent again. If its answer has no readable `completed_at`, fails or is lost, the task ends as `waiting for confirmation` and the next tick scans once. Such a row counts as neither failed nor completed. A scan that reports completion announces it. A scan that reports it claimed clears the note without a notice.

HTTP 400, 403, 404 or 410 on a task request ends that task. HTTP 409 and server errors are uncertain.

### Pacing and retries

All Discord writes reserve a shared slot through `traffic`. Quest writes reserve 1,200 to 1,800 ms. Game Variety writes reserve 300 ms. A caller reserves its slot before sleeping. This prevents concurrent jobs from waking into the same slot.

Every write uses `send_once`: one attempt, with the lease and a caller-supplied active predicate checked after pacing. A write that may have reached Discord is not repeated. A 429 sets a deadline from `retry_after`, or 60 seconds without a usable value, and the longest deadline wins. No request waits for it: requests return at once as limited, the scheduler and the badge loop do nothing until it ends, and Stop does not clear it. A `/science` limit holds for at least one second. A limit with no reachable end stops the run, and a later Start is refused with that reason. On an enrollment alone, it only stops signups for that run, and other quests go on. A run stays open while a rate-limited claim is still to be sent. An account suspended from quests sends no badge batch either. A badge start reads `/quests/@me` first and is refused on a suspension or when that read fails. An enrollment 429 does not delay other writes unless Discord marks it global, so already enrolled tasks can continue. Its deadline is kept per account in memory and in storage, so a failed save does not lose it.

Only short pacing slots sleep. A run sends at most one enrollment per quest: any answered or lost enrollment other than a rate limit marks the quest as skipped. A rate-limited one is sent again after the limit.

### Failures

A 401 from Discord on a request with a valid lease stops the run, clears the queue, shows one alert and keeps the reason for `/phoenix status`. Only an explicit Start resumes, and it scans first. A 401 from a third party does not do this.

A failed or rate-limited quest list read, or a response of the wrong shape, ends the tick. Claims and quest work wait until a later scan is accepted, including after Pause and Resume. Five failed reads in a row stop the run with a reason. A rate limit is not counted as a failure, and neither is a request that the plugin dropped itself.

## Game Variety

[badge.rs](../plugin/src/badge.rs) selects games with Windows executables from the public Discord catalog. It runs separately from the quest queue. [events.rs](../plugin/src/badge/events.rs) builds three events per game. Each run has one client heartbeat ID and one launch signature. Each game has a separate session ID. Sequence numbers continue across batches.

Only HTTP 204 advances the saved account history. A batch is sent again only after HTTP 429, with the same event IDs and timestamps, at most three times in total. Any other answer, including a server error or a lost response, ends the run. A batch that is still unanswered is not picked again. The server can acknowledge a batch without granting a badge.

## Stop and account changes

Pause suspends scheduling. Resume shifts the task clocks by the pause duration. Time spent paused does not count toward video progress. The engine runs one tick at a time. Only the next tick clears cancellation, so a quick resume cannot reactivate a pending response from the previous tick.

A Start after a finished run begins with an empty queue, no skipped IDs and no cached stream key; pause filters stay. Stop clears queue entries, pause filters, skipped IDs and the cached stream key. It closes the panel. The next Start scans again. Start needs a confirmed account. Without one it starts nothing and says so, and the next Start tries again. Auto-start waits for the first account instead. The last confirmed account owns the queue, pause filters, skipped IDs, stream key, halt reason and badge run, also with no run. The loop, Start, every command and a press on the card compare the signed-in account with that owner before they read or change any of these, so the result is the same with and without a notification from the host. Another confirmed account clears all of it. It asks the user to restart Sunbird only if a quest run or an unfinished badge run ended. A briefly missing account keeps the run and sends nothing for it. An answer that arrives then still counts if it settles something: a completion, a refused or signed-out answer, a lost or rejected final post, an enrollment mark or a claim note. A badge that is still loading follows the same rule: a briefly missing account does not fail it. Repeated notifications for the same account change nothing. This identity stays in memory and starts fresh on each plugin load.

Every Discord write checks the lease and whether the write is still wanted, after its pacing wait. A write queued before a pause, a stop or an account switch is dropped. A reward claim queued across a pause is sent after the resume. Desktop play also checks before the request and after the response, and a response for another account does not update the queue.

These checks are not a transaction boundary. Pause and Stop cannot recall a request that was already sent. Stop the plugin and let outstanding work settle before switching accounts.

## Achievement authorization

`achievementBypass` is off by default. While it is off, the plugin authorizes no application and contacts no `discordsays.com` endpoint. An activity achievement that heartbeats cannot finish is marked failed, and the reason names the setting.

While it is on, [achievement.rs](../plugin/src/achievement.rs) runs at most once per quest and run. The account, the run, the pause state, the setting, view only, the suspension and the rate limit are checked before each request. A change stops the chain before its next request.

- An accepted or unanswered report does not complete the quest. The quest waits for confirmation from the next scan.
- Any other refusal ends the quest as failed with the step and the HTTP status.
- Codes, tickets and tokens stay in memory for the length of the chain. They are neither logged nor shown.

The plugin does not list or delete grants, because it cannot tell its own grant from one that the user made. Grants stay on the account until the user removes them under Authorized Apps in Discord.

## Permissions and data

The manifest requests three grants:

- `discord_write` permits enrollment, quest progress, claims and Game Variety reports.
- `http` fetches the public game catalog and, with the achievement bypass on, contacts the activity's `discordsays.com` proxy.
- `gateway` remains granted for compatibility with existing plugin permissions. The plugin does not read user settings through it.

The host owns Discord authentication. The plugin has no telemetry service of its own. Game Variety does send data to Discord's analytics: it holds the account's analytics token in memory and posts synthetic launch and play events to `/science`. It stores acknowledged game IDs locally by account. Diagnostics can include quest names and task keys. Review and redact diagnostics before sharing them.

## Build boundaries

The [build tool](../xtask/src/main.rs) creates a separate plugin workspace and points it at the host SDK. It accepts only a clean checkout at the revision in [`sunbird.rev`](../sunbird.rev). It uses the committed [`Cargo.lock`](../Cargo.lock) and fails if the build changes it.

The tool runs the host's packager without edits. The packager optimizes the module with Binaryen `wasm-opt`, creates the component and validates it.

The build depends on the host's source layout. It is not a general adapter for arbitrary Sunbird versions.

## Verification boundaries

[The native tests](BUILDING.md#run-the-tests) run the plugin code against a fake host. They check state and request behavior without a Discord connection.

A complete Wasm build checks SDK and interface compatibility. Host tests check host implementation details. Neither proves live quest credit, full quest completion, visible UI placement, or operating-system compatibility.

The repository does not claim complete integration coverage. Report new test results separately from older client observations. Keep that distinction in bug reports and pull requests.
