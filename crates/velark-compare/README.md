# velark-compare

Sends the same game traffic over several transports at once. Each has its own local
relay with the same delay and random sequence of losses.

Run from the workspace root on an idle machine. The arguments are seconds per run,
runs per path and an optional substring of the path name. The defaults are 30 seconds,
5 runs and all paths.

```sh
cargo run --locked --release -p velark-compare -- 40 5
cargo run --locked --release -p velark-compare -- 30 5 "5 % loss, 40 ms RTT"
```

## What the rows compare

Every row sends 120 bytes of voice every 20 ms and a 40-byte event every 50 ms.
The same clock measures age from message creation to delivery. Voice counts as
missed after 150 ms, even if a repair delivers it later. Each run allows three
seconds for final repairs.

* Raw UDP sends each message once or repeats the previous two of the same kind.
  Neither mode guarantees delivery or encrypts traffic.
* velark-native uses unordered voice with a deadline and reliable events.
  Quinn uses datagrams or one stream per voice message and one stream for events.
  Both transports encrypt traffic.
* ENet sends unreliable or reliable voice on a channel separate from reliable
  events. ENet has no encryption.
* **KCP, reliable** uses the Rust `kcp` crate in message mode. Voice and events
  use separate ordered conversations on one UDP socket. A missing voice message
  holds up later voice but leaves events free to arrive. Both ends use nodelay 1,
  a 10 ms interval, fast resend after 2 later acknowledgements and no congestion
  window. They flush data and acknowledgements immediately. KCP has no encryption.

The relay counts both directions before dropping packets, including acknowledgements,
retransmissions and 28 bytes of IPv4 and UDP headers per datagram. KCP has no
handshake, so counting and loss start before its first message.

## Results

5 runs of 40 s: median, and the worst run in brackets. Voice: 120 B every 20 ms, useless after
150 ms. Events: 40 B every 50 ms, reliable and ordered. Measured on virtual machines of GitHub
with 4 cores and Linux, one path on each, all transports at once.

