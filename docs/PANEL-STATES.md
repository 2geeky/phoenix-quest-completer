# Phoenix panel states

This document defines the visible states of the Phoenix Quest panel. The host
places the card beside the Discord account controls. The examples show the
content and button order. The host controls the final width and clipping.

## Queue panel

### Stopped preview

`/orion preview` opens the panel for 15 seconds. It does not scan or send
progress.

```text
+--------------------------------------+
| Stopped                              |
|                                      |
| [Details]                    [Close] |
+--------------------------------------+
```

### Initial scan

The engine is active and the first scan has not produced queue rows yet.

```text
+--------------------------------------+
| Scanning...                          |
|                                      |
| [Details]                     [Pause]|
+--------------------------------------+
```

### Running, compact

The compact view keeps the title short. It can include the signup cooldown.
The progress bar shows completion and the estimated time for the slower lane.

```text
+--------------------------------------+
| Running · Signups in 00:43            |
|                                      |
| [ 2/6 completed ]       [~7m]         |
| [Details]                     [Pause] |
+--------------------------------------+
```

### Running, expanded

`Details` shows one row per occupied slot. Game rows appear before video rows.
The slot counters show held slots and lane limits.

```text
+--------------------------------------+
| Running · popcorn 1/2 · game 1/1      |
|                                      |
| game  18% · Werewolf · ~4m            |
| popcorn 62% · Trailer                 |
|                                      |
| [Less]                       [Pause]  |
+--------------------------------------+
```

### Scan failed

The last scan failed. Existing work can remain visible while Phoenix waits for
the next scan.

```text
+--------------------------------------+
| Scan failed · Retry pending           |
| game  18% · Werewolf · ~4m            |
|                                      |
| [Details]                     [Pause] |
+--------------------------------------+
```

### Paused, compact

Pause releases local sessions and preserves the queue. Timers stay hidden.

```text
+--------------------------------------+
| Paused                               |
|                                      |
| [Details]                  [Stop] [Resume] |
+--------------------------------------+
```

### Paused, expanded

Expanded pause view keeps the last progress rows. `Stop` clears the queue.
`Resume` continues the same run and shifts task clocks by the paused time.

```text
+--------------------------------------+
| Paused                               |
| game  18% · Werewolf                  |
| popcorn 62% · Trailer                 |
|                                      |
| [Less]              [Stop] [Resume]   |
+--------------------------------------+
```

### Completed queue

Phoenix reaches this state after a settled scan confirms that no work remains.
Automatic reward claiming is one attempt per quest. A CAPTCHA or claim error
does not keep the queue scanning.

```text
+--------------------------------------+
| Completed                            |
|                                      |
| [Details]                    [Close]  |
+--------------------------------------+
```

### Queue ended with task failures

The queue can finish with failed tasks. The progress start label keeps the
failure count. Full failure notes remain in `/orion status`.

```text
+--------------------------------------+
| Queue ended                          |
|                                      |
| [ 2/6 completed · 1 failed ]          |
| [Details]                    [Close]  |
+--------------------------------------+
```

## Variety panel

`/orion variety` starts at `0/101` and uses Discord's detectable-games catalog.
Each fresh run selects distinct titles and opens up to the configured number of local sessions.
Each slot waits between titles. `/orion variety` with `quest: resume` keeps the saved
account progress and selects only the remaining distinct titles.

### Loading the catalog

```text
+--------------------------------------+
| variety · loading                   |
|                                      |
| [Settings]                   [Pause] |
| [ 0/101 ]                 [ETA: --]  |
+--------------------------------------+
```

### Running a title

```text
+--------------------------------------+
| variety · running                   |
| 🎮 Werewolf · ⌛ 60s                 |
|                                      |
| [ 37/101 ]                [~1h 03m]  |
| [Settings]                   [Pause] |
+--------------------------------------+
```

The current game row includes its remaining active seconds. `Settings` opens
the plugin settings page.

During the inter-game wait, the current game row changes to an hourglass
countdown. The configured wait is included in ETA.

```text
+--------------------------------------+
| variety · running                   |
| ⌛ Waiting · 20s                     |
|                                      |
| [ 37/101 ]                [~1h 03m]  |
| [Settings]                   [Pause] |
+--------------------------------------+
```

### Variety completed

```text
+--------------------------------------+
| variety · completed                 |
|                                      |
|                                      |
| [ 101/101 ]                   [<1m] |
| [Settings]                   [Close] |
+--------------------------------------+
```

If one or more local session starts fail, the panel keeps the run terminal and
adds the count:

```text
+--------------------------------------+
| variety · completed                 |
|                                      |
|                                      |
| [ 101/101 · 2 failed ]         [<1m] |
| [Settings]                   [Close] |
+--------------------------------------+
```

### Variety paused

Pause closes the local game sessions and stores their remaining active
seconds. Resume continues the same games. Wall-clock time during the pause does
not reduce the remaining time or the total ETA.

```text
+--------------------------------------+
| variety · paused                    |
| 🎮 Werewolf                          |
|                                      |
| [ 37/101 ]                           |
| [Settings]            [Stop] [Resume]|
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
