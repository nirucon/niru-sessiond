# Session integration

`niruwm-session-sessiond.patch` is the change `session/niruwm-session` in the
NIRUWM repository needs (made against NIRUWM 0.42.2):

- When `niru-sessiond` is installed (and `START_SESSIOND` is not `0` in
  `session.conf`), the session starts it where it started the session daemon,
  and no longer starts `niruclipboard daemon`, `nirugestured daemon`, `niruidle`
  and `niructl session` itself. `START_IDLE=0`, `START_GESTURES=0` (or no
  `libinput`) and `START_SLEEP_LOCK=0` become `--without idle`,
  `--without gestures` and `--no-sleep-lock`.
- When it is not installed, or it does not answer `niru-sessiond status` while
  its process has ended, the separate programs start as before (the status is
  logged).
- `niructl restart-wm`: `niru-sessiond` is a tracked, replaceable helper. It is
  replaced when its program changed (not while the screen is locked or the
  screensaver is up, like `niruidle`), started again when it is missing, and
  stopped at logout.

Tests, run on othala with the patch applied to a copy of the session folder:

- `restart-in-place-sessiond.sh`: NIRUWM's `tests/restart-in-place.sh` with
  `niru-sessiond` installed in both generations (replaced when changed, started
  again when killed, one host, no separate helpers, nothing left after logout).
- `restart-in-place-broken-sessiond.sh`: the same test with a `niru-sessiond`
  that cannot start: every original check holds (the fallback).
- NIRUWM's own `tests/restart-in-place.sh` without `niru-sessiond`: unchanged.

Usage: `sh restart-in-place-sessiond.sh BINDIR NIRUBAR [ROUNDS]` from a copy of
NIRUWM's `tests/` folder (it needs `pgroup.sh` and `../session/niruwm-session`),
with `niru-sessiond` in BINDIR.
