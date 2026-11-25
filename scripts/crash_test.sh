#!/bin/sh
# Kills each process in turn and checks that no interface, route or file is left.
#
#   sudo scripts/crash_test.sh
#
# Needs the phone attached with USB tethering on, and no tether-helper or tetherd running.
# It creates and removes feth pairs and runs DHCP on them. It changes nothing else, and only
# interfaces that did not exist when it started count as leftovers.

set -u
[ "$(id -u)" = 0 ] || { echo "run with sudo"; exit 1; }
USER_ID=${SUDO_UID:?run with sudo from your own account}
USER_HOME=$(dscl . -read "/Users/$SUDO_USER" NFSHomeDirectory | awk '{print $2}')
BIN=$(cd "$(dirname "$0")/../target/debug" && pwd)
WORK=$(mktemp -d /tmp/andeth-crash.XXXXXX)
chmod 755 "$WORK"
RUN=/var/run/andeth
FAILED=0

pgrep -x tether-helper >/dev/null && { echo "stop tether-helper first"; exit 1; }
pgrep -x tether >/dev/null && { echo "stop tether first"; exit 1; }

feths() { ifconfig -l | tr ' ' '\n' | grep '^feth' | sort; }
feths >"$WORK/before"

leftovers() {
    feths | comm -13 "$WORK/before" - | sed 's/^/interface /'
    for i in $(feths | comm -13 "$WORK/before" -); do
        netstat -rn | grep -w "$i" | sed 's/^/route /'
    done
    [ -e "$RUN" ] && find "$RUN" -mindepth 1 | sed 's/^/file /'
}

expect_clean() {
    n=0
    while [ -n "$(leftovers)" ] && [ "$n" -lt 20 ]; do n=$((n + 1)); sleep 0.5; done
    left=$(leftovers)
    if [ -z "$left" ]; then
        echo "PASS  $1 (clean after $((n * 500)) ms)"
    else
        echo "FAIL  $1"
        echo "$left" | sed 's/^/      /'
        FAILED=1
    fi
}

start_helper() {
    "$BIN/tether-helper" --allow-uid "$USER_ID" --dhcp ipconfig >>"$WORK/helper.log" 2>&1 &
    GUARDIAN=$!
    n=0
    while [ ! -S "$RUN/helper.sock" ] && [ "$n" -lt 20 ]; do n=$((n + 1)); sleep 0.25; done
    WORKER=$(pgrep -P "$GUARDIAN")
}

start_tether() {
    : >"$WORK/tether.log"
    sudo -u "#$USER_ID" env HOME="$USER_HOME" "$BIN/tether" connect >"$WORK/tether.log" 2>&1 &
    n=0
    while ! grep -q ': address' "$WORK/tether.log" && [ "$n" -lt 100 ]; do n=$((n + 1)); sleep 0.25; done
    grep -q ': address' "$WORK/tether.log" && return 0
    echo "FAIL  no lease"
    cat "$WORK/tether.log"
    FAILED=1
    return 1
}

# "tether" is what `pgrep -x` sees, so the sudo wrapper is not matched.
stop_tether() {
    pkill "$1" -x tether
    n=0
    while pgrep -x tether >/dev/null && [ "$n" -lt 40 ]; do n=$((n + 1)); sleep 0.25; done
}

stop_helper() {
    kill -TERM "$GUARDIAN" 2>/dev/null
    wait "$GUARDIAN" 2>/dev/null
}

finish() {
    pkill -INT -x tether 2>/dev/null
    sleep 1
    [ -n "${GUARDIAN:-}" ] && stop_helper
    "$BIN/tether-helper" cleanup >>"$WORK/helper.log" 2>&1
    echo "log: $WORK/helper.log"
}
trap finish EXIT
trap 'exit 1' INT TERM HUP

start_helper; start_tether
kill -9 "$WORKER"; wait "$GUARDIAN" 2>/dev/null; stop_tether -INT
expect_clean "kill -9 worker"

start_helper; start_tether
kill -9 "$GUARDIAN"; wait "$GUARDIAN" 2>/dev/null; stop_tether -INT
expect_clean "kill -9 guardian"

start_helper; start_tether
kill -TERM "$GUARDIAN"; wait "$GUARDIAN" 2>/dev/null; stop_tether -INT
expect_clean "terminate helper"

start_helper; start_tether
stop_tether -9
sleep 2
feths | comm -13 "$WORK/before" - >"$WORK/mid"
if [ -s "$WORK/mid" ]; then echo "FAIL  kill -9 tether left:"; cat "$WORK/mid"; FAILED=1; else echo "PASS  kill -9 tether (helper stays, link gone)"; fi
start_tether && echo "PASS  reconnect after kill -9 tether"
stop_tether -INT; stop_helper
expect_clean "normal stop"

start_helper; start_tether
kill -9 "$GUARDIAN" "$WORKER"; wait "$GUARDIAN" 2>/dev/null; stop_tether -INT
sleep 2
if [ -n "$(feths | comm -13 "$WORK/before" -)" ]; then echo "note  killing both at once leaves the pair, as documented"; fi
"$BIN/tether-helper" cleanup >>"$WORK/helper.log" 2>&1
expect_clean "cleanup after both were killed"

start_helper; start_tether
kill -9 "$GUARDIAN" "$WORKER"; wait "$GUARDIAN" 2>/dev/null; stop_tether -INT
start_helper; stop_helper
expect_clean "next start sweeps after both were killed"

GUARDIAN=
[ "$FAILED" = 0 ] && echo "ALL PASS" || echo "SOME FAILED"
exit "$FAILED"
