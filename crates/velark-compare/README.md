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
| raw UDP | 0.00 (0.00) | 5.2 (5.2) | 5.1 (5.1) | 5.1 (5.2) | 5.3 (5.4) | 0 | 1.29 |
| raw UDP, last 3 in each packet | 0.00 (0.00) | 5.2 (5.2) | 5.1 (5.1) | 5.2 (5.2) | 5.2 (5.4) | 0 | 3.29 |
| velark-native | 0.00 (0.00) | 5.1 (5.2) | 5.1 (5.1) | 5.2 (5.2) | 5.3 (5.4) | 0 | 1.85 |
| Quinn, datagrams | 0.00 (0.00) | 5.2 (5.2) | 5.1 (5.1) | 5.2 (5.3) | 5.4 (5.7) | 0 | 1.85 |
| Quinn, stream per message | 0.00 (0.00) | 5.2 (5.2) | 5.1 (5.1) | 5.3 (5.3) | 5.5 (5.5) | 0 | 1.90 |
| ENet, unreliable | 0.00 (0.00) | 5.2 (5.2) | 5.1 (5.1) | 5.2 (5.3) | 5.4 (5.5) | 0 | 1.53 |
| ENet, reliable | 0.00 (0.00) | 5.2 (5.2) | 5.1 (5.1) | 5.2 (5.2) | 5.3 (5.5) | 0 | 1.76 |
| KCP, reliable | 0.00 (0.00) | 5.1 (5.2) | 5.1 (5.1) | 5.2 (5.2) | 5.4 (5.4) | 0 | 2.07 |
| **no loss, 40 ms RTT** | | | | | | | |
| raw UDP | 0.00 (0.00) | 20.2 (20.2) | 20.1 (20.1) | 20.2 (20.2) | 20.2 (20.3) | 0 | 1.29 |
| raw UDP, last 3 in each packet | 0.00 (0.00) | 20.2 (20.2) | 20.1 (20.1) | 20.2 (20.2) | 20.2 (20.3) | 0 | 3.29 |
| velark-native | 0.00 (0.00) | 20.2 (20.2) | 20.1 (20.1) | 20.2 (20.2) | 20.3 (20.3) | 0 | 1.85 |
| Quinn, datagrams | 0.00 (0.00) | 20.3 (20.3) | 20.2 (20.2) | 20.3 (20.3) | 20.3 (20.3) | 0 | 1.83 |
| Quinn, stream per message | 0.00 (0.00) | 20.3 (20.3) | 20.2 (20.2) | 20.2 (20.3) | 20.3 (20.3) | 0 | 1.89 |
| ENet, unreliable | 0.00 (0.00) | 20.2 (20.2) | 20.1 (20.1) | 20.2 (20.2) | 20.3 (20.3) | 0 | 1.53 |
| ENet, reliable | 0.00 (0.00) | 20.2 (20.3) | 20.1 (20.1) | 20.2 (20.2) | 20.3 (20.4) | 0 | 1.76 |
| KCP, reliable | 0.00 (0.00) | 20.2 (20.2) | 20.1 (20.1) | 20.2 (20.2) | 20.3 (20.7) | 0 | 2.07 |
| **1 % loss, 10 ms RTT** | | | | | | | |
| raw UDP | 1.15 (1.25) | lost (lost) | 5.1 (5.1) | 5.3 (6.0) | lost (lost) | 31 | 1.29 |
| raw UDP, last 3 in each packet | 0.00 (0.00) | 25.1 (25.2) | 5.1 (5.1) | 5.3 (5.8) | 54.4 (55.4) | 0 | 3.29 |
| velark-native | 0.00 (0.00) | 5.3 (17.4) | 5.1 (5.1) | 5.2 (7.2) | 7.2 (7.2) | 0 | 2.31 |
| Quinn, datagrams | 1.00 (1.15) | 7.9 (lost) | 5.2 (5.2) | 24.5 (25.6) | 25.7 (35.5) | 0 | 1.86 |
| Quinn, stream per message | 0.00 (0.00) | 7.9 (25.6) | 5.2 (5.2) | 24.5 (25.8) | 25.7 (35.7) | 0 | 1.92 |
| ENet, unreliable | 1.00 (1.20) | 5.7 (lost) | 5.1 (5.1) | 6.5 (27.8) | 27.9 (28.8) | 0 | 1.53 |
| ENet, reliable | 0.00 (0.00) | 9.3 (27.8) | 5.1 (5.1) | 27.8 (27.8) | 27.8 (28.8) | 0 | 1.80 |
| KCP, reliable | 0.00 (0.00) | 24.5 (34.5) | 5.1 (5.1) | 7.6 (35.7) | 35.5 (44.7) | 0 | 2.10 |
| **5 % loss, 10 ms RTT** | | | | | | | |
| raw UDP | 5.05 (5.35) | lost (lost) | 5.1 (5.1) | lost (lost) | lost (lost) | 179 | 1.29 |
| raw UDP, last 3 in each packet | 0.00 (0.05) | 25.2 (25.3) | 5.1 (5.1) | 55.4 (55.4) | 55.4 (55.4) | 0 | 3.29 |
| velark-native | 0.00 (0.00) | 23.2 (23.2) | 5.1 (5.1) | 7.2 (7.2) | 7.2 (7.3) | 0 | 2.93 |
| Quinn, datagrams | 4.85 (5.40) | lost (lost) | 5.1 (5.1) | 35.6 (54.8) | 55.8 (65.7) | 0 | 1.88 |
| Quinn, stream per message | 0.00 (0.00) | 35.6 (35.7) | 5.1 (5.1) | 35.7 (35.7) | 45.5 (45.9) | 0 | 2.01 |
| ENet, unreliable | 4.85 (5.45) | lost (lost) | 5.1 (5.1) | 28.9 (654.8) | 28.9 (854.6) | 0 | 1.56 |
| ENet, reliable | 0.10 (3.40) | 51.4 (1105.7) | 5.1 (5.1) | 29.7 (655.8) | 72.8 (855.5) | 0 | 1.94 |
| KCP, reliable | 0.00 (0.00) | 44.6 (44.7) | 5.1 (5.1) | 44.7 (44.7) | 44.7 (54.7) | 0 | 2.24 |
| **5 % loss, 40 ms RTT** | | | | | | | |
| raw UDP | 5.05 (5.35) | lost (lost) | 20.1 (20.1) | lost (lost) | lost (lost) | 179 | 1.29 |
| raw UDP, last 3 in each packet | 0.00 (0.05) | 40.2 (40.3) | 20.1 (20.1) | 70.4 (70.4) | 70.4 (70.4) | 0 | 3.29 |
| velark-native | 0.00 (0.05) | 67.6 (67.6) | 20.1 (20.1) | 24.2 (24.2) | 24.2 (64.4) | 0 | 3.07 |
| Quinn, datagrams | 5.00 (5.15) | lost (lost) | 20.1 (20.1) | 81.0 (110.5) | 110.6 (110.9) | 0 | 1.86 |
| Quinn, stream per message | 0.05 (0.05) | 80.5 (100.6) | 20.1 (20.1) | 80.5 (90.6) | 100.0 (110.7) | 0 | 1.98 |
| ENet, unreliable | 5.10 (5.55) | lost (lost) | 20.1 (20.1) | 73.7 (177.0) | 73.8 (319.3) | 0 | 1.56 |
| ENet, reliable | 0.70 (3.55) | 117.1 (1119.8) | 20.1 (20.1) | 75.9 (220.0) | 128.3 (319.9) | 0 | 1.93 |
| KCP, reliable | 0.15 (0.25) | 79.6 (80.3) | 20.1 (20.1) | 70.4 (100.5) | 79.4 (150.8) | 0 | 2.25 |
| **5 % loss, 100 ms RTT** | | | | | | | |
| raw UDP | 5.05 (5.35) | lost (lost) | 50.1 (50.1) | lost (lost) | lost (lost) | 179 | 1.29 |
| raw UDP, last 3 in each packet | 0.00 (0.05) | 70.2 (70.2) | 50.1 (50.1) | 100.3 (100.3) | 100.3 (100.4) | 0 | 3.29 |
| velark-native | 0.05 (0.05) | 70.2 (70.2) | 50.1 (50.1) | 57.2 (57.2) | 58.1 (89.9) | 0 | 3.37 |
| Quinn, datagrams | 4.95 (5.25) | lost (lost) | 50.1 (50.1) | 180.3 (220.5) | 190.4 (280.5) | 0 | 1.85 |
| Quinn, stream per message | 4.95 (5.30) | 170.4 (170.6) | 50.1 (50.1) | 179.3 (230.3) | 229.4 (280.3) | 0 | 1.97 |
| ENet, unreliable | 4.85 (5.00) | lost (lost) | 50.1 (50.1) | 341.0 (600.6) | 389.7 (800.9) | 0 | 1.56 |
| ENet, reliable | 9.75 (12.95) | 435.2 (1150.2) | 50.1 (50.1) | 286.4 (600.0) | 336.3 (800.2) | 0 | 1.93 |
| KCP, reliable | 6.25 (9.20) | 210.2 (300.3) | 50.1 (50.1) | 160.7 (180.6) | 199.6 (240.3) | 0 | 2.25 |
| **20 % loss, 100 ms RTT** | | | | | | | |
| raw UDP | 20.55 (21.55) | lost (lost) | 50.1 (50.1) | lost (lost) | lost (lost) | 735 | 1.29 |
| raw UDP, last 3 in each packet | 0.85 (1.20) | 90.4 (lost) | 50.1 (50.1) | 150.7 (150.7) | lost (lost) | 28 | 3.29 |
| velark-native | 0.20 (0.30) | 89.4 (89.8) | 50.1 (50.1) | 77.3 (100.6) | 95.6 (104.9) | 0 | 6.25 |
| Quinn, datagrams | 20.45 (21.15) | lost (lost) | 70.2 (79.9) | 456.3 (530.7) | 520.5 (601.9) | 0 | 1.92 |
| Quinn, stream per message | 20.75 (23.40) | 433.4 (791.5) | 80.0 (90.2) | 539.9 (1595.0) | 640.1 (1794.8) | 0 | 2.19 |
| ENet, unreliable | 20.40 (74.05) | lost (lost) | 442.3 (lost) | 13104.4 (lost) | 13304.6 (lost) | 729 | 1.63 |
| ENet, reliable | 94.90 (97.60) | lost (lost) | 11768.8 (lost) | lost (lost) | lost (lost) | 1144 | 2.35 |
| KCP, reliable | 43.70 (49.50) | 440.2 (510.3) | 61.4 (89.5) | 489.8 (700.4) | 610.0 (760.3) | 0 | 2.80 |
| **10 % loss in outages of 80 ms, 100 ms RTT** | | | | | | | |
| raw UDP | 9.45 (11.10) | lost (lost) | 50.1 (50.1) | lost (lost) | lost (lost) | 378 | 1.29 |
| raw UDP, last 3 in each packet | 5.20 (6.95) | lost (lost) | 50.1 (50.1) | lost (lost) | lost (lost) | 98 | 3.29 |
| velark-native | 4.60 (7.65) | lost (lost) | 50.1 (50.1) | 278.2 (370.6) | 328.5 (470.7) | 0 | 4.80 |
| Quinn, datagrams | 10.00 (12.75) | lost (lost) | 50.1 (50.2) | 538.8 (1087.6) | 589.8 (1287.7) | 0 | 1.81 |
| Quinn, stream per message | 10.55 (13.50) | 559.9 (1305.1) | 50.1 (50.2) | 570.1 (1084.8) | 669.7 (1285.0) | 0 | 1.95 |
| ENet, unreliable | 9.65 (11.05) | lost (lost) | 50.1 (50.1) | 691.9 (3156.3) | 743.2 (3356.0) | 0 | 1.58 |
| ENet, reliable | 19.40 (28.40) | 1351.9 (5060.7) | 50.1 (50.1) | 1201.6 (6771.3) | 1401.5 (6970.9) | 0 | 2.11 |
| KCP, reliable | 11.85 (13.65) | 440.8 (481.2) | 50.1 (50.1) | 460.2 (479.7) | 520.1 (579.7) | 0 | 2.51 |

