# Reading Velark measurements

Use a separate metrics instance per connection or channel as appropriate. Sample at the same interval for each implementation.

| Metric | Scope | Interpretation |
| --- | --- | --- |
| Path | QUIC path | RTT estimate, congestion window, path MTU and transport packet loss |
| Delivery | Receiver | Accepted application bytes after stale and malformed frames are filtered |
| Gaps | One monotonically sequenced source | Forward skips, including source drops and reordered packets |
| Jitter | One ordered source | Smoothed difference between sending and arrival intervals |
| Admissions | Calls to queue push | Incoming work only. Track purges of previously queued data separately |
| Deadlines | Expected application samples | Record missing delivery as None when the budget expires |
| Latencies | Recent completed samples | Nearest-rank p50, p95 and p99 over the configured number of observations |

UDP byte counters include the QUIC handshake and control traffic. They exclude IP and UDP headers. A missing sequence may arrive later. QUIC packet loss also covers reliable streams. Use an application acknowledgment or receiver logs to count delivered messages.

Use a shared monotonic clock on loopback. Across machines measure round trips or record synchronization uncertainty with one-way results. Never substitute half of a round trip for measured one-way latency. Include loss, goodput, sample count and deadline misses alongside percentiles.

## Repeatable impairment replay

Run `cargo run --locked --example replay` for a CSV of three fixed scenarios. The example serializes 1,000 alternating state and voice messages at 5 ms intervals, starting with state. Each payload is 128 or 480 bytes plus the six-byte header. A virtual FIFO charges serialization time rounded up to microseconds and rejects work that would finish more than 30 ms after submission. Propagation adds 5 ms. The fast link has 1,000,000 bytes/s of capacity and the bottleneck has 40,000 bytes/s.

The impaired traces drop the first five source identifiers per hundred after serialization, if admitted. Fixed delay spikes reorder messages. Velark then applies channel permissions and freshness checks in simulated arrival order. Each message falls into exactly one of five groups, queue drop, link loss, stale, late or useful. The p99 includes late arrivals but excludes rejected and missing packets. The profile lifetimes serve as end-to-end budgets for this experiment only.

This is an application model. It excludes QUIC packets, congestion response, TLS, device scheduling and real link behavior. Use it to reproduce handling of late and reordered traffic. It cannot establish production performance.

Expected output for the fixed trace

```csv
scenario,offered,queue_drop,link_loss,stale,late,useful,accepted_p99_us
clear,1000,0,0,0,0,1000,5486
jitter_loss,1000,0,50,57,60,833,60486
bottleneck,1000,225,41,57,34,643,88750
```