| Transport | Voice missed % | Voice p99 ms | Event p50 ms | Event p99 ms | Event p99.5 ms | Events lost | Wire / payload |
|---|--:|--:|--:|--:|--:|--:|--:|
| **no loss, 10 ms RTT** | | | | | | | |
| raw UDP | 0.00 (0.00) | 5.2 (5.2) | 5.1 (5.1) | 5.2 (5.2) | 5.2 (5.2) | 0 | 1.29 |
| raw UDP, last 3 in each packet | 0.00 (0.00) | 5.2 (5.2) | 5.1 (5.1) | 5.2 (5.2) | 5.2 (5.2) | 0 | 3.29 |
| velark-native | 0.00 (0.00) | 5.2 (5.2) | 5.1 (5.1) | 5.2 (5.2) | 5.2 (5.2) | 0 | 1.84 |
| Quinn, datagrams | 0.00 (0.00) | 5.2 (5.2) | 5.1 (5.1) | 5.2 (5.2) | 5.2 (5.2) | 0 | 1.85 |
| Quinn, stream per message | 0.00 (0.00) | 5.2 (5.2) | 5.1 (5.1) | 5.2 (5.2) | 5.2 (5.2) | 0 | 1.89 |
| ENet, unreliable | 0.00 (0.00) | 5.2 (5.2) | 5.1 (5.1) | 5.2 (5.2) | 5.2 (5.2) | 0 | 1.53 |
| ENet, reliable | 0.00 (0.00) | 5.2 (5.2) | 5.1 (5.1) | 5.2 (5.2) | 5.2 (5.2) | 0 | 1.76 |
| KCP, reliable | 0.00 (0.00) | 5.2 (5.2) | 5.1 (5.1) | 5.2 (5.2) | 5.2 (5.2) | 0 | 2.07 |
| **no loss, 40 ms RTT** | | | | | | | |
| raw UDP | 0.00 (0.00) | 20.1 (20.1) | 20.1 (20.1) | 20.1 (20.1) | 20.1 (20.2) | 0 | 1.29 |
| raw UDP, last 3 in each packet | 0.00 (0.00) | 20.1 (20.1) | 20.1 (20.1) | 20.1 (20.1) | 20.2 (20.2) | 0 | 3.29 |
| velark-native | 0.00 (0.00) | 20.1 (20.2) | 20.1 (20.1) | 20.1 (20.2) | 20.2 (20.2) | 0 | 1.85 |
| Quinn, datagrams | 0.00 (0.00) | 20.2 (20.2) | 20.1 (20.1) | 20.2 (20.2) | 20.2 (20.2) | 0 | 1.83 |
| Quinn, stream per message | 0.00 (0.00) | 20.2 (20.2) | 20.1 (20.1) | 20.2 (20.2) | 20.2 (20.2) | 0 | 1.88 |
| ENet, unreliable | 0.00 (0.00) | 20.1 (20.1) | 20.1 (20.1) | 20.1 (20.2) | 20.2 (20.2) | 0 | 1.53 |
| ENet, reliable | 0.00 (0.00) | 20.2 (20.2) | 20.1 (20.1) | 20.2 (20.2) | 20.2 (20.2) | 0 | 1.76 |
| KCP, reliable | 0.00 (0.00) | 20.1 (20.2) | 20.1 (20.1) | 20.2 (20.2) | 20.2 (20.2) | 0 | 2.07 |
| **1 % loss, 10 ms RTT** | | | | | | | |
| raw UDP | 1.15 (1.25) | lost (lost) | 5.1 (5.1) | 5.1 (5.5) | lost (lost) | 31 | 1.29 |
| raw UDP, last 3 in each packet | 0.00 (0.00) | 24.2 (25.1) | 5.1 (5.1) | 5.2 (5.2) | 54.4 (55.3) | 0 | 3.29 |
| velark-native | 0.00 (0.00) | 6.0 (18.4) | 5.1 (5.1) | 5.2 (7.2) | 7.2 (7.2) | 0 | 2.32 |
| Quinn, datagrams | 1.00 (1.15) | 5.3 (lost) | 5.1 (5.1) | 25.4 (25.5) | 34.5 (35.4) | 0 | 1.85 |
| Quinn, stream per message | 0.00 (0.00) | 25.3 (34.4) | 5.1 (5.1) | 5.2 (24.4) | 25.4 (35.4) | 0 | 1.92 |
| ENet, unreliable | 1.05 (1.20) | lost (lost) | 5.1 (5.1) | 5.2 (26.8) | 27.6 (27.8) | 0 | 1.53 |
| ENet, reliable | 0.00 (0.00) | 9.2 (27.7) | 5.1 (5.1) | 27.5 (27.6) | 27.7 (28.8) | 0 | 1.79 |
| KCP, reliable | 0.00 (0.00) | 34.4 (35.3) | 5.1 (5.1) | 5.2 (35.4) | 35.4 (35.5) | 0 | 2.11 |
| **5 % loss, 10 ms RTT** | | | | | | | |
| raw UDP | 5.05 (5.35) | lost (lost) | 5.1 (5.1) | lost (lost) | lost (lost) | 179 | 1.29 |
| raw UDP, last 3 in each packet | 0.00 (0.05) | 25.2 (25.3) | 5.1 (5.1) | 55.4 (55.4) | 55.4 (55.4) | 0 | 3.29 |
| velark-native | 0.00 (0.00) | 22.4 (23.2) | 5.1 (5.1) | 7.2 (7.2) | 7.2 (7.2) | 0 | 2.92 |
| Quinn, datagrams | 5.05 (5.35) | lost (lost) | 5.1 (5.1) | 35.7 (35.8) | 45.0 (55.1) | 0 | 1.88 |
| Quinn, stream per message | 0.00 (0.00) | 35.7 (35.7) | 5.1 (5.1) | 35.6 (45.7) | 35.8 (55.9) | 0 | 2.01 |
| ENet, unreliable | 4.65 (5.50) | lost (lost) | 5.1 (5.1) | 29.9 (654.6) | 29.9 (854.5) | 0 | 1.56 |
| ENet, reliable | 0.00 (3.40) | 28.8 (1103.7) | 5.1 (5.1) | 27.9 (654.1) | 28.9 (854.0) | 0 | 1.94 |
| KCP, reliable | 0.00 (0.00) | 44.7 (44.9) | 5.1 (5.1) | 35.6 (44.7) | 44.6 (85.1) | 0 | 2.24 |
| **5 % loss, 40 ms RTT** | | | | | | | |
| raw UDP | 5.05 (5.35) | lost (lost) | 20.1 (20.1) | lost (lost) | lost (lost) | 179 | 1.29 |
| raw UDP, last 3 in each packet | 0.00 (0.05) | 40.2 (40.2) | 20.1 (20.1) | 70.4 (70.4) | 70.4 (70.4) | 0 | 3.29 |
| velark-native | 0.00 (0.05) | 67.6 (67.6) | 20.1 (20.1) | 24.2 (24.2) | 24.2 (24.2) | 0 | 3.08 |
| Quinn, datagrams | 4.95 (5.20) | lost (lost) | 20.1 (20.1) | 80.6 (90.5) | 110.5 (110.5) | 0 | 1.85 |
| Quinn, stream per message | 0.00 (0.05) | 80.6 (80.7) | 20.1 (20.1) | 80.5 (80.8) | 90.4 (110.5) | 0 | 1.98 |
| ENet, unreliable | 4.85 (5.50) | lost (lost) | 20.1 (20.1) | 75.7 (176.8) | 126.3 (318.9) | 0 | 1.55 |
| ENet, reliable | 0.80 (3.75) | 137.4 (1119.3) | 20.1 (20.1) | 76.8 (177.8) | 127.3 (319.9) | 0 | 1.93 |
| KCP, reliable | 0.10 (0.40) | 79.6 (100.5) | 20.1 (20.1) | 79.4 (79.5) | 100.4 (100.5) | 0 | 2.26 |
| **5 % loss, 100 ms RTT** | | | | | | | |
| raw UDP | 5.05 (5.35) | lost (lost) | 50.1 (50.1) | lost (lost) | lost (lost) | 179 | 1.29 |
| raw UDP, last 3 in each packet | 0.00 (0.05) | 70.2 (70.2) | 50.1 (50.1) | 100.4 (100.4) | 100.4 (100.4) | 0 | 3.29 |
| velark-native | 0.05 (0.10) | 70.2 (70.2) | 50.1 (50.1) | 57.2 (57.5) | 80.1 (99.6) | 0 | 3.39 |
| Quinn, datagrams | 4.90 (5.35) | lost (lost) | 50.1 (50.1) | 170.6 (240.5) | 190.2 (280.7) | 0 | 1.86 |
| Quinn, stream per message | 4.90 (5.40) | 170.4 (170.9) | 50.1 (50.1) | 189.5 (210.5) | 210.3 (260.6) | 0 | 1.97 |
| ENet, unreliable | 5.00 (5.10) | lost (lost) | 50.1 (50.1) | 186.4 (735.4) | 286.6 (835.4) | 0 | 1.56 |
| ENet, reliable | 9.10 (11.55) | 555.0 (1149.8) | 50.1 (50.1) | 386.7 (600.4) | 455.0 (800.8) | 0 | 1.93 |
| KCP, reliable | 7.70 (9.30) | 240.3 (269.5) | 50.1 (50.1) | 169.7 (180.5) | 170.4 (250.4) | 0 | 2.25 |
| **20 % loss, 100 ms RTT** | | | | | | | |
| raw UDP | 20.55 (21.55) | lost (lost) | 50.1 (50.1) | lost (lost) | lost (lost) | 735 | 1.29 |
| raw UDP, last 3 in each packet | 0.85 (1.20) | 90.4 (lost) | 50.1 (50.1) | 150.7 (150.7) | lost (lost) | 28 | 3.29 |
| velark-native | 0.15 (0.30) | 89.4 (89.6) | 50.1 (50.1) | 89.5 (100.5) | 99.7 (120.0) | 0 | 6.07 |
| Quinn, datagrams | 19.25 (20.85) | lost (lost) | 70.3 (81.0) | 450.5 (468.0) | 500.3 (541.0) | 0 | 1.93 |
| Quinn, stream per message | 19.35 (21.55) | 369.9 (420.3) | 70.7 (100.3) | 480.3 (500.9) | 548.7 (585.1) | 0 | 2.21 |
| ENet, unreliable | 21.15 (69.40) | lost (lost) | 236.9 (lost) | 5855.8 (lost) | 6056.5 (lost) | 477 | 1.63 |
| ENet, reliable | 79.05 (94.95) | 5079.0 (22833.4) | 246.1 (5167.4) | 2645.0 (23073.0) | 9259.8 (lost) | 6 | 2.39 |
| KCP, reliable | 45.95 (47.95) | 520.5 (590.0) | 60.2 (80.5) | 459.8 (549.8) | 460.5 (650.0) | 0 | 2.80 |
| **10 % loss in outages of 80 ms, 100 ms RTT** | | | | | | | |
| raw UDP | 9.60 (11.15) | lost (lost) | 50.1 (50.1) | lost (lost) | lost (lost) | 376 | 1.29 |
| raw UDP, last 3 in each packet | 5.15 (6.90) | lost (lost) | 50.1 (50.1) | lost (lost) | lost (lost) | 100 | 3.29 |
| velark-native | 4.65 (7.65) | lost (lost) | 50.1 (50.1) | 277.9 (370.1) | 330.1 (470.1) | 0 | 4.75 |
| Quinn, datagrams | 10.10 (13.15) | lost (lost) | 50.1 (50.1) | 514.1 (1087.9) | 590.0 (1287.8) | 0 | 1.80 |
| Quinn, stream per message | 10.70 (13.85) | 587.6 (1483.3) | 50.1 (50.1) | 580.5 (1083.7) | 680.6 (1283.6) | 0 | 1.95 |
| ENet, unreliable | 9.50 (11.15) | lost (lost) | 50.1 (50.1) | 682.1 (3125.1) | 736.9 (3324.5) | 0 | 1.58 |
| ENet, reliable | 16.55 (25.00) | 1330.5 (3690.0) | 50.1 (50.1) | 1201.2 (3690.0) | 1400.6 (3890.1) | 0 | 2.12 |
| KCP, reliable | 11.70 (13.70) | 459.8 (480.9) | 50.1 (50.1) | 460.7 (480.2) | 529.7 (580.0) | 0 | 2.51 |

