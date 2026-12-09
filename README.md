# NIRU-SESSIOND

One process for the NIRUX session helpers.

**Status: alpha** · Part of the [NIRUX](https://github.com/nirucon/nirux) suite · [MIT License](LICENSE)

## About

A NIRUX session used to start four small helper programs next to the window
manager: the session daemon (`niructl session`: night light, power profile,
display profiles, places, frugal mode and the lock before suspend), the idle
ladder NIRUIDLE (screensaver, lock, display off, `org.freedesktop.ScreenSaver`),
the clipboard history (`niruclipboard daemon`) and the touchpad gesture bridge
(`nirugestured daemon`). NIRU-SESSIOND runs all four as tasks of one process.

Each task is the helper's own code: the NIRUWM repository builds the helpers as
libraries as well as programs (`niruwm/embed`), and NIRU-SESSIOND calls the same
daemon function the program's `main` calls. Behaviour does not change; the
session has three processes fewer and uses less memory.

## How it works

- **One thread per task.** A task that panics is caught on its thread
  (`catch_unwind`); a task that ends with an error status is treated the same
  way. Only that task stops. It is started again after 1 second, then 2, 4 and
  so on up to 60 seconds; after five failures within ten minutes it is left
  stopped and `status` says so. A task that ends with status 0 (for example the
  session daemon when one already runs for the display) is not restarted.
- **A single event loop** on the main thread sleeps in `poll` on the control
  socket, a pipe the task threads write to when they end, and its own X
  connection. It has a timeout only while a restart is due, so an idle host
  never wakes up. When the X server goes away the host ends.
- **One host per display**, held with a lock in `$XDG_RUNTIME_DIR/niru-sessiond/`.
  The control socket is next to it.
- **No shared X connection.** Every task keeps its own, as the programs did:
  the idle ladder, the clipboard and the session daemon each wait for their own
  events on it, and sharing one would need a dispatcher inside the helpers. An
  idle X connection costs no wakeups.

## Usage

```sh
niru-sessiond                  # run every task (what the session does)
niru-sessiond status           # each task: running, restarting, failed, stopped or off
niru-sessiond status --json    # the same for scripts
niru-sessiond restart TASK     # start a task again that failed or stopped
niru-sessiond tasks            # the tasks and what they do
niru-sessiond --version
```

Options for `run`: `--only TASKS`, `--without TASKS` (comma-separated: session,
idle, clipboard, gestures), `--no-sleep-lock`, and `--session-parts PARTS` (the
session daemon's parts, as `niructl session --only`).

`niruwm-session` starts it when it is installed (and falls back to the separate
programs when it is missing, turned off with `START_SESSIOND=0` in
`~/.config/niruwm/session.conf`, or does not start); `niructl restart-wm`
replaces it when its program changed. The change to `niruwm-session` is in
[integration/](integration/).

## What stays separate, and why

| Program | Why it is not a task |
|---|---|
| NIRULOCK, NIRUWM, NIRUBAR | Security and robustness boundaries: the lock screen, the window manager and the bars never share a process with anything else. |
| NIRUNOTIFY | Its daemon starts detached worker threads (D-Bus router on zbus, uevent and network listeners, sounds, the control socket) with no way to stop them. After a crash, a restart inside the host would find `org.freedesktop.Notifications` still owned by the old connection and would play device and network sounds twice. It can become a task once it has a shutdown path. |
| NIRUSHARE, NIRULINK | They listen on the network (Tailscale). A network service stays in its own process, away from the idle ladder and the lock before suspend. |
| NIRUDICTATE | A NIRUX extra with a large speech model; it starts itself (`nirudictate autostart`) when it is installed and enabled. |
| `nirux-core keyboard watch` | Part of the NIRUX update core (built with `panic = "abort"`), started by the theme hook, and replaces itself when NIRUX is updated. |
| picom, the Polkit agent, Dunst | Not NIRUX programs. |

## Build and test

```sh
cargo build --release
cargo test
```

`tests/gate.sh` runs the same helpers as separate programs and inside
NIRU-SESSIOND on a private Xvfb and session bus, measures memory and idle
wakeups, and checks notifications, clipboard history, night light (applied and
reloaded live), the idle ladder (screensaver, then lock) and, with a task list
as the last argument, that a forced panic (`NIRU_SESSIOND_TEST_PANIC`) in those
tasks leaves the others running. `tests/helper-tests.sh` runs NIRUWM's own
end-to-end tests of the helpers with every helper started through NIRU-SESSIOND.
Neither touches `DISPLAY :0` or the real home folder.

## License

MIT
