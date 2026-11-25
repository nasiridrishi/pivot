#!/bin/sh
# Proves that traffic uses the phone when no other link is up.
#
# Run `tether connect` first and unplug the Ethernet cable when asked. Wi-Fi is switched off
# for the test and back on at the end. A separate timer restores it even if this script dies.

set -u
WIFI=en1
WIRED=en0
LOG=${1:?usage: prove_without_wifi.sh LOGFILE}
RESTORE_AFTER=120

say() { echo "$*" | tee -a "$LOG"; }
run() { say "\$ $*"; "$@" >>"$LOG" 2>&1; say "exit $?"; }
wifi_on() { networksetup -setairportpower "$WIFI" on; }

: >"$LOG"
networksetup -getairportpower "$WIFI" | grep -q ': On' || { say "Wi-Fi is already off; not starting"; exit 1; }
FETH=$(ifconfig -l | tr ' ' '\n' | grep '^feth' | while read -r i; do ipconfig getifaddr "$i" >/dev/null && echo "$i"; done | head -1)
[ -n "$FETH" ] || { say "no feth interface has an address; run tether connect first"; exit 1; }
GATEWAY=$(ipconfig getoption "$FETH" router)

say "using $FETH, gateway $GATEWAY. Unplug the Ethernet cable within 60 s."
n=0
while ifconfig "$WIRED" | grep -q 'status: active'; do
    n=$((n + 1)); [ "$n" -gt 60 ] && { say "cable still connected; nothing was changed"; exit 1; }
    sleep 1
done

nohup sh -c "sleep $RESTORE_AFTER; networksetup -setairportpower $WIFI on" >/dev/null 2>&1 &
TIMER=$!
trap 'wifi_on; kill "$TIMER" 2>/dev/null' EXIT
trap 'exit 1' INT TERM HUP
networksetup -setairportpower "$WIFI" off
sleep 10

run route -n get default
run scutil --nwi
run ipconfig getpacket "$FETH"
run ping -c 5 "$GATEWAY"
run ping -c 5 1.1.1.1
run curl -4sS --max-time 20 https://api.ipify.org
say ""
OWNER=$(route -n get default | awk '/interface:/{print $2}')
if [ "$OWNER" = "$FETH" ]; then say "PASS: default route is $FETH"; else say "FAIL: default route is $OWNER"; fi
