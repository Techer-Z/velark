# Velark v1 datagrams

One QUIC DATAGRAM contains one Velark frame. Negotiate ALPN `velark/1` first.

| Offset | Size | Meaning |
| --- | --- | --- |
| 0 | 1 | High nibble version 1, low nibble 0 unordered or 1 latest |
| 1 | 1 | Logical channel 0 through 255 |
| 2 | 4 | Unsigned sequence, most significant byte first |
| 6 | 0–1100 | Application bytes, also limited by negotiated path capacity |

For example, `11 03 01 02 03 04 6f 6b` carries `ok` on latest channel 3 with sequence 16909060. An empty unordered message on channel zero starts at `10 00 00 00 00 00`.

Reject unknown versions, unknown modes, truncation and oversized frames. Use one mode per channel per direction. The receiver accepts the first latest update, then only forward differences from 1 through 2147483647 modulo 2^32. Reset history on a new connection. Keep reordered updates within that half range. Unordered traffic bypasses this filter. Neither mode retransmits losses.

Authenticate the connection and validate application permissions before acting on bytes. Sequence numbers only enforce freshness within a channel.
## Optional media payload

Use unordered delivery on a dedicated channel. Encode a 32-bit frame number, 32-bit capture timestamp, 16-bit zero-based part index and 16-bit total count, all big endian. Append 1 through 1088 bytes of encoded media. All parts in a frame share the same number, timestamp and count. Agree on codec, sample rate and timestamp origin out of band.

The latest-frame reassembler accepts at most 256 parts, or 278528 bytes of payload per channel. Reconstruction temporarily needs a second buffer of the same size. Budget for all active channels and peers. A newer frame supersedes an incomplete older one. Use this for independently decodable frames. Inter-frame codecs need application handling for missing references.

Run expire regularly during silence. The local timer begins with the first part. It does not measure time in transit. The sample clock counts frames per channel, so 480 stereo frames at 48 kHz advance it by 480 ticks. Use a separate playout buffer for audio that needs several pending frames.
## Reliable control streams

Start each unidirectional QUIC stream with one channel byte. Follow with zero or more records. Each record starts with a big-endian unsigned 16-bit length in bytes, followed by exactly that many bytes. Zero is valid. Lengths above 16384 terminate the reader. For example, `03 00 02 6f 6b` sends `ok` on channel 3.

Ordering holds within a stream. Repeated channel labels on different streams imply no shared order. Assign each reader its own task with an authorization check and a bounded deadline. Limit simultaneous tasks and close peers that repeatedly stall. Use accept_until and recv_until with absolute Tokio deadlines. Cancelling a pending write or read can consume part of a record. Discard that stream and start another.

A successful finish queues the end of a stream. Keep the connection alive until the application acknowledges important actions. Use transaction identifiers to deduplicate retries. Never send non-idempotent input as blind repeated datagrams.
