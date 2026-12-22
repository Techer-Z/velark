# Benchmarks

Two kinds of measurement: a deterministic simulation of lossy networks, and
latency, throughput and scale on a phone's loopback. **Nothing here was measured on
a real network.**

In short:

* With 5 % random packet loss, 0.00 to 0.06 % of voice messages missed their deadline.
  Before it was 5 to 59 %. No session died and no reliable event was lost.
* That costs bandwidth: up to 1.7 times the payload at 5 % random loss and up to 2.3
  times in the worst cases, against 1.07 without loss.
* An encrypted 256-byte echo takes a median of 31 µs on one thread, 15 µs more than raw
  UDP. Quinn adds 85 µs. Encryption alone adds 3.
* An early message with a token is answered after one round trip, Quinn needs more than
  two.
* Bulk throughput is 185 MB/s, 12 % more than Quinn. Many sessions are not faster than
  before, at more than twice the rate of Quinn.

## Loss

"Before" is the first version of this crate, "after" the version with loss repair.

The speed work that followed was checked against these tables. With the same three seeds
missed voice rose slightly in 15 of the 36 rows and fell in 9, so 16 other seeds of 18
rows were run with both builds. It changed by −0.008 ± 0.038 points summed over the rows,
and in no row by more than 1.4 standard errors.

A simulated remote session: 3 Mbit/s video at 30 frames per second and 60 Hz input as
latest-wins state in opposite directions, voice at 50 messages per second and 10
reliable events per second both ways. Voice counts as missed after 150 ms and a
video frame after 200 ms, or if it never arrives. Input age is the age of the newest
received state, sampled every 5 ms. "Wire" is bytes sent per byte of payload,
including acknowledgements. Three seeds of 120 simulated seconds per row. Each cell
shows before → after.