"Lost" as a percentile means that more messages than that never arrived. Wire bytes
count both directions and include 28 bytes of IP and UDP headers per packet.

## What this shows

* **Reliable events arrive sooner than with Quinn, ENet or KCP from 5 % loss on.** Their 99th
  percentile was 7.2 ms at 10 ms RTT, where the best of the others took 27.9.
  At 40 and 100 ms RTT it was 3 to 5 times shorter than Quinn's at random loss and 1.8 times in
  outages. The path alone takes half the RTT, so none of this leaves room for much larger factors.
* **At 1 % loss that percentile is a matter of luck** for every protocol that waits for a
  retransmission, since one message in a hundred is lost. The 99.5th shows it better: 7.2 ms
  against 25 for Quinn, 28 for ENet and 35 for KCP.
* **velark-native delivers voice in time where the others do not**, once a repair has to fit into
  a long round trip. At 20 % loss it missed 0.2 %, Quinn 19 % and KCP 46 %.
* **KCP repairs everything, but its voice is ordered**, so each loss delays what follows. At 40 ms
  RTT that hardly matters for a deadline of 150 ms. At 100 ms and 5 % loss it missed 8 %.
* **velark-native pays with bandwidth once packets get lost**: 1.3 to 1.7 times as much as Quinn at
  1 and 5 % loss and round trips up to 40 ms, 1.8 to 3.1 times at 100 ms. Without loss it uses
  about as much as Quinn and 11 % less than KCP. ENet, which does not encrypt, uses the least.
