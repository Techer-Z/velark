#!/usr/bin/env bash
# Runs the two ends of `src/bin/lines` over a line of the Linux kernel, so that TCP and the UDP
# transports get the same one. Needs root, ethtool, iptables and the modules sch_netem and sch_tbf,
# tcp_bbr for TCP with BBR:
#
#   cargo build --release --locked -p velark-compare
#   sudo crates/velark-compare/tests/lines.sh target/release/lines PROGRAM OUTPUT RUNS [LINE]
#   target/release/lines report OUTPUT
#
# PROGRAM is game, both, bulk or setup. LINE is a part of the name of a line below. TRANSPORTS
# and SECONDS_EACH replace what a program runs, and GNS names the program of tests/gns.sh.
#
#   client -- router (the rate and its queue) -- far (delay, loss) -- server
#
# The two ends are plain hosts. Were the delay and the loss set up on them, TCP would hand them
# blocks of up to 64 kB and lose those as a whole, whatever its card is told about segmentation.
# Behind the first cable each packet is on its own, and a counter checks that.
set -euo pipefail
lines=$(realpath "$1") program=$2 runs=$4 only=${5:-}
mkdir -p "$3"
out=$(realpath "$3")
gns=${GNS:+$(realpath "$GNS")}

# Name; Mbit/s, 0 for no limit; queue in ms; round trip in ms; loss in % or the words of netem;
# more words for the delay of netem.
game_lines="20 ms;20;50;20;0
20 ms, 1 %;20;50;20;1
20 ms, 5 %;20;50;20;5
20 ms, 20 %;20;50;20;20
50 ms;20;50;50;0
50 ms, 1 %;20;50;50;1
50 ms, 5 %;20;50;50;5
50 ms, 20 %;20;50;50;20
150 ms;20;50;150;0
150 ms, 1 %;20;50;150;1
150 ms, 5 %;20;50;150;5
150 ms, 20 %;20;50;150;20
50 ms, 5 % in bursts;20;50;50;gemodel 1% 19%
50 ms, jitter 5 ms;20;50;50;0;5ms distribution normal
50 ms, held up for 5-25 ms;20;50;50;0;slot 5ms 25ms
50 ms, 20 and 5 Mbit/s in turn;20,5;50;50;0
50 ms, deep queue of 300 ms;20;300;50;0"
bulk_lines="no limit;0;0;0;0
no limit, 64 kB blocks;0;0;0;0
1 Gbit/s, 20 ms;1000;20;20;0
100 Mbit/s, 20 ms;100;50;20;0
100 Mbit/s, 50 ms;100;50;50;0
100 Mbit/s, 150 ms;100;50;150;0
100 Mbit/s, 50 ms, 1 %;100;50;50;1"
setup_lines="20 ms;20;50;20;0
50 ms;20;50;50;0
150 ms;20;50;150;0
50 ms, 5 %;20;50;50;5
150 ms, 5 %;20;50;150;5
50 ms, 20 %;20;50;50;20"
case $program in
  game) table=$game_lines seconds=22
    all="udp velark tcp-one tcp-one-bbr tcp-each tcp-each-bbr quinn quinn-bbr quinn-datagrams enet enet-reliable kcp gns gns-reliable" ;;
  both) table=$game_lines seconds=22
    all="velark tcp-one tcp-one-bbr tcp-each tcp-each-bbr quinn quinn-bbr enet kcp kcp-told gns gns-told" ;;
  bulk) table=$bulk_lines seconds=12
    all="velark tcp-one tcp-one-bbr quinn quinn-bbr enet kcp kcp-told gns gns-told" ;;
  setup) table=$setup_lines seconds=5
    all="velark velark-early tcp-one tcp-early quinn quinn-early enet gns" ;;
  *) echo "no program $program" >&2; exit 2 ;;
esac
all=${TRANSPORTS:-$all} seconds=${SECONDS_EACH:-$seconds}

