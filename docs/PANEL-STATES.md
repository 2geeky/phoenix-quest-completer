# Phoenix panel states

This document defines the visible states of the Phoenix Quest panel. The panel
is a floating window with a header and a body. The host draws the drag handle,
the collapse control (`–`, `□` when collapsed) and the close control (`×`). The
host controls the final width and clipping. All panel text is lowercase.

Times use one form everywhere: `<1m`, `~4m`, `~1h 03m`.

## Window behaviour

- The panel opens collapsed to its header. Drag the header to move it.
- Collapsed, it shows the state, the slot and Orb counts, the failed count, and
  a pause (`‖`) or resume (`▷`) icon. Expanded, it adds the rows, the progress
  bar, and `stop` while paused. It has no `close` button: `×` does that.
- The panel has no title. The state is drawn in the header in its place, because
  a title cannot change while the panel is open.
- The icons stand for the words `pause` and `resume`: the host draws a header
  button's word larger than the counts, and a plugin cannot change that size.
- The panel is as wide as its widest row, so nothing runs past the card. Near
  the right edge of the window a wide panel can reach past that edge.
- The host does not tell the plugin where the panel is or whether it is
  collapsed. Both last while the panel is open. A new panel opens collapsed in
  the host's default corner, for example after `stop`, a reload or a restart.
- `×` closes the panel and leaves the run alone. A toast names
  `/phoenix status`, which opens the panel again. `start`, `resume`, `badge` and
  `preview` open it too.

## Queue panel

### Running

```text
+---------------------------------------------+
| running  🍿1/2 🎮1/1 · 🔮700  ‖     □  × |
+---------------------------------------------+
```

```text
+---------------------------------------------+
| running  🍿1/2 🎮1/1 · 🔮700  ‖     –  × |
| 🎮 18% · werewolf · ~4m                     |
| 🍿 62% · trailer · <1m                      |
| 🔒 signups in <1m                           |
| [ 0/9 · ~7m ]                               |
+---------------------------------------------+
```

The expanded panel shows one row per occupied slot. Game rows appear before
video rows. The progress count covers only this run.

### Other header states

| State | Header text | Header icon | Body buttons |
| --- | --- | --- | --- |
| Preview while stopped | `stopped` | none | none |
| First scan | `scanning…` | pause | none |
| Empty queue | `no quests  checking again` | pause | none |
| Last scan failed | `retrying  🍿0/2 🎮0/1` | pause | none |
| Paused | `paused  🔮700 left` | resume | `stop` |
| All done | `completed` | none | none |
| Ended with failures | `queue ended  1 failed` | none | none |

`/orion preview` opens the panel for 15 seconds. It does not scan or send
progress. Pause releases local sessions and preserves the queue and the run
count. `stop` clears the queue. The next run counts from zero.

Automatic reward claiming is one attempt per quest. A CAPTCHA or claim error
does not keep the queue scanning. Full failure notes remain in `/orion status`.

## Badge panel

These states apply to a `badge` run. The panel has no rows.

| State | Header text | Header icon | Body |
| --- | --- | --- | --- |
| Loading the token and catalog | `badge · loading` | pause | progress bar |
| Running | `badge · running` | pause | `[ 50/500 · ~17s ]` |
| Paused | `badge · paused` | resume | `[ 50/500 ]`, `stop` |
| Failed batch | `badge · failed  50 failed` | none | advice, `[ 50/500 · 50 failed ]` |
| Completed | `badge · completed` | none | `[ 500/500 ]` |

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

The status command uses full quest names. The panel uses short rows because
the host controls the available width.