"Lost" as a percentile means that more messages than that never arrived. Wire bytes
count both directions and include 28 bytes of IP and UDP headers per packet.

**At 20 % loss this table is unfair to ENet.** Each run stopped a fixed time after the last
message, while ENet was still repairing, and counted what was missing as lost. It now gets up to a
minute more. Measured again on a Windows PC, 5 runs of 30 s: with unreliable voice it lost no event
and their 99th percentile was 5.8 s (worst run 12.2 s). With reliable voice 319 events still did not
arrive, and the percentile was 10.2 s. The other blocks lost no events and are not affected.

## What this shows

* **Reliable events arrive sooner than with Quinn, ENet or KCP on every path with loss.** Their
  99th percentile was 5.2 to 7.2 ms at 10 ms RTT, where the best of the others took 6.5 to 28.9.
  At 40 and 100 ms RTT it was 3 to 6 times shorter than Quinn's at random loss and 1.9 times in
  outages. The path alone takes half the RTT, so none of this leaves room for much larger factors.
* **At 1 % loss that percentile is a matter of luck** for every protocol that waits for a
  retransmission, since one message in a hundred is lost. The 99.5th shows it better: 7.2 ms
  against 26 for Quinn, 28 for ENet and 36 for KCP.
* **velark-native delivers voice in time where the others do not**, once a repair has to fit into
  a long round trip. At 20 % loss it missed 0.2 %, Quinn 20 % and KCP 44 %.