* **Repeating the two messages before in every packet** loses hardly any voice up to 5 % loss
  either, and at 40 ms RTT it is faster: 40 against 68 ms. It needs more traffic at 10 and
  40 ms and half as much at 20 % loss, where it misses 0.9 %. Its events come later or not at
  all, and it has neither encryption nor congestion control.
* **Nobody rides out an outage of 80 ms well** with a deadline of 150 ms and 100 ms of
  round trip. velark-native missed 4.7 % of the voice there, the best of the others 5.2 %, and the
  ranges of the runs overlap.
* **Without loss all of them are equal**, apart from their overhead.

## How fair is it?

* Every transport runs in the modes that suit this traffic. ENet's packet throttle and
  its early disconnect are turned off. By default it dropped 4 % of the voice even
  without loss, because delays vary on a busy machine, and gave up at 20 % loss.
* ENet gets up to a minute more to finish its repairs, so that what is late does not count as
  lost. At 20 % loss that was not always enough.
* ENet doubles its timeout with every loss of a message, and its reliable channels wait
  for the missing one. Three losses in a row stall such a channel for about two seconds.
  A busy machine inflates its timeout further.
* ENet is `rusty_enet`, a translation of the C library, not the C library itself.
  Neither it nor KCP nor raw UDP encrypts anything.
* KCP runs with its fast settings and without its congestion window, so it never slows down for
  others. Its timer of 10 ms adds to every repair. Programs often add parity to it, which
  this comparison does not.
* Quinn runs with its default settings. Tuning its acknowledgements or congestion
  control could improve it.
* Losses begin after the connection is up, so setup is not compared.
  velark-native measures the loss of a path before it repairs ahead of time, so the first
  losses of a session take longer to repair.
* This is one light workload on one machine with simulated loss. There is no bottleneck,
  no competing traffic and no real network in it. RakNet, Steam's sockets and commercial
  remote desktop protocols are missing.

## A game, a remote desktop and a file on one connection

