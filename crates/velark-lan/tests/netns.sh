#!/usr/bin/env bash
# Two computers as two network namespaces joined by a virtual cable, each with a real TUN
# adapter. Needs root and Linux. Usage: netns.sh PATH-TO-velark-lan
set -euo pipefail
program=$(readlink -f "$1")
dir=$(mktemp -d)
a=vlan-a-$$
b=vlan-b-$$
started=()

finish() {
    status=$?
    for pid in "${started[@]:-}"; do kill "$pid" 2>/dev/null || true; done
    ip netns del "$a" 2>/dev/null || true
    ip netns del "$b" 2>/dev/null || true
    if [ "$status" != 0 ]; then tail -n 30 "$dir"/*.log >&2 || true; fi
    rm -rf "$dir"
}
trap finish EXIT

in_a() { ip netns exec "$a" "$@"; }
in_b() { ip netns exec "$b" "$@"; }
# Try for some seconds until it works.
until_it_does() {
    for _ in $(seq 100); do
        if "$@"; then return 0; fi
        sleep 0.2
    done
    echo "gave up on: $*" >&2
    return 1
}

ip netns add "$a"
ip netns add "$b"
ip link add va netns "$a" type veth peer name vb netns "$b"
ip -n "$a" addr add 192.168.77.1/24 dev va
ip -n "$b" addr add 192.168.77.2/24 dev vb
for n in "$a" "$b"; do ip -n "$n" link set lo up; done
ip -n "$a" link set va up
ip -n "$b" link set vb up

ip netns exec "$a" "$program" create --bind 192.168.77.1:7700 --subnet 10.77.0 \
    --state "$dir/a" </dev/null >"$dir/a.log" 2>&1 &
started+=($!)
until_it_does grep -q '^vln' "$dir/a.log"
ip netns exec "$b" "$program" join "$(grep '^vln' "$dir/a.log")" --bind 192.168.77.2:0 \
    --state "$dir/b" </dev/null >"$dir/b.log" 2>&1 &
started+=($!)
until_it_does grep -q 'your address is 10.77.0.2' "$dir/b.log"

until_it_does in_a ping -c 1 -W 1 10.77.0.2
in_b ping -c 3 -W 2 10.77.0.1
# The largest that fits, and one that the system has to cut into pieces.
in_a ping -c 3 -W 2 -M do -s 1092 10.77.0.2
in_a ping -c 3 -W 2 -s 3000 10.77.0.2
echo "ping: ok"

# A megabyte over TCP, and a guarded port that stays shut though something listens.
cat >"$dir/serve.py" <<'PY'
import socket, sys
s = socket.create_server(("10.77.0.2", int(sys.argv[1])))
open(sys.argv[2], "w").close()
c, _ = s.accept()
total = 0
while chunk := c.recv(65536):
    total += len(chunk)
c.sendall(str(total).encode())
PY
cat >"$dir/send.py" <<'PY'
import socket, sys
c = socket.create_connection(("10.77.0.2", int(sys.argv[1])), timeout=5)
c.settimeout(20)
c.sendall(bytes(1 << 20))
c.shutdown(socket.SHUT_WR)
assert c.recv(100) == str(1 << 20).encode()
PY
ip netns exec "$b" python3 "$dir/serve.py" 5000 "$dir/ready-5000" &
started+=($!)
ip netns exec "$b" python3 "$dir/serve.py" 445 "$dir/ready-445" &
started+=($!)
until_it_does test -e "$dir/ready-5000" -a -e "$dir/ready-445"
in_a timeout 30 python3 "$dir/send.py" 5000
echo "TCP: ok"
if in_a timeout 30 python3 "$dir/send.py" 445 2>/dev/null; then
    echo "port 445 was reached" >&2
    exit 1
fi
echo "firewall: ok"

cat >"$dir/listen.py" <<'PY'
import socket, sys
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
s.bind(("0.0.0.0", 5001))
open(sys.argv[1], "w").close()
s.settimeout(10)
data, source = s.recvfrom(100)
assert data == b"anyone?" and source[0] == "10.77.0.1", (data, source)
PY
ip netns exec "$b" python3 "$dir/listen.py" "$dir/listening" &
listener=$!
started+=($listener)
until_it_does test -e "$dir/listening"
in_a python3 -c '
import socket
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
s.setsockopt(socket.SOL_SOCKET, socket.SO_BROADCAST, 1)
s.sendto(b"anyone?", ("10.77.0.255", 5001))
'
wait "$listener"
echo "broadcast: ok"

"$program" list --state "$dir/a"
