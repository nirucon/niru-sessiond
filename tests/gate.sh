#!/bin/bash
# The NIRU-SESSIOND gate: the same session helpers run as separate programs
# and inside NIRU-SESSIOND, on a private Xvfb and a private session bus,
# with the same configuration. Measures their memory and idle wakeups, then
# checks behaviour end to end: notifications, clipboard history, night light
# (applied and reloaded live) and the idle ladder (screensaver, then lock).
#
# Usage: tests/gate.sh MODE DISPLAY SECONDS BINDIR SESSIOND NIRUNOTIFY [PANIC]
#   MODE       separate | sessiond
#   DISPLAY    display number for Xvfb (p9e: 970-999)
#   SECONDS    length of the idle measurement
#   BINDIR     NIRUWM release directory (niruidle, niruclipboard,
#              nirugestured, niructl)
#   SESSIOND   the niru-sessiond binary
#   NIRUNOTIFY the nirunotify binary (a separate program in both modes)
#   PANIC      sessiond only: tasks that panic at their first start
#              (NIRU_SESSIOND_TEST_PANIC); the gate then also checks that
#              they came back and that the other tasks never stopped.
#
# Prints KEY=VALUE result lines and "PASS"/"FAIL ..." lines. Never touches
# DISPLAY :0 or the real HOME.
set -u
MODE=$1 N=$2 DUR=$3 BIN=$4 SD=$5 NOTIFY=$6 PANIC=${7:-}
case "$MODE" in separate|sessiond) ;; *) echo "MODE must be separate or sessiond"; exit 2 ;; esac
D=":$N"
[ -e "/tmp/.X11-unix/X$N" ] && { echo "display $D is in use"; exit 2; }

T=$(mktemp -d "${TMPDIR:-/tmp}/p9e-gate-$MODE.XXXXXX")
H="$T/home"
mkdir -p "$H/.config/niruwm" "$H/.config/niruui" "$H/.local/state" "$T/bin" "$T/run"
chmod 700 "$T/run"
EV="$T/events"
: > "$EV"
FAILS=0
fail() { echo "FAIL $*"; FAILS=$((FAILS + 1)); }
ok() { echo "OK   $*"; }