| Packet loss | RTT ms | Voice missed % | Video missed % | Input age p99 ms | Event p99 ms | Wire after |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 0 % | 20 | 0.00 → 0.00 | 0.00 → 0.00 | 26 → 26 | 10 → 10 | 1.07 |
| 0 % | 80 | 0.00 → 0.00 | 0.00 → 0.00 | 56 → 56 | 40 → 40 | 1.07 |
| 0 % | 200 | 0.00 → 0.00 | 0.00 → 0.00 | 116 → 116 | 100 → 100 | 1.07 |
| 1 % | 20 | 1.02 → 0.00 | 12.01 → 0.00 | 28 → 27 | 33 → 14 | 1.09 |
| 1 % | 80 | 0.93 → 0.00 | 99.97 → 0.00 | 76 → 57 | 136 → 41 | 1.27 |
| 1 % | 200 | 24.16 → 0.00 | 100.00 → 0.00 | 248 → 116 | 386 → 100 | 1.48 |
| 5 % | 20 | 5.08 → 0.00 | 92.89 → 0.00 | 41 → 41 | 57 → 26 | 1.16 |
| 5 % | 80 | 5.19 → 0.02 | 100.00 → 0.01 | 94 → 71 | 217 → 56 | 1.57 |
| 5 % | 200 | 58.75 → 0.01 | 100.00 → 0.01 | 308 → 128 | 687 → 116 | 1.69 |
| 10 % | 20 | 10.34 → 0.00 | 99.45 → 0.00 | 47 → 45 | 122 → 34 | 1.24 |
| 10 % | 80 | 10.00 → 0.06 | 100.00 → 0.00 | 118 → 75 | 297 → 56 | 1.81 |
| 10 % | 200 | 69.22 → 0.04 | 100.00 → 0.01 | 661 → 132 | 2970 → 122 | 1.90 |
| 20 % | 20 | 24.44 → 0.02 | 100.00 → 0.01 | 65 → 59 | 2942 → 40 | 1.79 |
| 20 % | 80 | 29.22 → 0.04 | 100.00 → 0.03 | 626 → 90 | 5956 → 76 | 2.25 |
| 20 % | 200 | 84.04 → 0.38 | 100.00 → 0.07 | 8043 → 148 | 15083 → 136 | 2.24 |
| 30 % | 20 | 44.83 → 0.09 | 100.00 → 0.00 | 4737 → 77 | 7897 → 50 | 2.20 |
| 30 % | 80 | 63.24 → 0.31 | 100.00 → 0.44 | 12300 → 104 | 29219 → 94 | 2.32 |
| 30 % | 200 | 93.22 → 1.73 | 100.00 → 1.17 | 29476 → 164 | 74398 → 170 | 2.29 |
| 5 % bursts of 3 | 20 | 9.64 → 0.00 | 52.64 → 0.00 | 1370 → 46 | 3276 → 40 | 1.42 |
| 5 % bursts of 3 | 80 | 9.66 → 0.19 | 100.00 → 0.00 | 1267 → 77 | 4974 → 70 | 2.15 |
| 5 % bursts of 3 | 200 | 51.60 → 0.12 | 100.00 → 0.30 | 4028 → 137 | 989 → 130 | 2.21 |
| 10 % bursts of 8 | 20 | 71.16 → 0.56 | 88.73 → 1.33 | 9062 → 108 | 15749 → 106 | 2.16 |
| 10 % bursts of 8 | 80 | 86.61 → 0.40 | 100.00 → 0.87 | 5401 → 122 | 5240 → 110 | 2.27 |
| 10 % bursts of 8 | 200 | 81.88 → 2.37 | 100.00 → 5.94 | 14667 → 199 | 13257 → 361 | 2.34 |
| 30 ms jitter, 1 % | 20 | 1.02 → 0.00 | 100.00 → 0.00 | 54 → 54 | 89 → 39 | 1.34 |
| 30 ms jitter, 1 % | 80 | 4.46 → 0.00 | 100.00 → 0.03 | 150 → 84 | 205 → 69 | 1.49 |
| 30 ms jitter, 1 % | 200 | 65.62 → 0.01 | 100.00 → 0.01 | 327 → 143 | 903 → 129 | 1.56 |
| 8 Mbit/s, 100 ms queue, 5 % | 20 | 5.11 → 0.00 | 98.56 → 0.00 | 42 → 42 | 66 → 29 | 1.15 |
| 8 Mbit/s, 100 ms queue, 5 % | 80 | 5.24 → 0.06 | 100.00 → 0.01 | 91 → 72 | 217 → 69 | 1.57 |
| 8 Mbit/s, 100 ms queue, 5 % | 200 | 59.37 → 0.03 | 100.00 → 0.04 | 309 → 129 | 720 → 133 | 1.71 |
| 2 Mbit/s, 200 ms queue | 20 | 25.82 → 0.00 | 100.00 → 47.54 | 27 → 27 | 198 → 48 | 1.25 |
| 2 Mbit/s, 200 ms queue | 80 | 28.93 → 0.00 | 100.00 → 43.74 | 57 → 57 | 236 → 78 | 1.17 |
| 2 Mbit/s, 200 ms queue | 200 | 39.51 → 0.44 | 100.00 → 62.24 | 117 → 149 | 294 → 139 | 1.59 |
| 2 Mbit/s, 10 ms queue | 20 | 0.03 → 0.00 | 100.00 → 57.22 | 27 → 27 | 31 → 25 | 1.46 |
| 2 Mbit/s, 10 ms queue | 80 | 0.01 → 0.02 | 100.00 → 55.77 | 57 → 57 | 112 → 60 | 1.34 |
| 2 Mbit/s, 10 ms queue | 200 | 28.48 → 0.23 | 100.00 → 75.37 | 117 → 117 | 285 → 123 | 1.95 |

* Before, 9 sessions timed out in the bursty rows, and reliable events went undelivered
  there and at 30 % loss. After, neither happened.
* The 2 Mbit/s link cannot carry 3 Mbit/s of video, so frames must be dropped there.
  The goal is that everything else stays prompt and the frames that are sent arrive.
* Voice is scored over 36000 messages per row and video over 10800 frames. A zero
  therefore means less than about 0.01 % and 0.03 %.

### Does it still back off?

