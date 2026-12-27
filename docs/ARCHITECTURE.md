# Architecture

Phoenix Quests is a Rust WebAssembly component hosted by Sunbird Desktop. It uses Sunbird for authenticated Discord requests, generic HTTP, JSON, storage, timers, settings, commands, and UI.

The plugin has no standalone executable or backend service. It does not ask users to paste a Discord token. Public entry points are lifecycle callbacks, the local `/orion`, `/phoenix` and `/badge` commands, and the settings and panel handlers.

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
| [process.rs](../plugin/src/process.rs) | Progress for one quest: video, desktop play, activity, and achievement fallback. | `quest`, `traffic`, and `achievement`. |
| [panel.rs](../plugin/src/panel.rs) | Panel content and status command text. Draws the docked card when the floating panel is refused. | `state`, `floating`, and host UI. |
| [floating.rs](../plugin/src/floating.rs) | The floating panel: layout, in-place redraw, and the closed state. | `panel` and host UI. |
| [quest.rs](../plugin/src/quest.rs) | Quest parsing, task selection, progress and claim requests, and channel-derived stream keys. | Host JSON and Discord reads, plus `traffic`. |
| [traffic.rs](../plugin/src/traffic.rs) | Shared write pacing, rate-limit cooldowns, and guarded single-attempt writes. | Host clock, sleep, and Discord writes. |
| [cooldown.rs](../plugin/src/cooldown.rs) | Enrollment deadlines stored by account. | Host plugin storage. |
| [achievement.rs](../plugin/src/achievement.rs) | Optional OAuth/proxy achievement flow and grant cleanup. | Discord requests, generic HTTP, and account identity. |
| [host.rs](../plugin/src/host.rs) | The single entry point for host calls. A native test build gets [a fake host](../plugin/src/host/fake.rs). | The SDK bindings. |

The SDK is the plugin crate's only direct dependency. The host defines the imported interfaces and generates the bindings.

## Lifecycle and state

Initialization declares `/orion`, `/phoenix` and `/badge`, attempts to create the docked card, reads settings, and schedules a deferred callback. Auto-start decides whether the engine starts immediately.

The callback normally waits one second between turns. During a Game Variety run it processes one batch per turn and waits 300 ms between batches. It scans when due, attempts configured reward claims, processes ready quests, and redraws the panel. Start, Pause, Resume and Stop change state. They do not create new loop instances. Reload the plugin if the deferred loop traps.

`RunState` owns everything one run needs: the engine state, the queue, the pause and skip filters, the account, and the scan state. Start, Pause, Stop and an account switch are its methods. Each Pause and Stop raises a generation number. A response that belongs to a tick from an older generation is dropped.

The queue is an in-memory vector of `Active` entries. Each entry holds the selected task, application ID, target, progress, next due time, failure count, lane state, completion state, claim state, and a status note.

`done`, `completed`, and `claimed` are separate flags:

- `done` means the scheduler will not process the entry again. It can mean failure.
- `completed` means the task path accepted completion. The exact evidence depends on the task type.
- `claimed` means a claim response or scan reports that the reward was claimed.

