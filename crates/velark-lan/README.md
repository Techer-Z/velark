# velark-lan

A virtual LAN for friends, in the way of LogMeIn Hamachi: everybody in a network sees the
others' computers as if they were on one LAN. Games and other programs work unchanged by
IP address, and lobbies that are found by broadcast are found.

**Experimental and unaudited.** It has run only on one computer against itself, see
[What has not been run](#what-has-not-been-run).

To share a single port without any network adapter and without administrator rights, that
is a different tool: `velark-share`.

## Using it

```sh
# On the computer that hosts, as administrator or root:
velark-lan create --network friends --address 203.0.113.7:7700
# It prints an invite, which holds the password. On each other computer:
velark-lan join vln...
```

The program stays in the foreground. Commands can be typed into it or given to it from a
second terminal with the same `--state`: `list`, `ping ADDRESS`, `kick KEY`, `ban KEY`,
`lock`, `password NEW`, `approve KEY`, `allow tcp 445`, `offline`, `leave`, `stop`. `velark-lan help` lists
all of them.

`velark-lan` alone is in the network again, as it was left: the state directory keeps the
invite and password, readable by their owner only on Unix, and `offline` stays offline. A
`leave` that the host has not acknowledged is told the next time it runs. Being kicked or
banned deletes what was kept.

One program can be in several networks: every `create` and `join` adds one, also `join`
typed into the running program, and `velark-lan` alone is in all of them again. Each has its
own directory in the state directory, its own key, socket and adapter. Two with the same
/24 are refused, and `in NAME COMMAND` says which one is meant.

`--no-adapter` takes part without an adapter and without any rights, to try the rest out.

The host has to be reachable. Members connect to each other directly where their routers
allow it, and by way of the host where not. Ways to reach a host behind a router, all of
them off unless asked for:

* `--map-port` asks the router to forward the port (PCP, NAT-PMP or UPnP, through
  [velark-portmap](../velark-portmap/README.md)), renews it, and takes it away at the end.
* `--port 7700`, to forward in the router by hand. The port stays the same across
  restarts anyway.
* `--door`, for routers that do neither, as in velark-voice: both sides ask public STUN
  servers (Google, Cloudflare, Nextcloud, which thereby learn their address) how they look
  from outside. A friend who does not get in is shown a code to send to the host, who types
  `knock CODE`; both then send to each other at once. Routers that use another port for
  everybody defeat this. Start both sides with `--door`.

As a systemd service, with the state in `/var/lib/velark-lan`:

```ini
[Service]
ExecStart=/usr/local/bin/velark-lan --state /var/lib/velark-lan
Restart=on-failure
[Install]
WantedBy=multi-user.target
```

Run `velark-lan create` or `join` once by hand with that `--state` first. A service that
hosts prints its invite, with the password, into the journal.

**Linux** needs `/dev/net/tun`, the `ip` program and root (`CAP_NET_ADMIN`).
**Windows** needs an administrator and `wintun.dll` beside `velark-lan.exe`: the signed one
for your processor from <https://www.wintun.net>. It is not part of this repository.
**macOS** has no adapter yet.

The window app can use the library: `Network::create` and `Network::join`, `attach` with
`tun::open`, `events`, `status` with the route of every member, `kick`, `ban`, `lock`,
`approve`, `allow_port`, `set_online` and `leave`.

## In the window

velark-app has a folded card "Private network (virtual LAN)" on its first screen: create, join,
online and offline, members with their addresses, and for the host approve, kick, ban, lock
and a new password. It needs the same rights and, on Windows, `wintun.dll` next to
`velark-app.exe`; without them it says so and the rest works. Networks are online as long as
the program runs. Requests to join show on the first screen only, not during a call.

## What it does

* Named networks with a password, which the invite can carry. Optionally the host is asked
  before anybody new gets in (`--approve`). Lock, kick, ban by key. Ten wrong passwords a
  minute are not listened to: five from one address, fifty in all.
* Mesh, or hub-and-spoke (`--hub`) where members see only the host.
* Each member has a key, and with it an address that stays: up to 253 members in a /24
  of private addresses in `10.0.0.0/8`, chosen so that the host is not in it already.
  A member whose computer is in it is told so and not joined.
* IPv4 packets only, no Ethernet. Unicast, broadcast (`255.255.255.255` and that of the
  /24) and multicast are passed on, broadcast and multicast up to 100 a second and member.
* Direct ways are searched for by signed pings to every address a member may have, among
  them the one the host sees it at, which opens most home routers. Until one answers, and
  again 2.5 seconds after it stops answering, the host passes the datagrams on. Sessions
  do not notice the change.
* Route (direct, relayed, offline), round trip and loss of every member.
* Members that found a direct way keep it while the host is away.

## Safety

* Between any two members there is one session of
  [velark-native](../velark-native/README.md) (Noise IK, AES-256-GCM). It is the same
  session when the host passes it on, so **the relaying host cannot read relayed
  traffic**. It sees who sends to whom, when and how much.
* **The host decides who the members are.** It announces their keys, so every member
  remembers which key each name had when it first saw it, in a file of its own in the
  state directory. Another key under a known name is refused and reported, until `trust
  NAME`. A host cannot put itself in a friend's place later without that warning. It can
  still do so **at first sight**, or under a name you have not seen, so join only the
  networks of people you trust; `list` shows the start of each key, to compare by voice.
  Names are compared without regard to case only: look-alike letters are another name.
  The host adds a number to a name that another member has.
* A member can send only from its own address, and can reach only the receiver's address,
  broadcast and multicast. Packets with source routing are dropped.
* **A firewall is on:** other members cannot reach TCP ports 22, 135, 139, 445, 593, 3389,
  5900, 5985, 5986 or UDP ports 135, 137, 138, 3389 (SSH, Windows file and printer sharing,
  RPC, remote desktop and control) unless you `allow` them. Everything else is open to
  them, as on a LAN. It does not replace the firewall of the system.
* Only the /24 of the network is given to the adapter. No default route, no gateway.
  A network that names public addresses is refused.
* **LAN games find each other** (on at first, `--lan-games off` to change it): on Windows
  the adapter gets metric 1, so that games broadcast into the network. Programs that
  broadcast without choosing an adapter then **no longer reach the physical LAN** while
  velark-lan runs. Off, they reach the physical LAN as before, and games find friends in
  the network only if they look on every adapter; joining by address always works. On Linux, `255.255.255.255` still leaves by the default route; the
  broadcast address of the /24 goes into the network.
* The password is all that keeps strangers out, together with the host's key, which only
  the invite tells. A ban is of a key: whoever has the password can make a new one, so
  change the password or lock the network too.
* The state directory holds the private key and the password, readable by the owner only
  on Unix. On Windows it has the rights of the folder it is in.

## Compared with Hamachi

No account, no limit of five, no use of `25.0.0.0/8` (which belongs to somebody else), and
relayed traffic is sealed from end to end and passed on by your own computer rather than a
distant server. Against it: somebody has to host, and be reachable.

## Numbers

Two members on one computer (Windows 11, `--release`, 127.0.0.1, adapters of memory), from
`cargo run --release -p velark-lan --example bench`. They include handing the packet
between the threads of the adapter and of the network, not a real adapter or a real line.

| one way | direct | by way of the host |
| --- | --- | --- |
| 1120 bytes, median | 82 to 144 us | 97 to 116 us |
| 1120 bytes, 99th percentile | 0.18 to 0.87 ms | 0.22 to 0.25 ms |
| 1120 bytes, packets/s | 251 000 to 327 000 (2.3 to 2.9 Gbit/s) | 188 000 to 242 000 (1.7 to 2.2 Gbit/s) |
| 100 bytes, packets/s | 306 000 to 394 000 | 544 000 to 564 000 |

Two runs each. Datagrams to one place are handed to Windows many at a time; sent one by one
they reached 153 000 (1.4 Gbit/s) direct and 119 000 (1.1 Gbit/s) relayed, with the same
latency. Linux sends one by one for now.

Throughput was measured by offering more than gets through; the rest is lost.

The adapter has an MTU of **1120**, so that a packet fits one datagram that every path
carries, without being cut into pieces on the way. TCP is told so. A program that sends
larger UDP datagrams, say 1400 bytes, has them cut into two IP fragments by its own system,
and both have to arrive.

## What has not been run

* **The Windows adapter.** Only the refusal without `wintun.dll` is tested. Loading the
  library, making the adapter and setting it up with `netsh` have never run.
* **The Linux adapter.** It was written on Windows and not even compiled there.
  `tests/netns.sh` checks it (ping, TCP, broadcast, firewall between two network
  namespaces) and CI runs it, but that has not happened yet.
* Anything across two computers, a real router or the internet: that pings open the
  routers is reasoning, not experience. The port mapping and the door are tested with a
  made-up router and made-up STUN servers only.

## Missing

* Gateway mode (a whole physical LAN behind a member).
* A relay or rendezvous server for when no router helps: then the host cannot be reached.
* macOS (utun), IPv6 inside the network.
* One /24 per network, and a network is bound to the computer that hosts it.
* Broadcasts of games go into one network only, if there are several (see Windows below).
