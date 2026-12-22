# Velark

Velark is an experimental Rust library for games, voice, interactive video and remote desktop traffic. It runs a custom application protocol over QUIC on UDP. A single connection carries time-sensitive datagrams alongside reliable control streams.

**Prototype status.** The client and reference listener run over real UDP. The included demos use synthetic data on loopback. Velark has no independent security audit or established performance advantage over other transports.

## Run it locally

Use a current stable Rust toolchain with Cargo. The examples generate temporary localhost identities in memory and require no external server.

```sh
cargo test --locked
cargo run --locked --release --example realtime
cargo run --locked --release --example latency
cargo run --locked --release --example reconnect
```

The [real-time example](examples/realtime.rs) sends position snapshots, synthetic mono audio, two-way video payloads and desktop controls. Its final exercise queues audio, video and a cursor update together. The cursor goes first. The example never captures media or injects OS input.

## Choose delivery per channel

| Workload | Delivery | Behavior under pressure |
| --- | --- | --- |
| Game state and absolute pointers | Latest | Replace unsent state and ignore old sequence numbers |
| Voice and independent video frames | Unordered | Apply deadlines and share a reassembly budget across channels |
| Lobby messages and button transitions | Ordered streams | Use separate streams and enforce read and write deadlines |

Each direction supports 256 datagram channels. The six-byte Velark header leaves up to 1100 application bytes subject to path capacity. Applications can choose priorities, lifetimes, queue sizes, pacing and channel permissions. QUIC handles congestion control and transport encryption.

## Integrate

1. Configure a client and listener with distinct identities and explicit trust roots. Check the peer certificate against application policy.
2. Call `session::split` once per connection. Define a `profile::Map` and use `recv_checked` to restrict incoming datagram channels and modes. Use `ControlPolicy::accept_until` to authorize reliable streams and limit message sizes and counts. Validate application payloads separately.
3. Use `Sender::send` for immediate datagrams, `send_until` for bounded local admission, or a `Queue` and `Pacer` for mixed workloads. A successful send cannot guarantee remote delivery.
4. Measure useful delivery with receiver counters and latency samples. Track missing and expired work alongside p95 and p99.
5. Use `recovery` to replace lost connections. See the [reconnect guide](docs/recovery.md).

Read the [channel guide](docs/profiles.md), [wire specification](docs/wire.md), [measurement notes](docs/metrics.md) and [security model](SECURITY.md). Build the API reference with `cargo doc --locked --no-deps`.

## Performance and remaining work

The [Termux loopback experiment](docs/loopback.md) interleaves transports in random order. Velark added a few microseconds to the median of direct Quinn, about 110 µs, with no consistent p99 difference. Raw UDP took about 19 µs. These numbers cover small sequential echoes on one busy device. They replace an earlier result whose p99 gap came from the measurement order.

The [transport comparison](crates/velark-compare/README.md) runs the experimental `velark-native` engine against Quinn, ENet and plain UDP on lossy paths.

Before a release, follow [security validation](https://github.com/YVL113/velark/issues/9) and [realistic network comparisons](https://github.com/YVL113/velark/issues/10). Applications still need their own codecs, audio loss concealment, authorization, connection discovery and network traversal. RakNet compatibility is deferred.

## License

[MIT](LICENSE)
