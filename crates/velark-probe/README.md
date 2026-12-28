# velark-probe

Measures `velark-native` between two real devices. Every number elsewhere in this repository comes
from one machine talking to itself or from a simulation, so results of this are welcome. The first
ones are [below](#first-results).

For a chosen time it sends small pings, voice (50 frames a second both ways) and reliable
events, then transfers in bulk each way. At the same moments it sends plain UDP over the same
path, so that a slow network is not blamed on the protocol, or the other way round. It also tells when
your network changed and how long traffic stood still.

## What you need

Two devices with a Rust toolchain. On Android use [Termux](https://termux.dev) and
`pkg install rust git`. On both:

```sh
git clone https://github.com/YVL113/velark
cd velark
cargo build --release -p velark-probe
```

If Android kills the build ("signal 9"), use `cargo build --release -j 1 -p velark-probe`.

## Two devices on the same Wi-Fi

1. On the **client**, print its key and send it to the other device:

   ```sh
   target/release/velark-probe key
   ```
2. On the **server**, allow that key. This prints the server's key and waits:

   ```sh
   target/release/velark-probe serve --allow CLIENT_KEY
   ```
3. Look up the server's address in its Wi-Fi settings, such as `192.168.1.20`.
4. On the **client**:

   ```sh
   target/release/velark-probe run 192.168.1.20:7370 SERVER_KEY
   ```

An IPv6 address goes in brackets: `[2001:db8::1]:7370`. Some guest networks keep devices from
reaching each other. A hotspot of one of the two phones works instead.

## Over the internet

The server must be reachable from outside: a rented server, or a computer at home whose router
forwards the **UDP ports 7370 and 7371** to it. A phone on mobile data usually cannot be the
server, but it makes a good client.

**From Wi-Fi to mobile data:** start a run with `--seconds 60 --bulk 0` against such a server
and turn Wi-Fi off half way. The summary lists the change, how long traffic stood still, and
whether the server followed you.

## Options

| | |
| --- | --- |
| `--seconds N` | How long to measure pings, voice and events, 30 by default |
| `--bulk N` | Seconds of bulk transfer each way, 5 by default, 0 to skip it. On mobile data this can use a lot |
| `--csv` | Rows of `subject,metric,value` in place of the summary |
| `--identity FILE` | Where the private key is kept. The default is a file in the current folder |

## How to read it

* **velark ping** and **plain udp ping** are round trips over the same path. `during_upload` and
  `during_download` show how much a transfer holds up everything else.
* **missing** voice never came. **late** voice came more than 100 ms after the quickest frame
  of the last ten seconds would have.
* No delay is ever computed from the clocks of two devices, so there are no one-way times.
* Lost pings are not repeated, neither those of Velark nor the plain ones.
* If only the plain echo is lost, port 7371 is probably closed.

## Safety

The server talks only to keys it was given. A client gets one run per session, of limited
length, and plain echoes go only to the address that the client has proved, at most 50 a
second. The key files hold private keys. Do not share or commit them.

## First results

On 28 December 2026 an Android phone behind its router ran this twice over the internet against one
of GitHub's Linux machines, which is behind a router too. A small helper outside this repository
first opened the way through both. Each run took 40 seconds plus 5 of transfer each way, over IPv4.

| Round trips in ms, median / 99 % / worst | Run 1 | Run 2 |
| --- | ---: | ---: |
| Velark ping | 23.9 / 27.4 / 28.4 | 24.8 / 86.3 / 174.9 |
| Plain UDP ping | 23.0 / 27.8 / 29.1 | 23.4 / 159.3 / 215.4 |
| Reliable event | 23.4 / 27.6 / 28.1 | 24.6 / 86.0 / 174.8 |
| Velark ping during the upload | 24.9 / 29.9 / 29.9 | 28.0 / 36.8 / 36.8 |
| Velark ping during the download | 27.7 / 37.1 / 37.1 | 26.7 / 42.3 / 42.3 |

| | Run 1 | Run 2 |
| --- | ---: | ---: |
| Time to connect | 27 ms | 78 ms |
| Voice frames missing, up and down | 0 of 2000, 0 of 2027 | 0 of 2001, 0 of 2034 |
| Voice frames late, up and down | 0, 0 | 6, 6 |
| Transfer up | 159 Mbit/s | 117 Mbit/s |
| Transfer down | 134 Mbit/s | 121 Mbit/s |

No ping and no event got lost, so this says nothing about repairs on a real network. In the second
run the plain pings beside the transfers did badly: 21 of 50 lost during the upload and 30 of 50
during the download, with medians of 643 and 777 ms. In the first run they were as quick as
Velark's. We do not know why, and do not count it as an advantage of Velark. We also do not know
what limited the transfers, since nothing else was measured beside them.

One phone, one server, two runs a minute apart: this shows that it works, not how it does elsewhere.