cat > "$T/bin/niruscreensaver" <<EOF
#!/bin/sh
echo \$\$ >> "$T/standins"
echo "saver \$(date +%s)" >> "$EV"
exec sleep 100000
EOF
cat > "$T/bin/nirulock" <<EOF
#!/bin/sh
echo \$\$ >> "$T/standins"
echo "lock \$(date +%s)" >> "$EV"
exec sleep 100000
EOF
for b in niruidle niruclipboard nirugestured niructl; do cp "$BIN/$b" "$T/bin/"; done
cp "$NOTIFY" "$T/bin/nirunotify"
cp "$SD" "$T/bin/niru-sessiond"
chmod 755 "$T/bin"/*

CONFIG="$H/.config/niruwm/config.toml"
write_config() { # SCREENSAVER_MINUTES NIGHT_K
  cat > "$CONFIG.new" <<EOF
[idle]
screensaver_timeout = $1
lock_after_screensaver = 1
dpms_off_after_lock = 0
honor_app_inhibit = true

[nightlight]
latitude = 59.33
longitude = 18.07
mode = "fixed"
temperature = $2
on = "12:00"
off = "12:00"
EOF
  mv "$CONFIG.new" "$CONFIG"
}
write_config 60 3000

PIDS=""
XVFB=""
BUSPID=""
cleanup() {
  for p in $PIDS; do kill "$p" 2>/dev/null; done
  [ -f "$T/standins" ] && kill $(cat "$T/standins") 2>/dev/null
  [ -n "$BUSPID" ] && kill "$BUSPID" 2>/dev/null
  [ -n "$XVFB" ] && kill "$XVFB" 2>/dev/null
  sleep 0.5
  mkdir -p "$HOME/p9e-scratch/gate-logs"
  for f in "$T"/*.log; do [ -e "$f" ] && cp "$f" "$HOME/p9e-scratch/gate-logs/$MODE-$(basename "$f")"; done
  rm -rf "$T"
}
trap cleanup EXIT INT TERM

Xvfb "$D" -screen 0 1920x1080x24 -nolisten tcp >"$T/xvfb.log" 2>&1 &
XVFB=$!
i=0
until [ -S "/tmp/.X11-unix/X$N" ]; do i=$((i + 1)); [ $i -gt 100 ] && { echo "Xvfb did not start"; exit 1; }; sleep 0.1; done

env -i HOME="$H" PATH=/usr/bin:/bin dbus-daemon --session --nofork --print-address=1 --print-pid=1 > "$T/bus.info" 2>/dev/null &
i=0
until [ "$(wc -l < "$T/bus.info")" -ge 2 ]; do i=$((i + 1)); [ $i -gt 100 ] && { echo "no bus"; exit 1; }; sleep 0.05; done
BUS=$(sed -n 1p "$T/bus.info")
BUSPID=$(sed -n 2p "$T/bus.info")

ENVV=(env -i HOME="$H" DISPLAY="$D" PATH="$T/bin:/usr/bin:/bin" XDG_RUNTIME_DIR="$T/run"
  XDG_CONFIG_HOME="$H/.config" XDG_STATE_HOME="$H/.local/state" LANG=C.UTF-8 TZ=Europe/Stockholm
  DBUS_SESSION_BUS_ADDRESS="$BUS" NIRUCTL_NO_NOTICES=1)
run() { "${ENVV[@]}" "$@"; }
spawn() { # LOG PROGRAM ARGS...
  log=$1; shift
  (exec "${ENVV[@]}" "$@" >>"$T/$log" 2>&1) &
  PIDS="$PIDS $!"
}
# Xvfb applies a gamma ramp only after one was set.
output=$(run xrandr 2>/dev/null | awk '/ connected/{print $1; exit}')
[ -n "$output" ] && run xrandr --output "$output" --gamma 1.0:1.0:1.0 >/dev/null 2>&1

spawn notify.log nirunotify
NOTIFY_PID=${PIDS##* }
# The notification daemon owns its name before anything else starts.
i=0
until run busctl --user --no-pager status org.freedesktop.Notifications >/dev/null 2>&1; do
  i=$((i + 1)); [ $i -gt 100 ] && break; sleep 0.05
done
T0=$(date +%s.%N)
if [ "$MODE" = separate ]; then
  spawn session.log niructl session --quiet --no-sleep-lock --only nightlight,display
  spawn idle.log niruidle
  spawn clipboard.log niruclipboard daemon
  spawn gestures.log nirugestured daemon
else
  if [ -n "$PANIC" ]; then
    (exec "${ENVV[@]}" NIRU_SESSIOND_TEST_PANIC="$PANIC" niru-sessiond run --no-sleep-lock \
      --session-parts nightlight,display >>"$T/sessiond.log" 2>&1) &
    PIDS="$PIDS $!"
  else
    spawn sessiond.log niru-sessiond run --no-sleep-lock --session-parts nightlight,display
  fi
fi
HELPERS=${PIDS#* $NOTIFY_PID}
# Ready: the session daemon's status and the idle ladder's root property.
i=0
until run niructl session status 2>/dev/null | grep -q running; do
  i=$((i + 1)); [ $i -gt 200 ] && break; sleep 0.02
done
T1=$(date +%s.%N)
echo "STARTUP_MS=$(awk -v a="$T0" -v b="$T1" 'BEGIN{printf "%d", (b-a)*1000}')"

sleep 15

ctx() { # PID...: context switches of every thread
  for p in "$@"; do cat /proc/"$p"/task/*/status 2>/dev/null; done |
    awk '/^(non)?voluntary_ctxt_switches/{s+=$2} END{print s+0}'
}
cpu() { # PID...: user+system clock ticks
  for p in "$@"; do awk '{print $14+$15}' /proc/"$p"/stat 2>/dev/null; done | awk '{s+=$1} END{print s+0}'
}
mem() { # FIELD FILE PID...
  f=$1; file=$2; shift 2
  for p in "$@"; do awk -v f="$f" '$1==f{print $2}' /proc/"$p"/"$file" 2>/dev/null; done | awk '{s+=$1} END{print s+0}'
}
threads() { for p in "$@"; do ls /proc/"$p"/task 2>/dev/null | wc -l; done | awk '{s+=$1} END{print s+0}'; }

