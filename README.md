# Velark

Velark is a planned Rust UDP client library and custom wire protocol for multiplayer games, interactive video, voice, and other real-time applications.

**Status — early prototype.** The Rust crate includes a `LatestSequence` tracker for ignoring duplicate and late updates on a single stream. Run `cargo test` to try the ordering tests. Networking and encryption are still planned.

## The design question

What should happen when a packet arrives late? A game may already have a newer position for the same player. A video frame may have missed its playback deadline. A lobby message may still need to arrive in order.

Velark aims to let an application make that decision per channel while sharing a connection and a bandwidth budget.

| Example traffic | Proposed delivery policy | What to do under pressure |
| --- | --- | --- |
| Player positions | Sequenced, latest value per entity | Replace queued updates with newer ones |
| Voice packets | Deadline-based, unordered | Drop audio that would miss playback |
| Interactive video | Prioritized, deadline-based | Favor decodable frames and limit repair traffic |
| Lobby events | Reliable, ordered within the channel | Apply backpressure without blocking position updates |

## Design goals

- **Configurable delivery.** Provide game and streaming presets, then expose channel priorities, deadlines, ordering, retransmission limits, and queue sizes.
- **Predictable latency.** Bound send and receive queues. Pace traffic across channels and adapt to congestion. Expose queue time, loss, jitter, and deadline misses to callers.
- **Security by default.** Require authenticated encryption and peer authentication. Build on established cryptographic protocols and maintained Rust libraries. Keep custom protocol work focused on framing, scheduling, and delivery.
- **Resilience.** Plan for replay protection, address validation, limits on unauthenticated work, bounded reassembly, and fuzz testing of packet parsers.
- **Integration.** Start with a portable Rust API and a reference peer for interoperability tests. Consider RakNet compatibility later as a separate project milestone.

## How we'll measure latency

The performance goal is to beat existing real-time transports on useful delivery latency at comparable bandwidth and quality. A fast median can hide long stalls, and dropping more packets can make latency figures look better.

1. Replay the same game and media traces through Velark, raw UDP, QUIC DATAGRAM, and comparable open-source transports such as ENet. Match delivery guarantees where possible and document differences.
2. Vary round-trip time, jitter, reordering, burst loss, and available bandwidth. Include a test where video saturates the link while game input continues.
3. Report application-to-application latency at p50, p95, and p99 alongside delivery rate, deadline misses, goodput, wire bytes, CPU, and peak memory. Use synchronized clocks for one-way measurements.
4. Publish the harness, configurations, versions, and raw results. Treat raw UDP as an overhead baseline and distinguish transport measurements from full streaming pipelines.

## First milestones

- [ ] Define the threat model, channel semantics, and measurable latency budgets.
- [ ] Specify version negotiation, packet framing, and connection lifecycle.
- [ ] Build a minimal Rust client and reference peer with one authenticated datagram channel.
- [ ] Add a reproducible benchmark harness before expanding delivery modes.
- [ ] Test mixed workloads, malformed packets, and resource limits before a public release.
