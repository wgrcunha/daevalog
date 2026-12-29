#!/usr/bin/env bash
# Records the game's traffic during a fight next to the running meter, which it leaves alone.
# Usage: scripts/record-fight.sh [output folder]
set -euo pipefail
umask 077

repo=$(cd "$(dirname "$0")/.." && pwd)
daemon=$(realpath "${AION2_METERD:-$repo/target/release/aion2-meterd}")
out=${1:-${XDG_DATA_HOME:-$HOME/.local/share}/aion2-captures}
limit=${AION2_RECORD_LIMIT:-30m}

if [[ ! -x $daemon ]]; then
    echo "No daemon at $daemon. Build it with: cargo build --release --locked -p aion2-meterd" >&2
    exit 1
fi
if [[ $(PATH=$PATH:/usr/sbin:/sbin getcap "$daemon") != *cap_net_raw* ]]; then
    echo "This build can't capture yet. Allow it with: sudo setcap cap_net_raw,cap_net_admin=eip '$daemon'" >&2
    exit 1
fi

mkdir -p "$out"
chmod 700 "$out"
file=$out/fight-$(date +%Y%m%d-%H%M%S).pcap
work=$(mktemp -d "${XDG_RUNTIME_DIR:-/tmp}/aion2-record.XXXXXX")
trap 'rm -rf "$work"' EXIT
trap : INT

echo "Recording the game's traffic. Press Ctrl+C when the fight is over (stops by itself after $limit)."
status=0
XDG_DATA_HOME=$work timeout --foreground "$limit" \
    "$daemon" --record "$file" --socket "$work/meter.sock" || status=$?
trap - INT

if [[ ! -s $file ]]; then
    echo "Nothing was recorded (exit code $status)." >&2
    exit 1
fi
echo "Saved $file ($(du -h "$file" | cut -f1)). It has your IP address, chat and players' names: keep it to yourself."
