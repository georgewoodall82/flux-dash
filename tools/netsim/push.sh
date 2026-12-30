#!/usr/bin/env bash
# Runs Flux's downloader through a network like the console's to servers that
# keep sending however much is lost, which is what the Archive's do. It is
# private to this script and needs no root.
#
# Usage: tools/netsim/push.sh <connections> <at most> <silence in seconds>
#
# Environment: BUFFER=65536 (the port's, in bytes), TRIP=110 (round trip, ms),
# and WAIT, LOSS, RATE, ORDER, EVERY, OUT and the rest as in push.rs. TEST is a
# test program built already, to try an older downloader.
set -eu
here=$(cd -- "$(dirname -- "$0")" && pwd)
work=${NETSIM_WORK:-}
if [ -z "$work" ]; then
    work=$(mktemp -d)
    trap 'rm -rf -- "$work"' EXIT
    rustc -O --edition 2021 -o "$work/push" "$here/push.rs"
    if [ -n "${TEST:-}" ]; then
        echo "$TEST" >"$work/test"
    else
        (cd "$here/../.." && cargo test -p flux-core --release --no-run 2>&1) | sed -n 's/.*(\(target.*\))$/\1/p' | head -1 >"$work/test"
    fi
    NETSIM_WORK=$work unshare -Urn "$0" "$@"
    exit
fi
"$work/push" "${BUFFER:-65536}" "${TRIP:-110}" & push=$!
trap 'kill $push 2>/dev/null || true' EXIT
sleep 0.3
ip link set lo up
ip addr add 10.9.0.2/24 dev tb; ip link set tb up txqueuelen 5000
sysctl -qw net.ipv4.tcp_sack=0 net.ipv4.tcp_rmem="4096 131072 131072"
export FLUX_NET_URLS=http://10.9.0.1/f,http://10.9.0.3/f FLUX_NET_CONNECTIONS=$1 FLUX_NET_MOST=$2 FLUX_NET_SILENCE=$3
"$(cd "$here/../.." && realpath "$(cat "$work/test")")" through_a_network --ignored --nocapture 2>&1 | grep -E 'connections:|archive:'