# shellcheck disable=SC2086
set -- $HELPERS
per_thread() { # PID...: "comm/thread count" per thread
  for p in "$@"; do
    for t in /proc/"$p"/task/*; do
      printf '%s/%s/%s %s\n' "$(cat /proc/"$p"/comm 2>/dev/null)" "$(cat "$t"/comm 2>/dev/null)" "${t##*/}" \
        "$(awk '/^(non)?voluntary_ctxt_switches/{s+=$2} END{print s+0}' "$t"/status 2>/dev/null)"
    done
  done
}
C0=$(ctx "$@"); U0=$(cpu "$@"); N0=$(ctx "$NOTIFY_PID")
per_thread "$@" | sort > "$T/threads0"
sleep "$DUR"
C1=$(ctx "$@"); U1=$(cpu "$@"); N1=$(ctx "$NOTIFY_PID")
per_thread "$@" | sort > "$T/threads1"
join "$T/threads0" "$T/threads1" | awk '{d=$3-$2; if (d) printf "  wakeups| %-34s %d\n", $1, d}' 
echo "PROCESSES=$#"
echo "THREADS=$(threads "$@")"
echo "RSS_KB=$(mem VmRSS: status "$@")"
echo "PSS_KB=$(mem Pss: smaps_rollup "$@")"
echo "PRIVATE_KB=$(( $(mem Private_Clean: smaps_rollup "$@") + $(mem Private_Dirty: smaps_rollup "$@") ))"
echo "WAKEUPS=$((C1 - C0)) in ${DUR}s"
echo "WAKEUPS_PER_S=$(awk -v d="$DUR" -v c=$((C1 - C0)) 'BEGIN{printf "%.4f", c/d}')"
echo "CPU_TICKS=$((U1 - U0))"
echo "NOTIFY_RSS_KB=$(mem VmRSS: status "$NOTIFY_PID") NOTIFY_WAKEUPS=$((N1 - N0))"

# ── Behaviour ────────────────────────────────────────────────────────────
if [ "$MODE" = sessiond ]; then
  st=$(run niru-sessiond status)
  printf '%s\n' "$st" | sed 's/^/  status| /'
  for t in session idle clipboard gestures; do
    printf '%s\n' "$st" | grep -Eq "^  $t +running" && ok "task $t running" || fail "task $t not running"
  done
  if [ -n "$PANIC" ]; then
    grep -q "panicked: forced by NIRU_SESSIOND_TEST_PANIC" "$T/sessiond.log" && ok "forced panic caught ($PANIC)" || fail "no forced panic in the log"
    for t in session idle clipboard gestures; do
      line=$(printf '%s\n' "$st" | grep -E "^  $t ")
      case ",$PANIC," in
        *",$t,"*) printf '%s' "$line" | grep -q "restarts 1" && ok "$t came back after its panic" || fail "$t: $line" ;;
        *) printf '%s' "$line" | grep -q "restarts" && fail "$t was disturbed: $line" || ok "$t never stopped" ;;
      esac
    done
  fi
fi
run niructl session status | grep -q "session daemon: running" && ok "niructl session status: running" || fail "niructl session status: $(run niructl session status 2>&1 | head -1)"

# Notifications (NIRUNOTIFY, separate in both modes).
run notify-send -a gate "gate-note-$MODE" "body" && sleep 0.5
run nirunotify --history 2>/dev/null | grep -q "gate-note-$MODE" && ok "notification delivered" || fail "notification not in the history"

# Clipboard history.
printf 'gate-clip-%s-%s' "$MODE" "$$" | run xclip -selection clipboard -i -quiet >/dev/null 2>&1 &
XCLIP=$!
i=0
until run niruclipboard list 2>/dev/null | grep -q "gate-clip-$MODE-$$"; do
  i=$((i + 1)); [ $i -gt 50 ] && break; sleep 0.1
done
run niruclipboard list 2>/dev/null | grep -q "gate-clip-$MODE-$$" && ok "clipboard copy in the history" || fail "clipboard copy not recorded"
kill $XCLIP 2>/dev/null

# Night light: applied at start, a changed temperature applied live.
STATE="$H/.local/state/niruwm/nightlight"
shown() { cat "$STATE" 2>/dev/null || printf 'off'; }
[ "$(shown)" = 3000 ] && ok "night light 3000 K at start" || fail "night light at start: $(shown)"
write_config 60 4000
i=0
until [ "$(shown)" = 4000 ]; do i=$((i + 1)); [ $i -gt 24 ] && break; sleep 0.5; done
[ "$(shown)" = 4000 ] && ok "night light reloaded live (4000 K)" || fail "night light after edit: $(shown)"

# Idle ladder: screensaver one minute after the edit, the lock a minute later.
# Input on this private server first, so the ladder starts from zero.
run xdotool mousemove 10 10 mousemove 20 20 >/dev/null 2>&1
write_config 1 4000
i=0
until grep -q '^saver' "$EV"; do i=$((i + 1)); [ $i -gt 90 ] && break; sleep 1; done
grep -q '^saver' "$EV" && ok "screensaver started by the idle ladder" || fail "no screensaver"
i=0
until grep -q '^lock' "$EV"; do i=$((i + 1)); [ $i -gt 90 ] && break; sleep 1; done
grep -q '^lock' "$EV" && ok "locker started by the idle ladder" || fail "no lock"

# The helpers are all still there.
for p in $HELPERS $NOTIFY_PID; do kill -0 "$p" 2>/dev/null || fail "process $p ended"; done
if [ "$FAILS" = 0 ]; then echo PASS; else echo "FAILED=$FAILS"; fi
