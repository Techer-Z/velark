# Benchmarks

Two kinds of measurement: a deterministic simulation of lossy networks, and
latency, throughput and scale on a phone's loopback. **Nothing here was measured on
a real network.** "Before" is the first version of this crate, "after" the version
with loss repair and batched system calls.

In short:

* With 5 % random packet loss, 0.00 to 0.06 % of voice messages missed their deadline.
  Before it was 5 to 59 %. No session died and no reliable event was lost.
* That costs bandwidth: up to 1.7 times the payload at 5 % random loss and up to 2.3
  times in the worst cases, against 1.07 without loss.
* Bulk throughput roughly doubled to 89–131 MB/s, next to 106–129 for Quinn.
* A single encrypted echo got about 6 to 9 µs **slower**. At 256 bytes it adds 16 to 24 µs to
  raw UDP, where Quinn adds 76 to 96 µs.

## Loss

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

Client and server take turns with one 256-byte or 1100-byte echo. "One task" runs both on one
thread and isolates protocol and system calls. "Two threads" adds waking a thread,
which dominates on a busy phone. Round-trip microseconds, the range over three runs of
2400 samples. Transports were interleaved in shuffled order, and the old and new
builds took turns.

| 256 B | One task p50 | One task p99 | Two threads p50 | Two threads p99 |
| --- | ---: | ---: | ---: | ---: |
| Raw UDP, blocking | 16.3–16.7 | 21–62 | 45–71 | 227–823 |
| **Native, blocking** | 32.3–37.9 | 49–91 | 57–73 | 259–1840 |
| Raw UDP, Tokio | 18.8–19.3 | 37–155 | 82–146 | 541–1891 |
| **Native, Tokio** | 35.4–43.0 | 77–133 | 86–141 | 618–1467 |
| Quinn, Tokio | 94.5–115.1 | 146–661 | 210–298 | 1011–2889 |

| 1100 B | One task p50 | One task p99 | Two threads p50 | Two threads p99 |
| --- | ---: | ---: | ---: | ---: |
| Raw UDP, blocking | 16.4–17.0 | 22–24 | 43–81 | 190–295 |
| **Native, blocking** | 37.0–40.0 | 54–70 | 62–74 | 347–378 |
| Raw UDP, Tokio | 19.3–19.5 | 32–55 | 146–207 | 638–786 |
| **Native, Tokio** | 41.5–43.4 | 76–81 | 143–278 | 708–952 |
| Quinn, Tokio | 94.8–101.0 | 141–147 | 271–425 | 1005–1683 |

**Loss repair made a single echo about 6 µs slower.** One-task p50, before and after:

| | Before | After |
| --- | ---: | ---: |
| 256 B, blocking | 30.2–30.9 | 32.3–37.9 |
| 256 B, Tokio | 29.9–33.0 | 35.4–43.0 |
| 1100 B, blocking | 32.9–34.4 | 37.0–40.0 |
| 1100 B, Tokio | 35.0–36.3 | 41.5–43.4 |

Three later runs of the final code gave 37.0–39.4 µs blocking and 36.5–49.2 µs with Tokio
at 256 B, against 29.5–30.5 and 31.7–32.3 before.

An echo without sockets went from 2.06 to 2.38 µs at 256 B. The rest of the increase
appears only when system calls run in between. Evicting data barely mattered in
experiments and the cost followed the amount of code executed, which points at the
instruction cache. Hardware profiling is blocked on this phone, so that is not
confirmed. `repair(false)` recovers one to two microseconds.

## Throughput and scale

`--example load`, client and server on a thread each. CPU covers both sides, user and
kernel. Quinn uses its default transport settings and larger packets where the path
allows, while this crate always sends 1200 bytes. Old and new builds took turns.

One reliable stream, eight runs of 2 s of the final code:

| | MB/s | CPU µs per MB |
| --- | ---: | ---: |
| Native before | 62–67 | 20500–22000 |
| **Native after** | 89–131 | 10600–13900 |
| Quinn | 106–129 | 11900–13700 |

Loopback speed varies with what else the phone does. Runs of the same code reached 145 MB/s
at a quieter time.

Echoes of 100 bytes, 50 sessions in flight at a time, three runs. Raw UDP has no sessions
and shows the floor.

| Sessions | | Echoes/s | CPU µs per echo |
| ---: | --- | ---: | ---: |
| 100 | Native before | 35000–46100 | 31–38 |
| 100 | **Native after** | 33600–46800 | 34–41 |
| 100 | Quinn | 17500–21400 | 79–93 |
| 100 | Raw UDP | 41800–56600 | 23–29 |
| 1000 | Native before | 21700–23500 | 61–65 |
| 1000 | **Native after** | 31000–38400 | 39–46 |
| 1000 | Quinn | 12700–14300 | 115–130 |
| 1000 | Raw UDP | 41700–60400 | 26–34 |

With a single session the wake-up of the other thread dominates. In six interleaved
pairs the new version was about 9 % slower, with a median of 4220 echoes per second
instead of 4630.

The gains come from GSO, `recvmmsg` and a compact list of session timers. The blocking
driver does not use batched system calls. Where the system lacks them, the Tokio
driver sends datagrams one by one. Only Linux on Android was tested.

## Conditions

* Eight-core ARM64 phone, Android, Linux 5.10, Termux, Rust 1.100.1, release profile
  without LTO, IPv4 loopback.
* **The phone was not idle.** The one-minute load average was 17 to 28 on eight cores
  throughout. Clock speed, temperature and core placement were not
  controlled. An independent repeat of the earlier version was slower overall: 41.5 µs
  native, 22.5 raw UDP and 122.2 Quinn at 256 B on one task.
* Raw UDP has no security, reliability or congestion control, and its latency sockets are
  connected. The native server uses an unconnected socket, as a server must.
* In the latency test Quinn runs with Velark's endpoint settings and mutual TLS. It uses
  background tasks. The native drivers have none and require continuous polling.
* Every latency reply was compared with its request. Handshakes were excluded.

## Not measured

Real networks, power use, packets larger than 1200 bytes, and Quinn under the simulated
loss above.

## Reproduce

```sh
cargo test --release -p velark-native --lib report -- --ignored --nocapture
cargo build --release --locked -p velark-native --examples
target/release/examples/echo 1 12 256
target/release/examples/echo 1 12 1100
target/release/examples/costs
target/release/examples/load bulk 2 4
target/release/examples/load echo 1000 8 3
```