Bulk transfer over a bottleneck of about 20 Mbit/s, alone or against simulated Reno
flows, in Mbit/s. Each row averages links of 18.8, 20 and 21.4 Mbit/s, because flows
without any randomness can lock into a pattern that favors one of them. "Before" is the
version that only trusted a queueing delay of 4 ms or more. Overflow is the share of
this sender's packets dropped by the full queue.

| RTT ms | Queue ms | Random loss | Reno flows | Ours before | Ours after | Each rival before | Each rival after | Overflow after |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 20 | 5 | 0 % | 0 | 18.31 | 18.03 | – | – | 0.38 % |
| 20 | 5 | 5 % | 0 | 13.67 | 14.08 | – | – | 0.79 % |
| 20 | 5 | 0 % | 1 | 15.63 | 9.68 | 3.44 | 8.91 | 1.60 % |
| 20 | 5 | 0 % | 3 | 10.32 | 3.59 | 3.08 | 5.21 | 5.46 % |
| 20 | 30 | 0 % | 0 | 19.44 | 19.44 | – | – | 0.09 % |
| 20 | 30 | 5 % | 0 | 17.02 | 16.96 | – | – | 0.12 % |
| 20 | 30 | 0 % | 1 | 8.97 | 8.97 | 10.82 | 10.82 | 0.24 % |
| 20 | 30 | 0 % | 3 | 4.35 | 4.35 | 5.19 | 5.19 | 0.65 % |
| 20 | 200 | 0 % | 0 | 19.44 | 19.44 | – | – | 0.00 % |
| 20 | 200 | 5 % | 0 | 16.86 | 16.86 | – | – | 0.00 % |
| 20 | 200 | 0 % | 1 | 3.66 | 3.66 | 16.29 | 16.29 | 0.13 % |
| 20 | 200 | 0 % | 3 | 2.44 | 2.40 | 5.85 | 5.86 | 0.27 % |
| 80 | 5 | 0 % | 0 | 16.88 | 16.77 | – | – | 0.59 % |
| 80 | 5 | 5 % | 0 | 9.85 | 9.85 | – | – | 1.38 % |
| 80 | 5 | 0 % | 1 | 14.09 | 12.25 | 3.89 | 5.39 | 0.98 % |
| 80 | 5 | 0 % | 3 | 12.32 | 5.66 | 2.14 | 4.01 | 1.78 % |
| 80 | 30 | 0 % | 0 | 19.33 | 19.33 | – | – | 0.19 % |
| 80 | 30 | 5 % | 0 | 15.11 | 15.11 | – | – | 0.14 % |
| 80 | 30 | 0 % | 1 | 8.67 | 8.67 | 10.53 | 10.53 | 0.20 % |
| 80 | 30 | 0 % | 3 | 3.27 | 3.27 | 5.33 | 5.33 | 0.58 % |
| 80 | 200 | 0 % | 0 | 19.36 | 19.36 | – | – | 0.00 % |
| 80 | 200 | 5 % | 0 | 15.23 | 15.23 | – | – | 0.00 % |
| 80 | 200 | 0 % | 1 | 3.87 | 3.87 | 16.08 | 16.08 | 0.16 % |
| 80 | 200 | 0 % | 3 | 3.18 | 3.18 | 5.59 | 5.59 | 0.39 % |

* **Real congestion.** With queues of 30 ms or more it takes no more than a Reno flow.
  When a link shrinks from 10 to 1 Mbit/s, the sender settles at 0.70 to 0.87 Mbit/s
  and 0 to 2.7 % of its packets overflow.
* **Tiny queues.** With 5 ms of queue it used to take up to 5.8 times the share of a
  Reno flow. Now it takes 0.7 to 1.4 times as much in three of four cases.
* **Weakness: one rival, tiny queue, long path.** At 80 ms RTT it still takes 2.3 times
  the share of a single Reno flow. The two keep that queue full all the time, so no
  loss stands out from the rest.
* **Weakness: large queues.** With 200 ms of queue Reno fills it, and this sender,
  which avoids delay, gets less than its share.
* **Unknown: links whose random losses come with delay**, such as Wi-Fi that repeats a
  packet several times before it gives up. Such losses can pass for a full queue and
  slow the sender down. The simulation has no such link.
