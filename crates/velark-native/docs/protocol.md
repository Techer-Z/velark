# velark-native protocol and threat model

**Experimental and unaudited.** Nobody outside this repository has reviewed the
protocol or the code. Do not protect anything valuable with it. The wire format
is version 1 and may change without notice.

All integers are big endian. Every datagram is at most 1200 bytes.

## Handshake

`Noise_IK_25519_ChaChaPoly_BLAKE2s`, run by the `snow` crate. The client must
know the server's X25519 key in advance. The server only admits client keys on
its allowlist. Private keys, trust and revocation are the application's job.

```text
client                                             server
INIT  (cookie = 0)            ------------------>  no state, no public-key work
      <------------------------------------------  COOKIE
INIT  (cookie)                ------------------>  verify cookie, Noise message 1,
                                                   allowlist; half-open session
      <------------------------------------------  RESPONSE, Noise message 2
DATA  (PING)                  ------------------>  key confirmation: Connected
```

Setup therefore takes two round trips before the client may send, and the
server reports a session only after the first authentic DATA packet.

| Packet | Layout | Bytes |
| --- | --- | ---: |
| INIT | `01 56 4e 01`, client id (4), random nonce (8), cookie (36), Noise message 1 (96), zero padding | 1200 |
| COOKIE | `02`, client id (4), nonce (8), issue time (4), HMAC-SHA256 (32) | 49 |
| RESPONSE | `03`, client id (4), Noise message 2 carrying the server id (52) | 57 |

* The Noise prologue is `velark-native/1` followed by the first 16 bytes of INIT.
* The cookie MAC covers source IP, port, client id, nonce and issue time. Its key
  is random per process. Cookies live 10 seconds.
* The client retries INIT after 250 ms, doubling, and gives up after 5 seconds.
  A repeated INIT receives the stored response of the same half-open session.

## Transport keys

Noise `Split()` gives one 32-byte value per direction. From it:

```text
secret[0]   = HKDF-Expand(split,     "velark-native/1 traffic" || handshake hash)
secret[n+1] = HKDF-Expand(secret[n], "velark-native/1 update")
key[n]      = HKDF-Expand(secret[n], "velark-native/1 key")     32 bytes
iv[n]       = HKDF-Expand(secret[n], "velark-native/1 iv")      12 bytes
```

HKDF uses SHA-256. Packets are sealed with AES-256-GCM. The nonce is `iv` XOR the
64-bit packet number, right-aligned. The packet number starts at zero and only
increases, and the sealing type is the only code that can assign one.

The epoch is `packet number >> 20`, so keys change after at most 2^20 packets. A
sender also jumps to the next epoch boundary after 120 seconds of key use. No
negotiation is involved. A receiver tries the next epoch's key when a packet
number calls for it, and moves on only if that packet authenticates. It keeps the
previous key for 3 seconds for reordered packets.

## DATA packets

| Offset | Size | Meaning |
| --- | ---: | --- |
| 0 | 1 | `40` |
| 1 | 4 | Receiver's session id |
| 5 | 4 | Low 32 bits of the packet number |
| 9 | n | Encrypted frames |
| 9+n | 16 | Tag. The first 9 bytes are associated data |

The receiver picks the full packet number closest to the next expected one,
rejects duplicates and anything more than 960 behind the highest, and only then
decrypts. The window changes only after the tag verifies.

Senders skip a packet number at random intervals of 256 to 2303 packets. A peer
that acknowledges a skipped number is guessing, and the session ends.

### Frames

| Type | Fields |
| --- | --- |
| `01` PING | none |
| `02` CLOSE | application code (2) |
| `03` ACK | low 32 bits of highest packet (4), delay in µs (4), word count 1 to 4 (1), 64-bit words. Bit `i` of the concatenated bitmap, least significant first, acknowledges `highest - i` |
| `04` PATH_CHALLENGE, `05` PATH_RESPONSE | token (8) |
| `1x` unordered | channel (1), sequence (4), optional fragment index (2) and count (2), optional length (2), bytes |
| `2x` latest | same as unordered |
| `3x` reliable | channel (1), segment number (4), optional length (2), bytes |

Data flag bit 0 means the length field is present. Without it the frame runs to
the end of the packet. Bit 1 means a fragment header follows, or, for reliable
data, that the message continues in the next segment. Other bits must be zero.
Each frame carries at most 1120 bytes, and every fragment but the last carries
exactly that. A malformed frame, an undeclared channel, a mode mismatch or a
window violation ends the session.

A lone message costs 31 bytes on top of UDP: 9 header, 6 frame, 16 tag. An
acknowledgement adds 18 to 42 bytes and usually shares a packet with data.

## Delivery

* **Unordered** messages are never retransmitted. Up to four may be in
  reassembly per channel, and a fifth evicts the oldest.
* **Latest** messages replace queued older ones, except one already partly sent.
  The receiver drops anything not newer than the last delivery.
* **Reliable** channels number their segments independently. The sender may have
  `window` segments beyond the oldest unacknowledged one. A gap delays only its
  own channel.