```sh
cargo run --release -p velark-compare --bin mixed -- 20 5   # seconds per run, runs per path
```

One session carries all of this at once, from the client to the server:

| Class | Traffic | In time within | velark-native | Quinn |
|---|---|--:|---|---|
| positions | 64 B, 60 a second, only the newest matters | 100 ms | latest channel, priority 0 | datagrams, a send buffer of 200 B so that old ones make way |
| button presses | 32 B, 20 a second, reliable and ordered | 200 ms | reliable channel, priority 1 | one stream, highest priority |
| video | 30 frames a second of 7.5 kB, one of 50 kB every 2 s: 2 Mbit/s | 200 ms | unordered channel, priority 2, `max_age` 200 ms | a stream per frame, reset after 200 ms, middle priority |
| file | 16 KiB parts, as much as the path takes | | reliable channel, priority 3, window 1024, 2 MiB queue | one stream, lowest priority |

Quinn runs with its defaults apart from that, once with Cubic and once with its BBR. Both get
a 2 MiB receive buffer. The relay passes UDP payloads of up to 1472 bytes. The paths with a
limit queue one bandwidth-delay product (100 kB) and drop what does not fit.

Ages count from the time a message was due. "Newest position held" is the age of the latest
position the server has, looked at every millisecond. "Lost" never arrived, so for positions
it includes those replaced by newer ones. A class sends 1080 positions, 360 presses and 540
frames in the 18 counted seconds. Measured on an Intel Core i7-11700K (16 threads), Windows 11,
while other programs ran (CPU load sampled every 30 s: 33 % on average). The harness repeats a
run if its own relay or sender falls behind; that happened twice, both times on Quinn (Cubic)
at 5 % loss.