* The rivals are a simple simulated Reno, not a real TCP stack. CUBIC and BBR were not
  simulated.

`cargo test` checks reduced versions of this: repair before the deadline, a rival that
keeps its share, a shrinking link and recovery after a blackout.

## Latency of one message

Client and server take turns with one echo. "One task" runs both on one thread and
isolates protocol and system calls. "Two threads" adds waking a thread, which dominates
on a busy phone. Round-trip microseconds: the median of the runs and their range. Each run
has 10,000 samples, on the two fast cores. Transports were interleaved in shuffled order
and so were the builds. "Before" has loss repair but not the speed work.

| 256 B, one task, 6 runs | p50 | p99 | p99.9 |
| --- | ---: | ---: | ---: |
| Raw UDP, blocking | 16.6 (16.2–16.9) | 23 (20–29) | 60 (55–78) |
| Native before, blocking | 37.2 (35.1–39.4) | 57 (53–66) | 85 (80–110) |
| **Native, blocking** | 31.4 (31.3–36.3) | 46 (46–64) | 77 (76–144) |
| Raw UDP, Tokio | 19.1 (18.7–19.8) | 36 (34–42) | 123 (79–141) |
| Native before, Tokio | 42.5 (37.6–44.1) | 76 (71–77) | 156 (149–194) |
| **Native, Tokio** | 32.3 (29.9–40.6) | 61 (53–76) | 154 (118–196) |
| Quinn, Tokio | 101.2 (92.0–119.4) | 143 (132–226) | 167 (148–839) |

| 256 B, two threads, 6 runs | p50 | p99 | p99.9 |
| --- | ---: | ---: | ---: |
| Raw UDP, blocking | 47 (36–52) | 121 (105–189) | 806 (173–1596) |
| Native before, blocking | 62 (53–70) | 169 (155–244) | 925 (315–3968) |
| **Native, blocking** | 56 (49–63) | 162 (149–218) | 622 (535–2313) |
| Raw UDP, Tokio | 79 (69–155) | 362 (220–751) | 2074 (1332–4037) |
| Native before, Tokio | 107 (101–201) | 563 (431–884) | 2628 (2397–4549) |
| **Native, Tokio** | 95 (80–150) | 459 (266–751) | 2307 (1233–4620) |
| Quinn, Tokio | 169 (138–335) | 935 (607–1324) | 3669 (2587–5177) |

| 1100 B, one task, 3 runs | p50 | p99 |
| --- | ---: | ---: |
| Raw UDP, blocking | 16.9 (16.6–17.2) | 24 (23–37) |
| Native before, blocking | 41.5 (41.3–42.5) | 67 (62–71) |
| **Native, blocking** | 36.3 (34.4–36.6) | 60 (56–62) |
| Native before, Tokio | 40.6 (39.4–43.4) | 78 (71–79) |
| **Native, Tokio** | 34.1 (33.2–36.3) | 63 (63–72) |
| Quinn, Tokio | 97.5 (94.2–120.6) | 153 (142–208) |

The raw and Quinn rows pool the runs made next to both builds, twice as many. This wins
back what loss repair had cost. It is **not** clearly faster than the version before loss
repair, and the change of p99.9 is within the noise.

### Where the time goes

Pinned to one fast core, ten runs, a 256-byte echo takes 17.4 µs over raw UDP. The same
echo with nothing but AES-256-GCM added takes 20.6 µs, which is a floor for any protocol with
this cipher on this phone. This crate takes 30.5 µs (before: 33.6). Of the 10 µs in between,
only about 2 are protocol work with warm caches: an echo without sockets takes 2.1 µs with its
encryption. The rest appears only when system calls run in between. Counting instructions
one by one showed no hot spot, but a cost that follows the number of taken branches, at
about 13 ns each. That fits a branch predictor that is cold after each system call, but
hardware counters are blocked on this phone, so it is not confirmed.

## Time to the first answer

`load first`: dial through a relay with 25 ms of delay each way, send one message, wait for the
answer. Two runs of 11 dials, medians of each:

| | ms |
| --- | ---: |
| Native | 157, 157 |
| Quinn | 126, 128 |
| **Native, early message** | 107, 108 |
| **Native, early message and token** | 55, 56 |