The [status panel](USAGE.md#status-panel) and status command share a read-only view of the queue. It groups supported entries by completion, failure, pause, held slot or waiting state. The scan flag distinguishes an active request from a scheduled scan and a failed scan.

For timed tasks, the estimate uses the larger of remaining target seconds and the delay until the next scheduled update. Each lane reserves held slots first. Waiting tasks go to the earliest free slot in queue order. The slower lane determines the queue estimate. Unknown durations and over-capacity lanes suppress the total. The account enrollment deadline is independent of this estimate.

Queue entries, pause filters, skipped quest IDs, and cached stream keys are transient. Enrollment cooldowns use persistent plugin storage under `enroll-after:<account>`. Settings use the host's settings storage. The plugin does not store a separate authentication token.

## Discovery and parsing

A scan fetches `GET /quests/@me`. The parser accepts a `quests` array in an object or a bare array. It accepts snake_case and camelCase variants for selected fields. Null snake_case values allow a camelCase fallback.

The parser reads the quest name, enrollment and completion timestamps, Orb amounts, task targets, application IDs, progress values, and sealed traffic metadata. A task-specific application ID takes precedence over the quest application ID.

Each reward contributes its base quantity to one total and its boosted quantity to another. When the boosted quantity is absent or zero, that entry contributes its base amount to both. The panel and status command show only the base total from the existing scan. It makes no extra account requests to infer boost eligibility.

Incomplete quests with a recognized expired UTC timestamp are excluded. The expiry parser accepts `Z` and `+00:00`. Unknown timestamp formats stay eligible. Tasks without a positive target are excluded.

Scans run approximately every 30 seconds while the engine is active. A scan can enroll eligible quests, retain terminal entries, update credited progress, and add new queue entries. Timing depends on request latency and pacing.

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

The engine has separate video and game lanes. Activity and achievement tasks share game lanes with desktop play. A started quest keeps its lane while waiting for its next request. Completion, failure, a per-quest pause or Stop frees the slot. A global pause preserves the slot assignment.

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
| `POST /quests/{id}/heartbeat` for activities | Report an application and channel-derived stream key. | Credited progress reaches the target, followed by a successful terminal heartbeat. |
| `POST /quests/{id}/claim-reward` | Attempt a configured reward claim. | A claim timestamp. CAPTCHA fields are reported separately. |

Video timestamps advance from credited progress and elapsed time. The UI can use a submitted timestamp when a successful response omits a progress value. This does not substitute for the completion timestamp.

Desktop play retains the greatest credited value. Repeated successful responses with no new credit count toward the failure limit. Reaching the numeric target without server completion does not mark the quest complete.

Activities and activity achievements use a stream key built from an accessible DM or guild voice channel. The lookup can inspect up to 20 guilds. It caches a key, or the finding that no channel exists, until the run stops. Desktop play does not use this key.

Activity achievements have an additional rule: once the target was already credited, a failed terminal request can still end the local entry as completed. The optional OAuth fallback accepts a successful progress response. These paths do not have the same timestamp requirement as desktop play and video.

### Pacing and retries

All Discord writes reserve a shared slot through `traffic`. Quest writes reserve 1,200 to 1,800 ms. Game Variety writes reserve 300 ms. A caller reserves its slot before sleeping. This prevents concurrent jobs from waking into the same slot.

Every write uses `send_once`: one attempt, with the account and a caller-supplied active predicate checked after pacing. The quest engine does not repeat a write that may have reached Discord. A 429 holds later requests for `retry_after`, which is bounded, and long sleeps are split into host-sized chunks. An enrollment 429 does not delay other writes unless Discord marks it global, so already enrolled tasks can continue. The scan records its deadline for that account.

Reads that the queue makes on its own (quest scan, OAuth grant listing, channel lookup) wait out the same cooldown and then check that they are still wanted. `/orion types` and `/orion debug` report the cooldown instead of waiting. Grant removal can still run after a stop, but never for another account.

## Game Variety

[badge.rs](../plugin/src/badge.rs) selects games with Windows executables from the public Discord catalog. It runs separately from the quest queue. [events.rs](../plugin/src/badge/events.rs) builds three events per game. Each run has one client heartbeat ID and one launch signature. Each game has a separate session ID. Sequence numbers continue across batches.

Only HTTP 204 advances the saved account history. On HTTP 429, server errors or network failures, the plugin makes up to three attempts with the same event IDs and timestamps. A lost response can cause a duplicate submission. HTTP 401 and 403 end the run. The server can acknowledge a batch without granting a badge.

## Stop and account changes

Pause suspends scheduling. Resume shifts the task clocks by the pause duration. Time spent paused does not count toward video progress. The engine runs one tick at a time. Only the next tick clears cancellation, so a quick resume cannot reactivate a pending response from the previous tick.

Stop clears queue entries, pause filters, skipped IDs and the cached stream key. It closes the panel. The next Start scans again. The plugin records its account at initialization, or at Start if initialization had no identity. The first account notification fills an unknown identity. Repeated notifications for the same account preserve the queue and show no warning. A notification for a different confirmed account clears the queue. It asks the user to restart Sunbird only if the engine was running or paused. Idle startup identity changes do not claim to have stopped a queue. This identity stays in memory and starts fresh on each plugin load.

Every Discord write checks the account and whether the write is still wanted, after its pacing wait. A write queued before a pause, a stop or an account switch is dropped. A reward claim queued across a pause is sent after the resume. Desktop play also checks before the request and after the response, and a response for another account does not update the queue.

These checks are not a transaction boundary. Pause and Stop cannot recall a request that was already sent. The achievement flow sends its `discordsays.com` requests directly, outside write pacing, and checks identity between stages. Stop the plugin and let outstanding work settle before switching accounts.

## Achievement authorization

The OAuth fallback is disabled by default. It runs only for activity achievement handling when enabled. It is separate from the ordinary heartbeat path.

The flow validates the application ID, confirms an account, and snapshots existing grants for that application. It then authorizes the application, obtains a proxy ticket, and sends authorization and progress requests to the application's `discordsays.com` endpoint.

After the attempt, cleanup lists grants and attempts to delete matching grants absent from the snapshot. It preserves grants that existed before the attempt. Cleanup checks account identity before its main stages and stops if identity changes.

Cleanup is best effort. Network errors, account changes, process termination, and gaps in per-request account checks can prevent complete cleanup. A failed grant snapshot aborts the flow before authorization. The native tests cover the request chain and its cancellation against a fake server. It has no recorded live check.

## Permissions and data

The manifest requests three grants:

- `discord_write` permits enrollment, quest progress, claims and Game Variety reports.
- `http` fetches the public game catalog and supports requests to the activity proxy in the optional achievement flow.
- `gateway` remains granted for compatibility with existing plugin permissions. The plugin does not read user settings through it.

The host owns Discord authentication. The optional achievement flow holds codes, tickets, and activity tokens in memory while it runs. Game Variety uses the signed-in account’s analytics token in memory and sends events to Discord. It stores acknowledged game IDs locally by account. Diagnostics can include quest names, task keys, and grant identifiers. Review and redact diagnostics before sharing them.

## Build boundaries

The [build tool](../xtask/src/main.rs) creates a separate plugin workspace and points it at the host SDK. It accepts only a clean checkout at the revision in [`sunbird.rev`](../sunbird.rev). It uses the committed [`Cargo.lock`](../Cargo.lock) and fails if the build changes it.

The tool runs the host's packager without edits. The packager optimizes the module with Binaryen `wasm-opt`, creates the component and validates it.

The build depends on the host's source layout. It is not a general adapter for arbitrary Sunbird versions.

## Verification boundaries

[The native tests](BUILDING.md#run-the-tests) run the plugin code against a fake host. They check state and request behavior without a Discord connection.

A complete Wasm build checks SDK and interface compatibility. Host tests check host implementation details. Neither proves live quest credit, full quest completion, visible UI placement, or operating-system compatibility.

The repository does not claim complete integration coverage. Report new test results separately from older client observations. Keep that distinction in bug reports and pull requests.