Both peers need identical channel settings, agreed out of band.

Channels share one congestion controller and are served in strict priority
order. A busy high-priority channel can therefore starve the rest.

## Address changes

A client may move to another address, by choice or because a NAT forgot it. The
session, its keys and its reliable data survive.

1. The client sends from the new address. After a deliberate move it sends at once.
2. The server sees an authentic packet, newer than all before, from an unknown
   address. It processes the packet, keeps sending to the old address, and sends
   PATH_CHALLENGE with a random token to the new one.
3. The client answers with PATH_RESPONSE carrying the same token.
4. If the answer arrives from the challenged address, the server switches. It
   resends unacknowledged reliable segments at once, without treating them as
   congestion. A new IP address also resets the RTT and congestion estimates.

Path frames are not acknowledged. Each further packet from the unproved address
earns another challenge with the same token. The server remembers one unproved
address per session. A challenge is 34 bytes and the smallest packet that can
cause one is 26 bytes.

Only the accepting side follows an address change. A client accepts packets only
from the server address it dialed, and a half-open session cannot move. During
the handshake a moved client starts again without its cookie.

The socket drivers offer `rebind`. A client bound to port 0 also rebinds by
itself after one second without any reply it was owed, with backoff up to eight
seconds. An idle client notices only when its next keepalive goes unanswered.

## Loss, congestion and pacing

These follow RFC 9002: smoothed RTT, three-packet and 9/8-RTT loss thresholds,
probe timeouts with backoff, and NewReno with a ten-packet initial window. Two
differences aim at lower delay. The window stops growing while queueing delay
exceeds 30 ms over the 10-second minimum RTT. Pacing lets bursts of ten packets
or 2 ms of data through and does not apply while fewer than ten packets are in
flight, so request and response traffic never waits for it. All
channels, reliable or not, obey the window. ACK-only and CLOSE packets do not.

Receivers acknowledge every eighth packet, after 5 ms, or at once when a packet
arrives out of sequence.

## Threat model

Assumed attacker: reads, drops, delays, reorders, replays, forges and spoofs any
packet. Long-term private keys, the OS random source and both hosts are trusted.

| Threat | Response |
| --- | --- |
| Reading or changing traffic | AEAD over payload and header |
| Impersonation | Noise IK mutual authentication with pinned keys |
| Later theft of static keys | Ephemeral Diffie-Hellman protects past sessions once both ephemerals are erased |
| Replay | Monotonic packet numbers and a sliding window; INIT cannot carry data |
| Nonce reuse | Counter owned by the sealer, consumed before use, never reset |
| Spoofed-source floods | Stateless cookie first; replies at most 5 % of the request |
| Memory exhaustion | Caps on sessions, half-open sessions, channels, windows, queues and reassembly. `Config::receive_memory_per_session` gives the payload bound |
| CPU exhaustion by handshake | Cookie first, then a global rate limit |
| Optimistic ACKs | Random skipped packet numbers |
| Redirecting a session with copied packets | A new address must return a token before it receives anything else |
| ICMP forgeries | Ignored; only the idle timeout ends a silent session |

### Known gaps

* No audit, no formal analysis, no fuzzing campaign beyond the seeded tests.
* X25519 only. Recorded traffic is exposed to a future quantum attacker.
* Rekeying is a one-way ratchet. It limits key use and protects earlier epochs,
  but an attacker who steals a live secret can follow the session. Reconnect to
  get fresh Diffie-Hellman keys.
* `ring` does not promise to erase expanded AES keys from memory, and `snow` keeps
  its own copies until the handshake state is dropped.
* Session ids and packet numbers are in the clear, so an observer can link
  packets, count them and see timing and sizes. There is no padding.
* A client's identity is encrypted to the server's static key. Theft of that key
  exposes the client identities in recorded handshakes.
* Reordering by three or more packets counts as loss, as in RFC 9002. Links with
  heavy jitter or random loss therefore see a small congestion window, and
  low-priority channels suffer first.
* An attacker on the path can still redirect encrypted traffic by rewriting
  addresses in both directions, as with any router. Racing copies of a client's
  packets from a forged address can delay a genuine move.
* Session ids do not change when a client moves, so an observer of both networks
  can link them.
* A server cannot move, and an outage longer than the idle timeout ends the session.
* Moves were tested on loopback and through a simulated NAT, not on a phone
  switching between Wi-Fi and mobile data.
* The handshake rate limit is global, so an attacker with many real addresses can
  delay new sessions. An accepted handshake also runs on the thread that serves
  existing sessions and delays them by its public-key work.
* CLOSE is sent once. If it is lost the peer waits for its idle timeout.
* Datagram size is fixed at 1200 bytes. There is no path MTU discovery or ECN.
* Congestion control was tested in simulation only, not against competing
  traffic on real networks. The delay limit makes it yield to loss-based flows.
* A failed socket send is treated as packet loss, because its destination may be
  spoofed. A blocked or missing network therefore appears as a timeout.
