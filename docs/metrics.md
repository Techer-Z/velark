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
