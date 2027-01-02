#!/usr/bin/env bash
# roam.sh PATH_PROGRAM LABEL
set -uo pipefail
path=$(realpath "$1"); label=$2; logs=$(mktemp -d)
at() { ip netns exec "velark-$1" "${@:2}"; }
clean() { jobs -p | xargs -r kill 2>/dev/null; wait 2>/dev/null; for o in c r s; do ip netns pids velark-$o 2>/dev/null | xargs -r kill 2>/dev/null; ip netns del velark-$o 2>/dev/null; done; }
trap clean EXIT
start() {
  clean
  for o in c r s; do ip netns add velark-$o; at $o ip link set lo up; done
  ip link add wifi netns velark-c type veth peer name left netns velark-r
  ip link add cell netns velark-c type veth peer name tower netns velark-r
  ip link add out netns velark-s type veth peer name right netns velark-r
  for e in "c wifi 10.9.1.2" "r left 10.9.1.1" "c cell 10.9.3.2" "r tower 10.9.3.1" "r right 10.9.2.1" "s out 10.9.2.2"; do
    read -r o d a <<<"$e"; at $o ip addr add $a/24 dev $d; at $o ip link set $d up
  done
  at r sysctl -qw net.ipv4.ip_forward=1 net.ipv4.conf.all.rp_filter=1 net.ipv4.conf.tower.rp_filter=1 net.ipv4.conf.left.rp_filter=1
  at s ip route add default via 10.9.2.1
  at c ip route add default via 10.9.1.1 dev wifi metric 100
  at c tc qdisc add dev wifi root netem delay 8ms rate 50mbit limit 200; at r tc qdisc add dev left root netem delay 8ms rate 50mbit limit 200
  at c tc qdisc add dev cell root netem delay 30ms 5ms rate 10mbit limit 100; at r tc qdisc add dev tower root netem delay 30ms 5ms rate 10mbit limit 100
}
cell() {
  at c ip route add default via 10.9.3.1 dev cell metric 600
  # Mobile data has no ARP.
  [ -z "${NOARP:-}" ] || at c ip neigh replace 10.9.3.1 lladdr "$(at r cat /sys/class/net/tower/address)" nud permanent dev cell
}
# As Android, macOS and Windows: a socket stays with the network of its address.
stick() { at c ip route add default via 10.9.3.1 dev cell table 103; at c ip rule add from 10.9.3.2 lookup 103; }
wifi() { at c ip link set wifi up; at c ip addr add 10.9.1.2/24 dev wifi 2>/dev/null; at c ip route replace default via 10.9.1.1 dev wifi metric 100
  # As if the router had been asked for before.
  [ -z "${KNOWN:-}" ] || at c ip neigh replace 10.9.1.1 lladdr "$(at r cat /sys/class/net/left/address)" nud permanent dev wifi; }
gone() { at c ip addr flush dev wifi; at c ip link set wifi down; }
for case in ${CASES:-gone down silent between}; do
  for run in $RUNS; do
    start; [ $case = between ] || cell
    [ $case != back ] || gone
    [ -z "${STICK:-}" ] || stick
    at s "$path" server 10.9.2.2:7000 > "$logs/s" 2>&1 & sleep 0.5
    key=$(sed -n 's/^key //p' "$logs/s")
    (sleep 5
     case $case in
       gone) gone;;
       back) [ -z "${SEE:-}" ] || { at c timeout 4 tcpdump -ttt -n -e -i any "arp or (udp and dst host 10.9.2.2)" > "$logs/d" 2>/dev/null & sleep 0.3; }; wifi;;
       both) gone; sleep 3; wifi;;
       same) ;;
       down) [ -z "${SEE:-}" ] || { at c timeout 3 tcpdump -ttt -n -i cell -c 14 > "$logs/d" 2>/dev/null & sleep 0.5; }; at c ip link set wifi down;;
       silent) at c tc qdisc change dev wifi root netem loss 100%; at r tc qdisc change dev left root netem loss 100%; sleep 3; gone;;
       between) gone; sleep 2; cell;;
     esac) &
    at c timeout 30 "$path" client 10.9.2.2:7000 "$key" ${SECS:-14} > "$logs/c" 2>&1
    [ -z "${SEE:-}" ] || grep -E 'ARP|wifi' "$logs/d" | head -25 | sed "s/^/SEE $label /" | cut -c1-190
    if [ -n "${ROOM:-}" ]; then
      awk -v p="ROOM $label $case $run" '/^DOWN/ && ($2<4 || $2>13) {next} {print p, $0}' "$logs/c"
      awk -v p="ROOM $label $case $run" '/^key/ || (/^UP/ && ($2<4 || $2>14)) {next} {print p, $0}' "$logs/s"
      continue
    fi
    echo "ROW $label $case $run gap $(awk '$1+0>=5 && $11+0>m {m=$11} END {print m+0}' "$logs/c") ms, seconds: $(awk '$1+0>=5 {printf "%s:%s/%s/%s ", $1, $2, $8, $11}' "$logs/c") $(grep -iE 'closed|error' "$logs/c")"
  done
done