| Path, transport, class | In time % | p50 ms | p95 ms | p99 ms | p99.9 ms | Lost |
|---|--:|--:|--:|--:|--:|--:|
| **unlimited loopback** | | | | | | |
| velark-native, positions, each | 100.0 (100.0) | 4 (6) | 7 (11) | 8 (23) | 9 (51) | 0 (0) |
| velark-native, newest position held | 100.0 (100.0) | 12 (14) | 21 (24) | 23 (33) | 24 (66) |  |
| velark-native, button presses | 100.0 (100.0) | 4 (6) | 7 (11) | 8 (23) | 8 (39) | 0 (0) |
| velark-native, video frames | 100.0 (100.0) | 4 (6) | 7 (11) | 8 (20) | 9 (44) | 0 (0) |
| Quinn (Cubic), positions, each | 100.0 (100.0) | 4 (5) | 6 (7) | 7 (12) | 8 (18) | 0 (0) |
| Quinn (Cubic), newest position held | 100.0 (100.0) | 13 (14) | 20 (21) | 22 (24) | 23 (32) |  |
| Quinn (Cubic), button presses | 100.0 (100.0) | 5 (5) | 6 (6) | 7 (12) | 7 (18) | 0 (0) |
| Quinn (Cubic), video frames | 100.0 (100.0) | 4 (6) | 6 (7) | 7 (11) | 8 (17) | 0 (0) |
| Quinn (BBR), positions, each | 100.0 (100.0) | 5 (5) | 6 (7) | 8 (12) | 9 (14) | 0 (0) |
| Quinn (BBR), newest position held | 100.0 (100.0) | 13 (13) | 21 (21) | 22 (23) | 24 (29) |  |
| Quinn (BBR), button presses | 100.0 (100.0) | 4 (5) | 6 (6) | 7 (12) | 7 (15) | 0 (0) |
| Quinn (BBR), video frames | 100.0 (100.0) | 5 (5) | 6 (7) | 7 (13) | 9 (15) | 0 (0) |
| **20 Mbit/s, 40 ms RTT** | | | | | | |
| velark-native, positions, each | 99.8 (99.7) | 37 (37) | 47 (48) | 49 (49) | 50 (lost) | 2 (3) |
| velark-native, newest position held | 100.0 (100.0) | 45 (45) | 59 (59) | 62 (63) | 65 (65) |  |
| velark-native, button presses | 100.0 (100.0) | 37 (37) | 47 (48) | 48 (49) | 49 (50) | 0 (0) |
| velark-native, video frames | 100.0 (100.0) | 40 (40) | 51 (51) | 55 (58) | 66 (68) | 0 (0) |
| Quinn (Cubic), positions, each | 100.0 (100.0) | 50 (54) | 60 (61) | 61 (61) | 61 (61) | 0 (0) |
| Quinn (Cubic), newest position held | 100.0 (100.0) | 59 (62) | 72 (74) | 75 (76) | 77 (77) |  |
| Quinn (Cubic), button presses | 100.0 (100.0) | 50 (54) | 60 (60) | 61 (61) | 61 (61) | 0 (0) |
| Quinn (Cubic), video frames | 100.0 (100.0) | 54 (57) | 63 (64) | 73 (74) | 81 (143) | 0 (0) |
| Quinn (BBR), positions, each | 99.3 (98.5) | 60 (60) | 61 (61) | 62 (lost) | lost (lost) | 8 (16) |
| Quinn (BBR), newest position held | 100.0 (100.0) | 68 (69) | 76 (76) | 77 (81) | 90 (92) |  |
| Quinn (BBR), button presses | 100.0 (100.0) | 60 (60) | 61 (61) | 62 (116) | 141 (142) | 0 (0) |
| Quinn (BBR), video frames | 64.1 (59.6) | 143 (144) | lost (lost) | lost (lost) | lost (lost) | 36 (46) |
| **20 Mbit/s, 40 ms RTT, 1 % loss** | | | | | | |
| velark-native, positions, each | 99.8 (99.6) | 24 (24) | 28 (29) | 30 (37) | 37 (lost) | 2 (4) |
| velark-native, newest position held | 100.0 (100.0) | 32 (33) | 41 (42) | 44 (48) | 50 (81) |  |
| velark-native, button presses | 100.0 (100.0) | 24 (25) | 28 (29) | 30 (38) | 33 (50) | 0 (0) |
| velark-native, video frames | 100.0 (100.0) | 28 (28) | 71 (71) | 76 (78) | 85 (87) | 0 (0) |
| Quinn (Cubic), positions, each | 97.9 (97.2) | 29 (29) | 47 (48) | lost (lost) | lost (lost) | 23 (30) |
| Quinn (Cubic), newest position held | 100.0 (100.0) | 38 (38) | 58 (58) | 66 (68) | 74 (85) |  |
| Quinn (Cubic), button presses | 100.0 (100.0) | 29 (29) | 47 (47) | 58 (59) | 72 (92) | 0 (0) |
| Quinn (Cubic), video frames | 98.9 (96.3) | 47 (51) | 129 (178) | 190 (lost) | lost (lost) | 6 (14) |
| Quinn (BBR), positions, each | 98.1 (97.5) | 60 (60) | 61 (61) | lost (lost) | lost (lost) | 21 (27) |
| Quinn (BBR), newest position held | 100.0 (99.9) | 68 (68) | 76 (77) | 84 (86) | 93 (94) |  |
| Quinn (BBR), button presses | 100.0 (100.0) | 61 (61) | 62 (62) | 140 (142) | 142 (142) | 0 (0) |
| Quinn (BBR), video frames | 63.3 (62.2) | 144 (144) | lost (lost) | lost (lost) | lost (lost) | 33 (36) |
| **20 Mbit/s, 40 ms RTT, 5 % loss** | | | | | | |
| velark-native, positions, each | 99.5 (98.9) | 25 (25) | 31 (32) | 36 (lost) | lost (lost) | 5 (12) |
| velark-native, newest position held | 100.0 (100.0) | 34 (34) | 43 (43) | 48 (50) | 54 (58) |  |
| velark-native, button presses | 100.0 (100.0) | 25 (26) | 30 (34) | 36 (42) | 40 (53) | 0 (0) |
| velark-native, video frames | 100.0 (100.0) | 29 (29) | 76 (77) | 93 (121) | 123 (130) | 0 (0) |
| Quinn (Cubic), positions, each | 89.1 (88.4) | 35 (35) | lost (lost) | lost (lost) | lost (lost) | 118 (125) |
| Quinn (Cubic), newest position held | 99.6 (99.6) | 43 (44) | 70 (70) | 88 (91) | 109 (133) |  |
| Quinn (Cubic), button presses | 100.0 (100.0) | 35 (36) | 71 (80) | 106 (132) | 135 (182) | 0 (0) |
| Quinn (Cubic), video frames | 18.7 (15.2) | lost (lost) | lost (lost) | lost (lost) | lost (lost) | 410 (431) |
| Quinn (BBR), positions, each | 94.5 (93.3) | 60 (60) | lost (lost) | lost (lost) | lost (lost) | 59 (72) |
| Quinn (BBR), newest position held | 99.8 (99.6) | 68 (68) | 78 (80) | 91 (92) | 105 (109) |  |
| Quinn (BBR), button presses | 100.0 (99.7) | 61 (61) | 131 (141) | 142 (142) | 143 (173) | 0 (0) |
| Quinn (BBR), video frames | 62.0 (55.2) | 144 (144) | lost (lost) | lost (lost) | lost (lost) | 45 (52) |
| **20 Mbit/s, 40 ms RTT, 5 Mbit/s for 5 s** | | | | | | |
| velark-native, positions, each | 96.3 (94.6) | 38 (41) | 90 (104) | lost (lost) | lost (lost) | 21 (23) |
| velark-native, newest position held | 96.8 (95.1) | 46 (49) | 89 (100) | 177 (179) | 190 (191) |  |
| velark-native, button presses | 100.0 (100.0) | 38 (41) | 79 (91) | 158 (165) | 175 (176) | 0 (0) |
| velark-native, video frames | 99.6 (99.4) | 43 (45) | 99 (106) | 185 (186) | lost (lost) | 2 (3) |
| Quinn (Cubic), positions, each | 72.4 (72.4) | 52 (52) | 171 (172) | 179 (180) | 182 (lost) | 2 (3) |
| Quinn (Cubic), newest position held | 72.3 (72.3) | 62 (62) | 182 (182) | 189 (189) | 197 (203) |  |
| Quinn (Cubic), button presses | 100.0 (98.9) | 51 (52) | 171 (172) | 178 (181) | 181 (327) | 0 (0) |
| Quinn (Cubic), video frames | 99.1 (98.9) | 55 (56) | 183 (185) | 198 (198) | lost (lost) | 3 (4) |
| Quinn (BBR), positions, each | 71.7 (71.1) | 61 (61) | 181 (181) | 182 (lost) | lost (lost) | 11 (16) |
| Quinn (BBR), newest position held | 72.3 (72.2) | 71 (72) | 192 (193) | 196 (196) | 203 (213) |  |
| Quinn (BBR), button presses | 100.0 (98.9) | 61 (61) | 181 (181) | 181 (182) | 181 (331) | 0 (0) |
| Quinn (BBR), video frames | 49.1 (43.9) | 216 (223) | lost (lost) | lost (lost) | lost (lost) | 170 (181) |
| **20 Mbit/s, 40 ms RTT, 8 ms jitter** | | | | | | |
| velark-native, positions, each | 99.9 (99.8) | 54 (55) | 59 (59) | 61 (61) | 61 (62) | 1 (2) |
| velark-native, newest position held | 100.0 (100.0) | 62 (63) | 72 (72) | 74 (75) | 77 (77) |  |
| velark-native, button presses | 100.0 (100.0) | 54 (55) | 59 (59) | 61 (61) | 61 (62) | 0 (0) |
| velark-native, video frames | 100.0 (100.0) | 60 (60) | 63 (63) | 78 (78) | 80 (80) | 0 (0) |
| Quinn (Cubic), positions, each | 96.4 (93.9) | 35 (36) | 58 (lost) | lost (lost) | lost (lost) | 39 (66) |
| Quinn (Cubic), newest position held | 100.0 (100.0) | 44 (44) | 67 (68) | 77 (78) | 85 (87) |  |
| Quinn (Cubic), button presses | 100.0 (100.0) | 36 (41) | 57 (59) | 62 (71) | 70 (73) | 0 (0) |
| Quinn (Cubic), video frames | 29.8 (12.4) | lost (lost) | lost (lost) | lost (lost) | lost (lost) | 322 (423) |
| Quinn (BBR), positions, each | 99.3 (98.9) | 63 (63) | 68 (68) | 69 (lost) | lost (lost) | 8 (12) |
| Quinn (BBR), newest position held | 100.0 (100.0) | 71 (71) | 81 (81) | 84 (84) | 95 (96) |  |
| Quinn (BBR), button presses | 100.0 (100.0) | 63 (64) | 68 (68) | 103 (148) | 151 (151) | 0 (0) |
| Quinn (BBR), video frames | 90.9 (89.3) | 70 (70) | 236 (237) | lost (lost) | lost (lost) | 11 (13) |

