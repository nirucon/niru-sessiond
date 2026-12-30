# Changelog

## 0.1.5 (2026-12-30)

- Built from NIRUWM 0.58.1's embed packages (was 0.58.0). Studio mode
  forces the PipeWire buffer and rate again when PipeWire restarts, and
  the xrun watch follows the new PipeWire process.

## 0.1.4 (2026-12-30)

- Built from NIRUWM 0.58.0's embed packages (was 0.57.0). Studio mode's
  xrun watch leaves out xruns within `[studio] xrun_grace_seconds`
  (default 10) of the watch starting or of a driver changing its buffer
  or rate, so the quantum switch no longer shows a warning; `nirudaw`
  (NIRUDAW) is in the default `daw_classes`.

## 0.1.3 (2026-12-30)

- Built from NIRUWM 0.57.0's embed packages (was 0.53.0). The idle task
  publishes who keeps the screen awake (`_NIRUIDLE_HOLDERS`, NIRUBAR's
  `awake` module) and answers `niructl idle ignore`; a locked screen always
  goes dark, also while a program holds a wake lock (0.56). The session
  task has the new `studio` part: on battery one notice asking for the
  charger, `performance` once it is plugged in, and the xrun watch whose
  warning NIRUBAR's `xruns` module shows. It also brings the other session
  daemon and idle changes of NIRUWM 0.54 to 0.57.

## 0.1.2 (2026-12-19)

- Built from NIRUWM 0.53.0's embed packages (was 0.44.0). The session task
  keeps a laptop on the balanced power profile on battery until the charge
  drops below `[battery] power_saver_below_percent` (default 30), then
  power-saver; before, power-saver for the whole battery capped an AMD
  Strix Point laptop at 2 GHz and the desktop lagged. It also brings the
  session daemon changes of NIRUWM 0.45 to 0.53.

## 0.1.1 (2026-12-10)

- Built from NIRUWM 0.44.0's embed packages. The session task reaps the
  compositor it starts again on AC and stops on battery, so no
  `[picom] <defunct>` stays under NIRU-SESSIOND (found on niruxwork); the
  frugal mode message says truthfully what it does; `[battery]
  frugal_compositor = false` keeps the compositor on battery.

## 0.1.0 (2026-12-09)

First version, for NIRUX 0.15.0.

- One process for four NIRUX session helpers: the session daemon
  (`niructl session`), the idle ladder (NIRUIDLE), the clipboard history and
  the touchpad gestures. Each runs as a task on its own thread with the same
  code as the separate program (the `niruwm/embed` library packages).
- A panic or a failure in one task is caught on its thread; that task starts
  again after 1 s, doubling to 60 s, and is left stopped after five failures in
  ten minutes. The other tasks are not affected.
- A single event loop: `poll` on the control socket, the task pipe and the X
  connection, with a timeout only while a restart is due. It ends with the X
  session.
- `niru-sessiond status [--json]`, `restart TASK`, `tasks`, `--version`.
- `--only`, `--without`, `--no-sleep-lock` and `--session-parts` choose what
  runs; one host per display.
- Measured on othala (private Xvfb, 10 minutes idle, the same helpers both
  ways): 4 processes become 1, RSS 13.0 MB becomes 4.9 MB, PSS 6.0 MB becomes
  2.9 MB; idle wakeups are the same (0.10 per second, all from the idle
  ladder's own timer).
