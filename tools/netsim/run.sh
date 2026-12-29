#!/usr/bin/env bash
# Runs Flux's downloader for 40 s through a network like the console's: a
# 100 Mbit port with a small buffer, 145 ms from two servers, 64 KB windows and
# no SACK. It is private to this script and needs no root.
#
# Usage: tools/netsim/run.sh <connections> <at most> <silence in seconds>
#
# Environment:
#   LOSS=0.01        the share of packets lost
#   EVERY=12 OUT=3   the way goes dead for OUT seconds in every EVERY
#   SLOW=1           the second server is hopelessly slow
set -eu
here=$(cd -- "$(dirname -- "$0")" && pwd)
work=${NETSIM_WORK:-}
if [ -z "$work" ]; then
    work=$(mktemp -d)
    trap 'rm -rf -- "$work"' EXIT
    rustc -O --edition 2021 -o "$work/link" "$here/link.rs"
    rustc -O --edition 2021 -o "$work/serve" "$here/serve.rs"
    (cd "$here/../.." && cargo test -p flux-core --no-run 2>&1) | sed -n 's/.*(\(target.*\))$/\1/p' | head -1 >"$work/test"
    NETSIM_WORK=$work unshare -Urn "$0" "$@"
    exit
fi
unshare -n sleep 300 & far=$!
sleep 0.3
"$work/link" $far 65536 145 & link=$!
sleep 0.3
there="nsenter -t $far -n"
ip link set lo up
ip addr add 10.9.0.2/24 dev tb; ip link set tb up txqueuelen 5000
$there ip addr add 10.9.0.1/24 dev ta; $there ip addr add 10.9.0.3/24 dev ta; $there ip link set ta up txqueuelen 5000
sysctl -qw net.ipv4.tcp_sack=0 net.ipv4.tcp_rmem="4096 131072 131072"
$there sysctl -qw net.ipv4.tcp_sack=0 net.ipv4.tcp_wmem="4096 262144 4194304"
$there "$work/serve" 8000000000 & serve=$!
trap 'kill $serve $link $far 2>/dev/null || true' EXIT
sleep 0.3
export FLUX_NET_URLS=http://10.9.0.1/f,http://10.9.0.3/f FLUX_NET_CONNECTIONS=$1 FLUX_NET_MOST=$2 FLUX_NET_SILENCE=$3
"$here/../../$(cat "$work/test")" through_a_network --ignored --nocapture 2>&1 | grep -E 'connections:|archive:'