| Path | Transport | File MB/s | Wire / payload |
|---|---|--:|--:|
| unlimited loopback | velark-native | 262.03 (188.94) | 1.05 (1.05) |
| unlimited loopback | Quinn (Cubic) | 286.41 (224.23) | 1.05 (1.05) |
| unlimited loopback | Quinn (BBR) | 279.29 (223.85) | 1.05 (1.05) |
| 20 Mbit/s, 40 ms RTT | velark-native | 2.14 (2.14) | 1.05 (1.06) |
| 20 Mbit/s, 40 ms RTT | Quinn (Cubic) | 2.15 (2.15) | 1.07 (1.07) |
| 20 Mbit/s, 40 ms RTT | Quinn (BBR) | 2.13 (2.12) | 2.28 (2.49) |
| 20 Mbit/s, 40 ms RTT, 1 % loss | velark-native | 1.85 (1.80) | 1.07 (1.08) |
| 20 Mbit/s, 40 ms RTT, 1 % loss | Quinn (Cubic) | 0.17 (0.14) | 1.10 (1.11) |
| 20 Mbit/s, 40 ms RTT, 1 % loss | Quinn (BBR) | 2.12 (2.11) | 2.28 (2.42) |
| 20 Mbit/s, 40 ms RTT, 5 % loss | velark-native | 1.84 (1.75) | 1.13 (1.13) |
| 20 Mbit/s, 40 ms RTT, 5 % loss | Quinn (Cubic) | 0.00 (0.00) | 2.59 (3.40) |
| 20 Mbit/s, 40 ms RTT, 5 % loss | Quinn (BBR) | 2.13 (2.11) | 2.38 (2.41) |
| 20 Mbit/s, 40 ms RTT, 5 Mbit/s for 5 s | velark-native | 1.62 (1.61) | 1.06 (1.06) |
| 20 Mbit/s, 40 ms RTT, 5 Mbit/s for 5 s | Quinn (Cubic) | 1.65 (1.65) | 1.08 (1.08) |
| 20 Mbit/s, 40 ms RTT, 5 Mbit/s for 5 s | Quinn (BBR) | 1.68 (1.65) | 2.24 (2.39) |
| 20 Mbit/s, 40 ms RTT, 8 ms jitter | velark-native | 2.14 (2.14) | 1.12 (1.12) |
| 20 Mbit/s, 40 ms RTT, 8 ms jitter | Quinn (Cubic) | 0.00 (0.00) | 2.31 (3.68) |
| 20 Mbit/s, 40 ms RTT, 8 ms jitter | Quinn (BBR) | 1.29 (1.28) | 2.58 (2.64) |

