#!/usr/bin/env bash
# line.sh PROGRAM LABEL: one line with a delay that changes. DELAY JITTER RATE in LINES.
set -uo pipefail
path=$(realpath "$1"); label=$2; logs=$(mktemp -d)
at() { ip netns exec "line-$1" "${@:2}"; }
clean() { for o in c s; do ip netns pids line-$o 2>/dev/null | xargs -r kill 2>/dev/null; ip netns del line-$o 2>/dev/null; done; }
trap clean EXIT
while read -r delay jitter rate; do
  clean
  ip netns add line-c; ip netns add line-s
  ip link add out netns line-c type veth peer name out netns line-s
  n=1; for o in c s; do at $o ip link set lo up; at $o ip addr add 10.8.1.$n/24 dev out; at $o ip link set out up; at $o ethtool -K out tso off gso off gro off >/dev/null 2>&1; n=2
    at $o tc qdisc add dev out root netem delay ${delay}ms ${jitter}ms rate ${rate}mbit limit 200 ${LOSS:+loss $LOSS%}; done
  if [ $label = cubic ] || [ $label = bbr ]; then
    at s iperf3 -s -1 >/dev/null & sleep 0.3
    echo "LINE $label $delay±$jitter/$rate $(at c iperf3 -c 10.8.1.2 -t ${SECS:-15} -C $label -f m | awk '/sec/ && !/sender|receiver/ && $3+0<1e6 {printf "%s ", $7}')"
  else
    at s "$path" server 10.8.1.2:7000 > "$logs/s" 2>&1 & sleep 0.5
    at c timeout 30 "$path" client 10.8.1.2:7000 "$(sed -n 's/^key //p' "$logs/s")" ${SECS:-15} > "$logs/c" 2>&1
    echo "LINE $label $delay±$jitter/$rate $(awk '$1+0>0 {printf "%s/%s ", $2, $9}' "$logs/c")"
  fi
done <<<"$LINES_"
