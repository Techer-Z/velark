# velark-interop

A test client written from the [ordinary protocol](../velark-native/docs/protocol.md)
before reading the engine. It exchanges datagrams with a real in-memory
`Endpoint`. Only the tests depend on the engine. Never use these fixed keys on
a network.

The harness drives retries, acknowledgements and key changes explicitly. Channel
1 is unordered, 2 latest and 3 reliable with a receive window of 64. The client
sends one reliable message at a time. Tests use the base datagram size, turn off
repair and end before periodic packet skips. They omit early data, fragmentation,
migration, congestion control and socket I/O.

## Fixed vectors

Run `cargo test -p velark-interop` and `cargo test -p velark-native --test interop`.
The native integration test compiles the private packet codec directly so no
engine API for setting keys is needed.

* [init.txt](vectors/init.txt) gives the client static, client ephemeral and
  server static private keys, then the first 148 bytes of INIT. Append 1052
  zero bytes. The client checks this byte for byte before sending it to
  `Endpoint`. The server generates its own ephemeral key for the reply.
* [data.txt](vectors/data.txt) starts with a directional Noise split value
  and final handshake hash, independent of INIT. Each following row gives the
  full packet number, plaintext frames and sealed packet in hex. The receiver
  id is `74657374`. Both codecs seal and open each row in order.

## What the first implementation needed clarified

* Ordinary retry keeps Noise message 1 and replaces only bytes 16 through 51.
  INIT version 3 really does use the version 2 prologue. The source IP
  encoding in the MAC and issue time origin were missing.
* The first split is for client traffic. Traffic and update secrets are
  32 bytes each.
* Packet references start at zero and ties round down. The old replay rule
  allowed one extra packet. The sender counts from one past its last ACK.
* Long ACK words are individually big endian, newest first. Short ACKs
  need a backward search across key changes and a limit on reordering.
  LAZY itself requests an ACK.
* Channel counters start at zero. Reliable numbers expand near the next
  missing segment, unreliable near the newest seen. Both widths wrap.
  The reliable window includes its base and unordered uses 960 positions.
* The high bit of a two-byte length marks the big-endian form.
