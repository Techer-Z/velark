# Loopback latency

At the median, an encrypted 256-byte echo over Tokio took 30.4 µs. Raw UDP took
18.8 µs and Quinn 105.6 µs. The native transport therefore added 11.6 µs to raw
UDP where Quinn added 86.8 µs. It did not match raw UDP.

## One task

Client and server alternate on one thread, as in the repository's `latency`
example. No thread has to be woken, so this isolates protocol and system-call
work. Round-trip microseconds, 50000 samples per row.

| 256 B payload | p50 | p95 | p99 | p99.9 |
| --- | ---: | ---: | ---: | ---: |
| Raw UDP, Tokio | 18.77 | 25.85 | 68.92 | 179.08 |
| **Native, Tokio** | 30.39 | 41.85 | 97.23 | 320.62 |
| Quinn | 105.61 | 167.08 | 341.77 | 918.46 |
| Velark over Quinn | 108.69 | 171.38 | 303.31 | 810.69 |
| Raw UDP, blocking | 16.61 | 17.77 | 61.54 | 177.15 |
| **Native, blocking** | 33.46 | 39.92 | 94.15 | 317.54 |

| 1100 B payload | p50 | p95 | p99 | p99.9 |
| --- | ---: | ---: | ---: | ---: |
| Raw UDP, Tokio | 19.69 | 28.39 | 63.69 | 187.69 |
| **Native, Tokio** | 36.62 | 50.15 | 134.15 | 490.08 |
| Quinn | 127.92 | 231.00 | 608.62 | 2161.54 |
| Velark over Quinn | 133.92 | 247.62 | 612.85 | 2381.85 |
| Raw UDP, blocking | 17.00 | 18.46 | 52.62 | 180.31 |
| **Native, blocking** | 36.08 | 42.54 | 104.00 | 413.92 |

## Server on its own thread

Each direction now includes waking a thread, which dominates on a busy phone.

| 256 B payload | p50 | p95 | p99 | p99.9 |
| --- | ---: | ---: | ---: | ---: |
| Raw UDP, Tokio | 176.69 | 509.54 | 960.23 | 4082.46 |
| **Native, Tokio** | 225.23 | 592.08 | 1041.85 | 4418.23 |
| Quinn | 456.38 | 1042.08 | 1656.31 | 5258.23 |
| Velark over Quinn | 471.38 | 1055.15 | 1590.23 | 5111.69 |
| Raw UDP, blocking | 67.61 | 163.46 | 348.69 | 1272.54 |
| **Native, blocking** | 79.77 | 229.77 | 489.54 | 1779.31 |

| 1100 B payload | p50 | p95 | p99 | p99.9 |
| --- | ---: | ---: | ---: | ---: |
| Raw UDP, Tokio | 166.38 | 464.92 | 770.46 | 1820.31 |
| **Native, Tokio** | 209.31 | 517.31 | 811.62 | 1930.69 |
| Quinn | 366.15 | 893.85 | 1245.00 | 2431.15 |
| Velark over Quinn | 379.38 | 916.00 | 1305.23 | 2670.69 |
| Raw UDP, blocking | 54.08 | 146.15 | 283.46 | 851.38 |
| **Native, blocking** | 70.15 | 201.77 | 383.15 | 1035.38 |

## Conditions

* Eight-core ARM64 phone, Android, Linux 5.10, Termux, Rust
  1.100.1, release profile without LTO, IPv4 loopback.
* **The phone was compiling other software throughout.** The one-minute load
  average was 17 to 23 on eight cores. Tails reflect that load and vary between
  runs. Clock speed, temperature and core placement were not controlled.
* Five runs, each with fresh connections and 50 rounds. In every round each
  transport did 20 discarded and 200 measured echoes, in shuffled order.
* One-task 256 B medians varied little between runs: 30.15 to 30.46 µs native
  and 103.69 to 108.31 µs Quinn. With threads they ranged from 199 to 240 µs and
  398 to 505 µs.
* Every reply was compared with its request. Handshakes were excluded.

Differences between the contenders:

* Raw UDP has no security, reliability or congestion control, and both of its
  sockets are connected. The native server uses an unconnected socket, as a
  server with many clients must.
* Quinn runs with Velark's endpoint settings and mutual TLS. It uses background
  tasks, which let an application stop polling. The native drivers have none and
  require continuous polling.
* The native benchmark copies each message into an application buffer. Quinn
  hands over the received buffer without a copy.

## Independent repeat

A second session repeated the 256-byte test after review fixes to the socket
drivers, with two runs instead of five. It was slower overall, and the ratio to
Quinn was smaller. The load average was 22 to 27.

| p50 / p99, 256 B | One task | Server on its own thread |
| --- | ---: | ---: |
| Raw UDP, Tokio | 22.46 / 56.08 | 223.69 / 893.23 |
| **Native, Tokio** | 41.46 / 93.92 | 265.23 / 1050.15 |
| Quinn | 122.15 / 253.46 | 481.92 / 1507.46 |
| Velark over Quinn | 126.15 / 229.85 | 493.85 / 1411.92 |

## Where the remaining time goes

`--example costs`, last run, nanoseconds:

| Step | Cost |
| --- | ---: |
| Raw UDP send plus receive, connected, 256 B | 7966 |
| Raw UDP send plus receive, unconnected, 305 B | 9065 |
| Full protocol echo without sockets, 256 B (two seals, two opens) | 2068 |
| Full protocol echo without sockets, 1100 B | 4254 |
| Protocol echo over blocking sockets, 256 B | 28696 |

Protocol computation is about 2 µs of an echo when caches are warm. The sum of
two raw exchanges and that work is near 20 µs, yet the real echo takes about 28.
Interleaved timing showed both the system calls and the protocol code running
slower when they alternate, which suggests cache eviction. No hardware
profiler was available to confirm it.

Two changes came out of these measurements: compact bookkeeping per sent packet,
and fewer clock reads. A build with fat LTO and one codegen unit was about 3 %
faster in a small comparison and is left to the final application.

## Not measured

Real networks, bulk throughput against Quinn, power use, many simultaneous
sessions, and mixed traffic on sockets. Batched system calls (GSO, GRO,
`recvmmsg`) are not implemented. Loss, reordering and queueing were tested only in
simulation.

## Reproduce

```sh
cargo build --release --locked -p velark-native --examples
target/release/examples/echo 5 50 256
target/release/examples/echo 5 50 1100
target/release/examples/costs
```
