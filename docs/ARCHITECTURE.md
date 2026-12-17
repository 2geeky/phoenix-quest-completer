# Architecture

The plugin is a WebAssembly component hosted by Sunbird Desktop. The SDK supplies Discord requests, storage, timers, a settings form, a panel, commands, and desktop session resources. The compatible host must provide the session and sound extensions linked in the README.

## Modules

- `lib.rs` owns the lifecycle, options, panel, commands, scheduler, and active quest state. Separate deferred loops drive quest work and session cleanup.
- `quest.rs` reads quests, selects supported tasks, and handles enrollment, progress, and reward requests. Progress comes from server responses. The scheduler requires server confirmation before marking a quest complete.
- `traffic.rs` paces writes and handles retry delays and rate limits. Account and cancellation checks guard queued operations.
- `cooldown.rs` stores enrollment deadlines by account.
- `sessions.rs` owns optional RPC presence, activity suppression, session tails, and completion sounds. A tail sends no quest heartbeats.
- `achievement.rs` implements the optional activity achievement flow and attempts to clean up grants it creates.

## Boundaries

Desktop play progress uses REST heartbeats. RPC over IPC creates a separate local presence session. It does not create a native detected-game entry. The gateway grant allows the host to read cached visibility settings. Resource release restores the prior setting during normal cleanup. A whole-process crash can interrupt restoration.

Stopping or switching accounts cancels pending work and releases session resources. Responses from an earlier account do not update the current queue. The host must bind session operations to the correct account. The plugin skips unsupported console and stream tasks.

`build.py` creates a separate plugin workspace and uses the host SDK and lockfile. It invokes the host packager, skips its Binaryen optimization step, and retains component validation. The regression suites compile selected Rust code with host stubs. They do not replace full host integration tests.