### What this shows

* **velark-native kept every class usable on every path with a limit**: presses all arrived,
  at least 99.4 % of video frames were in time in every run, and at least 98.9 % of positions,
  except where the rate dropped (96.3 % in the median run, the queue overflows then).
* **Nor do the other classes starve the file.** With up to 5 % loss or with
  jitter it moved 1.8 to 2.1 MB/s of the 2.25 left by video, 1.6 where the rate dropped for 5 s.
* **Quinn with Cubic is close on the clean path**, and its file is as fast through the drop in
  rate, though only 72 % of positions are in time there. Under random loss Cubic backs off: at
  1 % the file gets 0.17 MB/s, at 5 % none, and 19 % of the video is in time. That is what
  Cubic does with random loss, not a fault in the mapping.
* **Quinn with BBR keeps the file moving under loss**, at up to 2.3 times velark-native's bytes on
  the wire here, and loses a third or more of the video on most paths with a limit, also without
  any loss.
* **Positions and presses are not held up by the file** in velark-native: their ages stay near
  those of the path plus the queue that the file builds.
* **Where velark-native is behind**: without a limit its file was slower in the median (262
  against 286 MB/s, figures that mostly measure the relay). Through the drop in rate it loses
  more positions (21 of 1080 against 2 with Cubic, whose positions arrive late instead). With
  jitter its positions are older than Quinn's with Cubic (54 against 35 ms at the median),
  because Cubic sends almost nothing there and leaves the queue empty. At 1 % loss Quinn with BBR moved the file faster (2.12 against
  1.85 MB/s), for twice the bytes.

### What it does not show

* The relay is one process on loopback, not a network. No competing flows share the queue, so
  nothing here says how fair either is to others. All data goes one way.
* The jitter path delays every packet on its own, which reorders far more than most real links.
  Quinn's fixed threshold of 3 packets takes that for loss. A short trial with
  `packet_threshold(100)` raised Cubic's video from about 4-30 % to 67-88 % in time; its file
  still crawled. velark-native learns how much reordering to expect.
* Without a limit the relay is the bottleneck, and its speed varies with the machine.
* One run is 20 s. Rare events, and the start of a session, are not covered.
* In early trials, 4 of about 20 runs of velark-native at 1 % loss had presses up to 0.9 s late
  and a slow file. It did not come back in more than 70 later runs, including those above and
  24 with other losses made to look for it, and the cause is not known. The relay did not report its own lateness then.
