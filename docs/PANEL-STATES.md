# Phoenix panel states

This document defines the visible states of the Phoenix Quest panel. The panel
is a floating window with a header and a body. The host draws the drag handle,
the collapse control (`–`, `□` when collapsed) and the close control (`×`). The
host controls the final width and clipping. All panel text is lowercase.

Times use one form everywhere: `<1m`, `~4m`, `~1h 03m`.

## Window behaviour

- The panel opens collapsed to its header. Drag the header to move it.
- Collapsed, it shows the state, the finished count out of the total, the failed
  count, the time left, the Orbs, and a pause (`‖`) icon, or resume (`▷`) and
  stop (`□`) icons while paused. Expanded, it adds the rows, the progress bar,
  and `close` when a run ends.
- The panel has no title. The state is drawn in the header in its place, because
  a title cannot change while the panel is open.
- The icons stand for the words `pause`, `resume` and `stop`: the host draws a
  header button's word larger than the counts, and a plugin cannot change that
  size.
- The panel is as wide as its widest row, so nothing runs past the card. Near
  the right edge of the window a wide panel can reach past that edge.
- The host does not tell the plugin where the panel is or whether it is
  collapsed. Both last while the panel is open. A new panel opens collapsed in
  the bottom right of a window about 1430 by 1000 points, for example after
  `stop`, a reload or a restart. A plugin cannot read the window size.
- `×` closes the panel and leaves the run alone. A toast names
  `/phoenix status`, which opens the panel again. `start`, `resume`, `badge` and
  `preview` open it too.

## Queue panel

### Running

```text
+-----------------------------------------------+
| running  · 0/9 · ~7m · 700 🔮  ‖       □  × |
+-----------------------------------------------+
```

```text
+-----------------------------------------------+
| running  · 0/9 · ~7m · 700 🔮  ‖       –  × |
| 🎮 18% · werewolf · ~4m                       |
| 🍿 62% · trailer · <1m                        |
| 🔒 signups in <1m                             |
| [ 0/9 · ~7m ]                                 |
+-----------------------------------------------+
```

The expanded panel shows one row per occupied slot. Game rows appear before
video rows. The progress count covers only this run.

### Other header states

| State | Header text | Header icons | Body buttons |
| --- | --- | --- | --- |
| Preview while stopped | `stopped` | none | `close` |
| First scan | `scanning…` | pause | none |
| Empty queue | `no quests` | pause | none |
| Last scan failed | `retrying  · 0/9` | pause | none |
| Paused | `paused  · 3/9 · 700 left 🔮` | resume, stop | none |
| All done | `completed  · 9/9` | none | `close` |
| Ended with failures | `queue ended  · 8/9 · 1 failed` | none | `close` |

`/orion preview` opens the panel for 15 seconds. It does not scan or send
progress. Pause releases local sessions and preserves the queue and the run
count. `stop` clears the queue. The next run counts from zero.

Automatic reward claiming is one attempt per quest. A CAPTCHA or claim error
does not keep the queue scanning. Full failure notes remain in `/orion status`.

## Badge panel

These states apply to a `badge` run. The panel has no rows.

| State | Header text | Header icons | Body |
| --- | --- | --- | --- |
| Loading the token and catalog | `badge · loading` with a count | pause | progress bar |
| Running | `badge · running  · 50/500 · ~17s` | pause | `[ 50/500 · ~17s ]` |
| Paused | `badge · paused  · 50/500` | resume, stop | `[ 50/500 ]` |
| Failed batch | `badge · failed  · 50/500 · 50 failed` | none | advice, `[ 50/500 · 50 failed ]`, `close` |
| Completed | `badge · completed  · 500/500` | none | `[ 500/500 ]`, `close` |

## Docked card fallback

A Discord build without floating panels gets the card beside the account
controls instead. The two never show together. Collapsed, that card is one row:
`more`, the status and the run controls. The host reserves a title line and a
subtitle line in it, so the row sits under that empty space. `more` shows the
rows and the progress bar, and `less` hides them.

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

The status command uses full quest names. The panel uses short rows because
the host controls the available width.
