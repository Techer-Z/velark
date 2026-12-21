# Mixing real-time traffic

These presets set local queue lifetimes. They are starting points for experimentation. Select an application budget using measurements on the target network.

| Example channel | Profile | Lifetime | Payload |
| --- | --- | --- | --- |
| 1 | GAME_STATE | 50 ms | Independent absolute snapshot |
| 2 | CURSOR | 16 ms | Absolute pointer position |
| 3 | VOICE | 40 ms | One encoded audio unit |
| 4 | VIDEO | 80 ms | An unordered fragment with a media header |

Use a separate reliable stream for start, stop, button transitions and codec changes. Negotiate channel meanings first. Validate the peer certificate, then select a per-peer Map and call recv_checked. An empty map denies every datagram. A map only checks channel and mode. Validate payload types and permissions in the application. The basic recv method skips this policy.

Build a Pending with the capture instant. Push it into a Queue with explicit slot and payload limits. Send a bounded batch with Sender::flush. Sleep until wake_after or earlier incoming work. Use Pacer::for_datagrams to allow full frames. Rates count Velark bytes before QUIC overhead. QUIC congestion control is still active.

Queue selection and expiration scan the queue. Use small queues. Strict priority can starve video, so use deadline ordering or separate quotas under sustained interactive load. Local acceptance cannot guarantee delivery. Keep one sender and one receiver per connection to preserve sequence state.
