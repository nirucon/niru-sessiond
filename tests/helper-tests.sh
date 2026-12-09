#!/bin/sh
# Run NIRUWM's own end-to-end tests of the session helpers with the helpers
# running inside NIRU-SESSIOND: a shim directory holds stand-ins named
# niruidle, niruclipboard, nirugestured and niructl that start the matching
# task (`niruidle` -> `niru-sessiond run --only idle`, `niructl session ...`
# -> `niru-sessiond run --only session ...`) and pass every other command
# to the real program.
#
# Usage: tests/helper-tests.sh NIRUWM_SRC NIRUWM_RELEASE_DIR SESSIOND [separate]
#   With "separate" the same tests run against the real programs.
# Displays 976-979 (p9e range).
set -u
SRC=$1 REL=$(CDPATH='' cd -- "$2" && pwd) SD=$3 MODE=${4:-sessiond}
T=$(mktemp -d "${TMPDIR:-/tmp}/p9e-helper-tests.XXXXXX")
trap 'rm -rf "$T"' EXIT
B="$T/bin"
mkdir -p "$B"
for b in niruwm niructl niruidle niruclipboard nirugestured; do cp "$REL/$b" "$B/$b.real"; done
if [ "$MODE" = separate ]; then
  for b in niruwm niructl niruidle niruclipboard nirugestured; do cp "$REL/$b" "$B/$b"; done
else
  cp "$SD" "$B/niru-sessiond"
  cp "$REL/niruwm" "$B/niruwm"
  cat > "$B/niruidle" <<SH
#!/bin/sh
[ \$# -eq 0 ] && NIRU_SESSIOND_NAME=idle exec "$B/niru-sessiond" run --only idle
exec "$B/niruidle.real" "\$@"
SH
  cat > "$B/niruclipboard" <<SH
#!/bin/sh
[ "\${1:-daemon}" = daemon ] && [ \$# -le 1 ] && NIRU_SESSIOND_NAME=clipboard exec "$B/niru-sessiond" run --only clipboard
exec "$B/niruclipboard.real" "\$@"
SH
  cat > "$B/nirugestured" <<SH
#!/bin/sh
[ "\${1:-daemon}" = daemon ] && [ \$# -le 1 ] && NIRU_SESSIOND_NAME=gestures exec "$B/niru-sessiond" run --only gestures
exec "$B/nirugestured.real" "\$@"
SH
  cat > "$B/niructl" <<SH
#!/bin/sh
if [ "\${1:-}" = session ] && [ "\${2:-run}" != status ]; then
  shift
  [ "\${1:-}" = run ] && shift
  parts=""; nsl=""
  while [ \$# -gt 0 ]; do
    case "\$1" in
      --no-sleep-lock) nsl=--no-sleep-lock ;;
      --only) parts=\$2; shift ;;
    esac
    shift
  done
  set -- run --only session \$nsl
  [ -n "\$parts" ] && set -- "\$@" --session-parts "\$parts"
  NIRU_SESSIOND_NAME=session exec "$B/niru-sessiond" "\$@"
fi
exec "$B/niructl.real" "\$@"
SH
fi
chmod 755 "$B"/*
r=0
run_test() { # NAME COMMAND...
  name=$1; shift
  echo "== $name ($MODE)"
  if "$@" > "$T/$name.out" 2>&1; then echo "PASS $name"; tail -3 "$T/$name.out" | sed 's/^/   /'
  else echo "FAIL $name"; tail -40 "$T/$name.out" | sed 's/^/   /'; r=1; fi
}
run_test xvfb env XVFB_DISPLAY=:976 sh "$SRC/tests/xvfb.sh" "$B"
run_test frugal env FRUGAL_TEST_DISPLAY=:977 sh "$SRC/tests/frugal.sh" "$B/niructl"
run_test sleep-lock sh "$SRC/tests/sleep-lock.sh" "$B/niructl"
run_test idle-proximity env IDLE_TEST_DISPLAY=:978 sh "$SRC/tests/idle-proximity.sh" "$B"
run_test idle-app-inhibit env IDLE_TEST_DISPLAY=:979 sh "$SRC/tests/idle-app-inhibit.sh" "$B"
exit $r
