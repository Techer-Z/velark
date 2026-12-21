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
