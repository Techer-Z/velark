# Loopback latency

Velark and direct Quinn had similar median round-trip times on this device. Velark had a higher p99. The largest difference occurred in the second run, so isolating the cause needs more measurements.

## Pooled round-trip time in microseconds

| Transport | Samples | p50 | p95 | p99 |
| --- | ---: | ---: | ---: | ---: |
| Raw UDP | 3000 | 18.461 | 38.231 | 46.461 |
| Quinn DATAGRAM | 3000 | 99.923 | 124.000 | 142.461 |
| Velark latest | 3000 | 99.924 | 137.153 | 268.230 |

## Variation between runs

| Run | UDP p99 (µs) | Quinn p99 (µs) | Velark p99 (µs) |
| --- | ---: | ---: | ---: |
| 1 | 46.462 | 135.923 | 145.154 |
| 2 | 52.000 | 139.616 | 378.154 |
| 3 | 38.231 | 154.692 | 139.000 |

The test used commit `1ff8cc0`, Rust 1.100.1 in Termux on aarch64 Android, a release build and a single-thread Tokio runtime. Each of three runs used IPv4 loopback, one outstanding 256-byte application payload at a time, 50 discarded warmup exchanges and 1000 measured echoes per transport. All measured echoes returned with the expected bytes. The handshake was excluded. Pooled percentiles use nearest ranks across 3000 samples per transport.

Raw UDP omits authentication and congestion control. Quinn and Velark share endpoint settings. Direct Quinn returns the received buffer, while Velark constructs a new framed reply. The comparison includes those differences. The fixed order was UDP, Quinn, then Velark. System load and device temperature were uncontrolled. No simulated loss, bandwidth pressure, screen capture, codecs, rendering or internet path were involved.

## Reproduce

```sh
cargo build --release --locked --example latency
for i in 1 2 3
do
  target/release/examples/latency --csv > "run$i.csv" || exit 1
  sleep 1
done
```

CSV columns are transport, sample index and round-trip nanoseconds. This command prints the three pooled nearest ranks in microseconds for Velark. Substitute `udp` or `quinn` to inspect the baselines.

```sh
awk -F, '$1 == "velark" {print $3}' run[123].csv | sort -n |
  awk 'NR == 1500 || NR == 2850 || NR == 2970 {print $1 / 1000}'
```

[Issue #10](https://github.com/YVL113/velark/issues/10) tracks broader comparison work. Include randomized run order, sustained mixed traffic and controlled network impairment before drawing conclusions about gaming or call latency.
