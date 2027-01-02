#!/usr/bin/env bash
# line.sh PROGRAM LABEL: much data both ways over one line. DELAY JITTER RATE QUEUE_MS in LINES_.
set -uo pipefail
path=$(realpath "$1"); label=$2; logs=$(mktemp -d)
at() { ip netns exec "line-$1" "${@:2}"; }
clean() { for o in c s; do ip netns pids line-$o 2>/dev/null | xargs -r kill 2>/dev/null; ip netns del line-$o 2>/dev/null; done; }
trap clean EXIT
while read -r delay jitter rate queue; do
  clean
  ip netns add line-c; ip netns add line-s
  ip link add out netns line-c type veth peer name out netns line-s
  limit=$((rate * (delay + jitter + queue) * 1000 / 9900))
  n=1; for o in c s; do at $o ip link set lo up; at $o ip addr add 10.8.1.$n/24 dev out; at $o ip link set out up; at $o ethtool -K out tso off gso off gro off >/dev/null 2>&1; n=2
    at $o tc qdisc add dev out root netem delay ${delay}ms $([ $jitter = 0 ] || echo ${jitter}ms) rate ${rate}mbit limit $limit; done
  what="LINE $label $delay±$jitter/$rate/q$queue"
  if [ $label = cubic ] || [ $label = bbr ]; then
    at s iperf3 -s -1 >/dev/null & sleep 0.3
    (sleep 6; at c ping -q -i 0.02 -c 550 10.8.1.2 > "$logs/p") &
    at c iperf3 -c 10.8.1.2 -t $SECS -O 5 -C $label -f m --bidir > "$logs/c" 2>&1
    sleep 0.5
    echo "$what there $(awk '/TX-C.*receiver/ {print $(NF-2)}' "$logs/c") back $(awk '/RX-C.*receiver/ {print $(NF-2)}' "$logs/c") ping min/avg/max $(sed -n 's/.*= \([0-9./]*\) ms.*/\1/p' "$logs/p")"
  else
    BOTH=1 at s "$path" server 10.8.1.2:7000 > "$logs/s" 2>&1 & sleep 0.5
    at c timeout 40 "$path" client 10.8.1.2:7000 "$(sed -n 's/^key //p' "$logs/s")" $SECS > "$logs/c" 2>&1
    echo "$what $(awk '$1+0>5 {n++; a+=$2; b+=$12; p+=$9; w+=$10; if ($10+0>m) m=$10} END {printf "there %.1f back %.1f ping p50 %.0f worst/s %.0f worst %.0f", a/n, b/n, p/n, w/n, m}' "$logs/c") $(grep -v '^[0-9s]' "$logs/c" | head -2)"
  fi
done <<<"$LINES_"
