# Phoenix panel states

This document defines the visible states of the Phoenix Quest panel. The host
places the card beside the Discord account controls. The examples show the
content and button order. The host controls the final width and clipping.

The queue panel has two sizes. The collapsed card is one row with `more`, the
status and the run controls. `more` opens the header, one row per occupied slot
and the progress bar, and `less` collapses the card again. All panel text is
lowercase.

Times use one form everywhere: `<1m`, `~4m`, `~1h 03m`.

## Queue panel

### Stopped preview

`/orion preview` opens the panel for 15 seconds. It does not scan or send
progress.

```text
+--------------------------------------+
| stopped                              |
|                              [close] |
+--------------------------------------+
```

### Scanning and empty queue

```text
+--------------------------------------+
| scanning…                            |
|                              [pause] |
+--------------------------------------+
```

```text
+--------------------------------------+
| no quests · checking again           |
|                              [pause] |
+--------------------------------------+
```

### Running

The collapsed row shows held slots, lane limits and the Orbs that are left.
Pressing the status does what `more` does. The host reserves a title line and a
subtitle line in every card, so the row sits under that empty space. A signup
cooldown or the achievement bypass hint uses the subtitle line.

```text
+--------------------------------------+
|                                      |
|                                      |
| [more] running 🍿1/2 🎮1/1 [pause] |
+--------------------------------------+
```

The expanded card shows one row per occupied slot. Game rows appear before video
rows. The progress count covers only this run.

```text
+--------------------------------------+
| running · 🍿 1/2 · 🎮 1/1 · 🔮 700    |
| 🎮 18% · werewolf · ~4m              |
| 🍿 62% · trailer · <1m               |
| 🔒 signups in <1m                    |
| [ 0/9 ]                        [~7m] |
| [less]                       [pause] |
+--------------------------------------+
```

### Retrying

The last scan failed. Phoenix waits for the next scan.

```text
+--------------------------------------+
| retrying · 🍿 0/2 · 🎮 0/1           |
| [ 2/9 ]                              |
|                              [pause] |
+--------------------------------------+
```

### Paused

Pause releases local sessions and preserves the queue and the run count. `stop`
clears the queue. The next run counts from zero.

```text
+--------------------------------------+
|                                      |
|                                      |
| [more] paused 🔮700 [stop] [resume] |
+--------------------------------------+
```

### Ended

```text
+--------------------------------------+
| completed                            |
| [ 9/9 ]                              |
|                              [close] |
+--------------------------------------+
```

```text
+--------------------------------------+
| queue ended                          |
| [ 8/9 · 1 failed ]                   |
|                              [close] |
+--------------------------------------+
```

Automatic reward claiming is one attempt per quest. A CAPTCHA or claim error
does not keep the queue scanning. Full failure notes remain in `/orion status`.

## Badge panel

These states apply to a `badge` run. The card has no rows.

```text
+--------------------------------------+
| badge · running                      |
| [ 50/500 ]                     [~17s] |
|                              [pause] |
+--------------------------------------+
```

A new run shows `badge · loading` while the token and catalog arrive.

```text
+--------------------------------------+
| badge · paused                       |
| [ 50/500 ]                           |
|                      [stop] [resume] |
+--------------------------------------+
```

A failed batch ends the run.

```text
+--------------------------------------+
| badge · failed                       |
| Check Discord connection and retry…  |
| [ 50/500 · 50 failed ]               |
|                              [close] |
+--------------------------------------+
```

```text
+--------------------------------------+
| badge · completed                    |
| [ 500/500 ]                          |
|                              [close] |
+--------------------------------------+
```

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