* **KCP repairs everything, but its voice is ordered**, so each loss delays what follows. At 40 ms
  RTT that hardly matters for a deadline of 150 ms. At 100 ms and 5 % loss it missed 6 %.
* **velark-native pays with bandwidth once packets get lost**: 1.2 to 1.7 times as much as Quinn at
  1 and 5 % loss and round trips up to 40 ms, 1.8 to 3.3 times at 100 ms. Without loss it uses
  about as much as Quinn and 11 % less than KCP. ENet, which does not encrypt, uses the least.
* **Repeating the two messages before in every packet** loses hardly any voice up to 5 % loss
  either, and at 40 ms RTT it is faster: 40 against 68 ms. It needs more traffic at 10 and
  40 ms and half as much at 20 % loss, where it misses 0.9 %. Its events come later or not at
  all, and it has neither encryption nor congestion control.
* **Nobody rides out an outage of 80 ms well** with a deadline of 150 ms and 100 ms of
  round trip. velark-native missed 4.6 % of the voice there, the best of the others 5.2 %, and the
  ranges of the runs overlap.
* **Without loss all of them are equal**, apart from their overhead.

## How fair is it?

* Every transport runs in the modes that suit this traffic. ENet's packet throttle and
  its early disconnect are turned off. By default it dropped 4 % of the voice even
  without loss, because delays vary on a busy machine, and gave up at 20 % loss.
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
