# velark-share

Share one local service with friends. The host names a TCP port, a UDP port or both, such as
those of a game server, and hands each friend an invite. The friend's side listens on
`127.0.0.1` and forwards to that one service. The game needs no changes.

It is new, and like the engine under it, velark-native, **unaudited**.

    velark-share host --tcp 25565 --friends 3      # at the host
    velark-share host --udp 34197 --listen 47800   # a fixed port can be forwarded
    velark-share join vshare...                    # at the friend's, then connect to 127.0.0.1

While hosting, type `stats`, `invite`, `remove N` or `stop`.

## What works

* TCP: each connection is a stream of its own with credit for 512 KiB, so one that is not read
  holds up no other. Closing one direction keeps the other open, resets are passed on, and both
  sides set `TCP_NODELAY`.
* UDP: datagrams keep their boundaries, one flow for each source address. They are not kept in
  order, and are repaired only within 100 ms. Large ones are split and put together again by
  the engine, never cut.
* Each invite holds its own private key, which is all the host lets in. A wrong one fails the
  handshake, before anything is opened. Guests name no target, ever.
* Removing a guest closes their flows and ends their invite. Stopping closes all.
* A guest comes back by itself after the connection is lost. Open TCP connections end with a
  reset then, so that half a transfer does not look whole.
* Limits: 8 guests, and for each 64 TCP connections and 64 UDP sources. Further connections
  wait, further sources are dropped and counted. Silent sources are forgotten after 60 s.

## What does not

* It is not a virtual network. There is no adapter, no LAN discovery and no broadcast, so a
  game has to let you type an address.
* There is no relay and no hole punching. The guest must be able to reach the host: the same
  network, a forwarded port (`--listen` with `--address`, or `--map`) or a VPN.
* The host program makes a new key at each start, so invites of the command line end with it.
  The library can keep them (`HostConfig::identity` and `invites`).
* The service sees every guest as `127.0.0.1`, so its own bans and limits by address do not
  tell them apart.
* A game that answers from another port than the one asked, or calls its players by itself,
  does not work.
* Whoever has an invite is that friend. Send it only to them.
* The guest's ports are open to every program and user of the friend's computer.
* An invite names one address of the host's own network, the usual way out. With a VPN on,
  that may be the wrong one: add the right one with `--address`.
* If the message that removes a guest is lost, their program goes on trying. It is not let in.
* A guest that reads nothing can make each side hold up to 32 MiB for it, besides the engine.

## Speed

Loopback on one Windows 11 computer, release build, with other work going on. "Shared" adds
two programs and encryption between the client and the service. Run it with
`cargo test --release -p velark-share --test perf -- --ignored --nocapture`.

| | direct | shared |
| --- | --- | --- |
| UDP, 100 B there and back, median / p99 | 26 / 65 µs | 92-112 / 175-210 µs |
| UDP, 1200 B | 28-34 / 77-84 µs | 147-157 / 281-337 µs |
| UDP, 8000 B | 34-38 / 67-87 µs | 213 / 363-509 µs |
| TCP, 1 connection | 2.0-2.2 GiB/s | 267-293 MiB/s |
| TCP, 8 connections | 10-12 GiB/s | 223-242 MiB/s |

TCP is limited by the work for each datagram of 1452 bytes, which a test with larger ones
confirmed (460 MiB/s). That is about 2 Gbit/s, more than most home connections carry.

## Not tested

Only loopback. No real network, router or `--map`, no loss or delay beyond what velark-native's
own tests cover, no real game, no IPv6, no Linux or macOS, no long run, and the command line
program only by its building.
