# velark-probe

Measures `velark-native` between two real devices. Every other number in this repository comes
from one phone talking to itself or from a simulation, so results of this are welcome.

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

The packages of the [releases of this fork](https://github.com/Techer-Z/velark/releases) after 0.11.0 hold
the finished program, so neither device needs Rust. The commands below then start with
`./velark-probe` in place of `target/release/velark-probe`.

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