spaces="client router far server"
at() { ip netns exec "lines-$1" "${@:2}"; }
clean() {
  for one in $spaces; do
    ip netns pids "lines-$one" 2>/dev/null | xargs -r kill 2>/dev/null || true
    ip netns del "lines-$one" 2>/dev/null || true
  done
}
trap clean EXIT
# A cable from $2 in $1 with the address $3 to $5 in $4 with the address $6.
cable() {
  ip link add "$2" netns "lines-$1" type veth peer name "$5" netns "lines-$4"
  local one dev ip
  for end in "$1 $2 $3" "$4 $5 $6"; do
    read -r one dev ip <<<"$end"
    if [ -z "$blocks" ]; then
      # As on a cable: one packet at a time, none larger than the MTU.
      at "$one" ethtool -K "$dev" tso off gso off gro off tx-udp-segmentation off >/dev/null
    else
      # As a server with a good card: the kernel passes on whole blocks.
      at "$one" ethtool -K "$dev" tso on gso on gro on tx-udp-segmentation on >/dev/null
    fi
    at "$one" ip addr add "$ip/24" dev "$dev"
    at "$one" ip link set "$dev" up
  done
  # Known beforehand: the questions for them would pass through the loss as well, and TCP gives up
  # when they stay without an answer. On a real way they never leave the first cable.
  at "$1" ip neigh replace "$6" lladdr "$(at "$4" cat "/sys/class/net/$5/address")" dev "$2" nud permanent
  at "$4" ip neigh replace "$3" lladdr "$(at "$1" cat "/sys/class/net/$2/address")" dev "$5" nud permanent
}
# A new network for every run, so that TCP remembers nothing of the last one.
build() {
  clean
  for one in $spaces; do
    ip netns add "lines-$one"
    at "$one" ip link set lo up
  done
  cable client out 10.9.1.2 router left 10.9.1.1
  cable router right 10.9.2.1 far left 10.9.2.2
  cable far right 10.9.3.1 server out 10.9.3.2
  at router sysctl -qw net.ipv4.ip_forward=1
  at far sysctl -qw net.ipv4.ip_forward=1
  at client ip route add default via 10.9.1.1
  at router ip route add 10.9.3.0/24 via 10.9.2.2
  at far ip route add 10.9.1.0/24 via 10.9.2.1
  at server ip route add default via 10.9.3.1
  at router iptables -A FORWARD -m length --length 1501:65535
  local loss=() jitter=()
  [ "$lost" = 0 ] || read -ra loss <<<"loss $([[ $lost == *" "* ]] && echo "$lost" || echo "$lost%")"
  [ -z "$more" ] || read -ra jitter <<<"$more"
  # `slot` is a word of its own, but the variation belongs to the delay.
  if [ "$rtt" != 0 ]; then
    at far tc qdisc add dev right root netem delay "$((rtt * 500))us" "${jitter[@]}" "${loss[@]}" limit 200000 seed "$1"
    at far tc qdisc add dev left root netem delay "$((rtt * 500))us" "${jitter[@]}" "${loss[@]}" limit 200000 seed "$(($1 + 1000))"
  fi
  if [ "$rate" != 0 ]; then
    # The queue has the same bytes whatever the rate is at the moment.
    local first=${rate%%,*}
    bucket=$((first * 125 > 5000 ? first * 500 : 5000)) queue=$((first * 125 * queue_ms))
    at router tc qdisc add dev right root tbf rate "${first}mbit" burst "$bucket" limit "$queue"
  fi
}
# Every 4 s the next of the rates.
change() {
  local list i
  IFS=, read -ra list <<<"$rate"
  for ((i = 0; ; i++)); do
    at router tc qdisc change dev right root tbf rate "${list[i % ${#list[@]}]}mbit" burst "$bucket" limit "$queue"
    sleep 4
  done
}

one_run() {
  local name=$1 transport=$2 seed=$3 dir=$4 try exe=$lines server changer
  if [[ $transport == gns* ]]; then exe=$gns; fi
  for try in 1 2 3; do
    rm -rf "$dir"
    mkdir -p "$dir"
    build "$seed"
    echo "$place;$name;$program;$transport;$seconds" >"$dir/run"
    local control=cubic
    [[ $transport == tcp*bbr ]] && control=bbr
    for one in client server; do
      at $one sysctl -qw net.ipv4.tcp_congestion_control=$control
      # Beside a file, small messages must not queue behind megabytes in the kernel.
      [ "$program" != both ] || at $one sysctl -qw net.ipv4.tcp_notsent_lowat=8192
    done
    # For those that want to be told: 95 % of the lowest rate of the line, and the segments under way
    # at that rate with its queue half full.
    local lowest=${rate##*,}
    [ "$lowest" != 0 ] || lowest=800
    local window=$((lowest * 125 * (rtt + queue_ms / 2) / 1400))
    [ "$rate" != 0 ] || window=2048
    export LINES_RATE=$((lowest * 118750)) LINES_WINDOW=$((window < 32 ? 32 : window))
    at server "$exe" server "$transport" "$program" "$seconds" "$dir" 2>"$dir/server.err" & server=$!
    changer=
    if [[ $rate == *,* ]]; then change & changer=$!; fi
    at client timeout $((seconds + 90)) "$exe" client "$transport" "$program" "$seconds" "$dir" \
      2>"$dir/client.err" || echo "FAILED: $name, $transport: $(tail -n 2 "$dir/client.err")"
    touch "$dir/done"
    for _ in $(seq 50); do kill -0 $server 2>/dev/null || break; sleep 0.1; done
    [ -z "$changer" ] || { kill $changer; wait $changer 2>/dev/null || true; }
    wait $server || echo "SERVER FAILED: $name, $transport: $(tail -n 2 "$dir/server.err")"
    if [ -z "$blocks" ]; then
      local big
      big=$(at router iptables -nvxL FORWARD | awk '/length 1501/ {print $1}')
      [ "$big" = 0 ] || { echo "$big packets above the MTU: $name, $transport" >&2; exit 1; }
    fi
    at far tc -s qdisc show dev right >"$dir/qdisc" || true
    at router tc -s qdisc show dev right >>"$dir/qdisc" || true
    "$lines" check "$dir" 2>"$dir/check.err" && return
    echo "try $try of $name, $transport: $(cat "$dir/check.err")"
  done
}

# Clocks of the two ends are one clock, which nobody may turn meanwhile.
systemctl stop chrony 2>/dev/null || true
modprobe -a sch_netem sch_tbf tcp_bbr || true
# velark-native, Quinn and the others ask for 2 MB of receive buffer. TCP may take 6 by default.
sysctl -qw net.core.rmem_max=4194304 net.core.wmem_max=4194304
for ((run = 1; run <= runs; run++)); do
  place=0
  while IFS=';' read -r name rate queue_ms rtt lost more; do
    place=$((place + 1))
    [ -z "$only" ] || [ "$name" = "$only" ] || continue
    blocks=
    [[ $name != *blocks ]] || blocks=yes
    # One after the other, each run in turn, so that a busy spell of the machine falls on all.
    for transport in $all; do
      if [[ $transport == gns* && -z $gns ]]; then continue; fi
      one_run "$name" "$transport" $run "$out/$place-$program-$transport-$run"
    done
    echo "$(date -u +%T) run $run, $name"
  done <<<"$table"
done
