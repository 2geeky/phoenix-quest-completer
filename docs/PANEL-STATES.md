# Phoenix panel states

This document defines the visible states of the Phoenix Quest panel. The panel
is a floating window with a header and a body. The host draws the drag handle,
the collapse control (`–`, `□` when collapsed) and the close control (`×`). The
host controls the final width and clipping. All panel text is lowercase.

Times use one form everywhere: `<1m`, `~4m`, `~1h 03m`.

## Window behaviour

- The panel opens expanded. Drag the header to move it.
- Collapsed, it shows the state, the finished count out of the total, the failed
  count, the time left, the Orbs, and a pause (`‖`) button, or a stop (`■`) and
  a resume (`▶`) button while paused. Expanded, it adds the rows and the progress
  bar. It has no `close` button: `×` does that.
- The panel has no title. The state is drawn in the header in its place, because
  a title cannot change while the panel is open.
- The icons stand for the words `pause`, `stop` and `resume`: the host draws a
  header button's word larger than the counts, and a plugin cannot change that
  size.
- The panel is as wide as its widest row, so nothing runs past the card. Near
  the right edge of the window a wide panel can reach past that edge.
- The host does not tell the plugin where the panel is or whether it is
  collapsed. Updates preserve both settings. The `start` action restores the
  expanded panel at its initial position, near the center of a 1430 × 1000
  window. The plugin cannot read the window size to adjust that position.
- `×` stops quest and badge work, also while paused, and closes the panel. A
  toast names `/phoenix start`.
- In view only, or once a run is over, `×` only closes the panel. A toast names
  `/phoenix status`, which opens the panel again. `start`, `resume` and
  `preview` open it too.

## Queue panel

### Running

![Expanded quest panel while running: two game rows and one video row with progress and time left, above the progress bar.](images/panel-running.png)

Paused:

![Expanded quest panel while paused: the header has a stop button and a resume button.](images/panel-paused.png)

The expanded panel shows one row per occupied slot. Game rows appear before
video rows. The progress count covers only this run.

### View only

The header shows `view only`, `scanning…` before the first read, `retrying`
after a failed read, or `paused`. There is no progress bar and no estimate. The
body starts with the counts, then shows at most five quests: waiting rewards
first, then accepted quests, then new ones.

```text
1 rewards · 1 accepted · 1 new
reward · Trailer
50% · Werewolf · 9h 49m
new · Trailer 2
```

### Other header states

| State | Header text | Header icons | Body buttons |
| --- | --- | --- | --- |
| Preview while stopped | `stopped` | none | none |
| First scan | `scanning…` | pause | none |
| Empty queue | `no quests` | pause | none |
| Last scan failed | `retrying  · 0/9` | pause | none |
| Paused | `paused  · 3/9 · 700 left 🔮` | stop, resume | none |
| All rows settled, end not yet confirmed | `confirming  · 9/9` | pause | none |
| Only quests held by a pause filter are left, queued or still to enroll | `waiting` | pause | none |
| Signups held with nothing else to run | `blocked` | pause | none |
| Account suspended from quests | `blocked` | none | none |
| Rate limit with no reachable end | `blocked` | none | none |
| All done | `completed  · 9/9` | none | none |
| Ended with failures | `queue ended  · 8/9 · 1 failed` | none | none |

A failed or rate-limited scan holds claims and quest work. After 5 failed reads in a row, or a
401 from Discord, the run stops and `/orion status` shows the reason.

`/orion preview` opens the panel for 15 seconds. It does not scan or send
progress. Pause preserves the queue and the run
count. `stop` clears the queue. The next run counts from zero.

`completed` appears only after the run has ended with no failed quest and none waiting for confirmation.

A quest whose ID, end, completion or claim time cannot be read is not added, and
nothing is written for it. A row already queued stays and is listed under
`WITHHELD` with the reason, as is a quest listed more than once.

Automatic reward claiming is one attempt per quest. A CAPTCHA or claim error
does not keep the queue scanning. The reason stays next to the completed quest in
`/orion status` until a claim is confirmed.

## Docked card fallback

A Discord build without floating panels gets the card beside the account
controls instead. The two never show together. Collapsed, that card is one row:
`more`, the status and the run controls. The host reserves a title line and a
subtitle line in it, so the row sits under that empty space. `more` shows the
rows and the progress bar, and `less` hides them. That card has no `×`, so it
shows `close` once a run is over and during a preview.

## Command status

The panel stays compact. `/orion status` contains the detailed queue sections:

```text
Phoenix Quests · Running
4/6 done     1 failed

ACTIVE
🎮 18% · Werewolf · ~4m

PAUSED
🍿 62% · Trailer

FAILED
Achievement Werewolf · heartbeat credited nothing

COMPLETED
🍿 Trailer 2

UNSUPPORTED
Console Quest
  Requires Xbox · PLAY_ON_XBOX
```

In view only the title is `Phoenix Quests · View only` and the sections are
`REWARD WAITING`, `ACCEPTED` and `NOT ACCEPTED`.

Every status reply ends with the Orb balance, or with the reason why it could
not be read.

The status command uses full quest names. The panel uses short rows because
the host controls the available width.