Without the early message the handshake takes one round trip more than Quinn's, because the
server first sends a cookie. What an early message gives up is in
[protocol.md](protocol.md).

## Throughput and scale

`--example load`, client and server on a thread each, on the two fast cores. CPU covers both
sides, user and kernel. Quinn uses its default transport settings. Builds took turns in
random order.

One reliable stream, 12 runs of 1 s, 24 for Quinn:

| | MB/s, median (range) | CPU µs per MB |
| --- | ---: | ---: |
| Native before, 1200-byte datagrams | 155 (84–163) | 8640 |
| **Native, up to 1452 bytes** | 185 (103–191) | 7250 |
| Quinn, up to 1452 bytes | 165 (78–175) | 9360 |

That is only 12 % more than Quinn. The kernel is the limit: of 7.5 µs per datagram on the
sending thread it takes 4.1, encryption takes 1.0. Sending the same datagrams without
any protocol costs at least 2.8 to 3.0 µs each on this phone.

Where every link has jumbo frames, `max_datagram` can be raised. With 8952 bytes, three
runs gave 303 to 306 MB/s. Quinn varied widely with that setting, from 4 to 106 MB/s, while with
4000 bytes it was **faster**: 255 to 320 MB/s against 255 to 261.

Echoes of 100 bytes, 50 sessions in flight at a time, ten runs, five and two for Quinn:

| Sessions | | Echoes/s, median (range) | CPU µs per echo |
| ---: | --- | ---: | ---: |
| 100 | Native before | 48000 (27200–52500) | 32 |
| 100 | **Native** | 45500 (32400–54600) | 30 |
| 100 | Quinn, all cores | 18100 (9400–18300) | 88 |
| 100 | Raw UDP | 69000 (33100–75700) | 18 |
| 1000 | Native before | 39100 (24100–46000) | 37 |
| 1000 | **Native** | 34200 (25800–46700) | 37 |
| 1000 | Quinn | 5300–15300 | 108–157 |
| 1000 | Raw UDP | 62000 (30700–71300) | 19 |

**The speed work did not help here.** Two sends take 22 of about 31 µs per echo at 100
sessions, and at 1000 sessions each echo also costs an acknowledgement of its own. One pair of
threads on all cores reached 38800 to 52200 echoes per second, four independent pairs 48100
to 64800, since six of the eight cores are slow ones.

The blocking driver does not use batched system calls or larger datagrams. Where the
system lacks them, the Tokio driver sends datagrams one by one. Only Linux on Android was
tested.

### Tried and dropped

* Batches of 44 datagrams instead of 16: 161 against 164 MB/s.
* A thread of its own for sending: 87 to 155 MB/s against 123 to 189, for more CPU time.
* Profile-guided optimization: the instrumented build crashed on this phone.

## Conditions

* Eight-core ARM64 phone, Android, Linux 5.10, Termux, Rust 1.100.1, release profile
  without LTO, IPv4 loopback.
* **The phone was not idle.** The one-minute load average was 17 to 28 on eight cores
  throughout. Clock speed and temperature were not controlled. Runs were restricted to the
  two fast cores where a table does not say otherwise.
* Raw UDP has no security, reliability or congestion control, and its latency sockets are
  connected. The native server uses an unconnected socket, as a server must.
* In the latency test Quinn runs with Velark's endpoint settings and mutual TLS. It uses
  background tasks. The native drivers have none and require continuous polling.
* Every latency reply was compared with its request. Handshakes were excluded.

## Not measured

Real networks, a real path that carries less than 1452 bytes, power use, and Quinn under
the simulated loss above. A comparison under loss is in
[velark-compare](../../velark-compare/README.md).

## Reproduce

```sh
cargo test --release -p velark-native --lib report -- --ignored --nocapture
cargo build --release --locked -p velark-native --examples
target/release/examples/echo 1 50 256
target/release/examples/echo 1 50 1100
target/release/examples/costs
target/release/examples/load bulk 1 12
target/release/examples/load echo 1000 30 3
target/release/examples/load echo 100 200 1 4
target/release/examples/load first 25 11
```
