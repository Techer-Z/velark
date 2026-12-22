# velark-compare

Sends the same game traffic over several transports at once. Each has its own local
relay that delays packets and loses them, following the same random sequence.

```sh
cargo run --release -p velark-compare -- 40 5   # seconds per run, runs per path
```

## Results

5 runs of 40 s: median, and the worst run in brackets. Voice: 120 B every 20 ms, useless after 150 ms. Events: 40 B every 50 ms, reliable and ordered. Measured on an Android phone in Termux that was busy compiling.

| Transport | Voice missed % | Voice p99 ms | Event p50 ms | Event p99 ms | Events lost | Wire / payload |
|---|--:|--:|--:|--:|--:|--:|
| **no loss, 40 ms RTT** | | | | | | |
| raw UDP | 0.00 (0.00) | 34 (35) | 21 (21) | 34 (34) | 0 | 1.29 |
| raw UDP, last 3 in each packet | 0.00 (0.00) | 33 (33) | 21 (21) | 33 (35) | 0 | 3.29 |
| velark-native | 0.00 (0.00) | 44 (48) | 21 (21) | 42 (50) | 0 | 2.42 |
| Quinn, datagrams | 0.05 (0.10) | 57 (76) | 22 (22) | 55 (69) | 0 | 1.80 |
| Quinn, stream per message | 0.00 (0.10) | 66 (69) | 22 (22) | 67 (72) | 0 | 1.84 |
| ENet, unreliable | 0.00 (0.00) | 50 (56) | 21 (22) | 49 (52) | 0 | 1.53 |
| ENet, reliable | 0.00 (0.00) | 59 (68) | 22 (22) | 61 (66) | 0 | 1.80 |
| **5 % loss, 40 ms RTT** | | | | | | |
| raw UDP | 5.05 (5.40) | lost (lost) | 21 (21) | lost (lost) | 179 | 1.29 |
| raw UDP, last 3 in each packet | 0.05 (0.10) | 44 (60) | 21 (21) | 73 (85) | 0 | 3.29 |
| velark-native | 0.15 (0.15) | 88 (91) | 21 (21) | 52 (74) | 0 | 3.06 |
| Quinn, datagrams | 5.00 (5.40) | lost (lost) | 21 (21) | 98 (113) | 0 | 1.84 |
| Quinn, stream per message | 0.15 (0.30) | 96 (113) | 21 (22) | 107 (110) | 0 | 1.97 |
| ENet, unreliable | 4.70 (5.40) | lost (lost) | 21 (21) | 1660 (2411) | 0 | 1.56 |
| ENet, reliable | 17.80 (31.45) | 2719 (7014) | 21 (22) | 2241 (6683) | 0 | 1.94 |
| **5 % loss, 100 ms RTT** | | | | | | |
| raw UDP | 5.15 (5.45) | lost (lost) | 51 (51) | lost (lost) | 179 | 1.29 |
| raw UDP, last 3 in each packet | 0.15 (0.20) | 111 (112) | 51 (51) | 118 (132) | 0 | 3.29 |
| velark-native | 0.30 (0.80) | 120 (140) | 51 (51) | 123 (148) | 0 | 4.49 |
| Quinn, datagrams | 5.20 (5.45) | lost (lost) | 52 (53) | 246 (283) | 0 | 1.78 |
| Quinn, stream per message | 5.70 (6.65) | 263 (266) | 54 (54) | 281 (285) | 0 | 1.87 |
| ENet, unreliable | 4.95 (5.30) | lost (lost) | 55 (68) | 2783 (lost) | 173 | 1.56 |
| ENet, reliable | 55.35 (70.30) | 5750 (20317) | 73 (197) | 5060 (9997) | 0 | 1.90 |
| **20 % loss, 100 ms RTT** | | | | | | |
| raw UDP | 20.95 (21.90) | lost (lost) | 51 (51) | lost (lost) | 735 | 1.29 |
| raw UDP, last 3 in each packet | 1.55 (2.10) | 363 (lost) | 51 (51) | 216 (360) | 28 | 3.29 |
| velark-native | 2.15 (2.50) | lost (lost) | 52 (53) | 186 (250) | 0 | 5.47 |
| Quinn, datagrams | 23.60 (23.75) | lost (lost) | 105 (123) | 780 (941) | 0 | 1.78 |
| Quinn, stream per message | 25.65 (31.90) | 1071 (1871) | 131 (148) | 1592 (2128) | 0 | 1.99 |
| ENet, unreliable | 21.30 (21.55) | lost (lost) | 1312 (1847) | 8744 (lost) | 268 | 1.59 |
| ENet, reliable | 98.40 (100.00) | lost (lost) | 7371 (12840) | lost (lost) | 601 | 2.35 |
| **10 % loss in outages of 80 ms, 100 ms RTT** | | | | | | |
| raw UDP | 9.40 (11.15) | lost (lost) | 51 (51) | lost (lost) | 373 | 1.29 |
| raw UDP, last 3 in each packet | 5.25 (6.95) | lost (lost) | 51 (51) | lost (lost) | 98 | 3.29 |
| velark-native | 4.75 (5.85) | lost (lost) | 51 (52) | 340 (357) | 0 | 5.07 |
| Quinn, datagrams | 10.15 (11.85) | lost (lost) | 53 (53) | 515 (575) | 0 | 1.78 |
| Quinn, stream per message | 11.40 (11.75) | 605 (800) | 54 (55) | 556 (720) | 0 | 1.91 |
| ENet, unreliable | 9.15 (10.85) | lost (lost) | 55 (57) | 2968 (10400) | 0 | 1.58 |
| ENet, reliable | 39.60 (59.20) | 6296 (lost) | 59 (540) | 5816 (lost) | 241 | 2.05 |

"Lost" as a percentile means that more messages than that never arrived. Wire bytes
count both directions and include 28 bytes of IP and UDP headers per packet.

## What this shows

* **velark-native delivers voice in time where Quinn and ENet do not**, once a repair
  has to fit into a long round trip. At 20 % loss it missed 2 %, Quinn and ENet at
  least 21 %. Its reliable events also have the shortest tail of the three.
* **It pays with bandwidth**, 1.3 to 3.5 times as much as Quinn or ENet here. Messages
  this small make that worse, since each copy travels in a packet of its own.
* **A simple trick does as well for less.** Plain UDP that repeats the two messages
  before in every packet missed about as much voice, at 100 ms RTT with 27 to 40 % less
  traffic. It has no encryption, no congestion control and does not guarantee
  events. velark-native could carry its copies the same way, but does not yet.
* **Nobody rides out an outage of 80 ms well** with a deadline of 150 ms and 100 ms of
  round trip.
* **Without loss all of them are equal** within the noise of this machine, apart from
  their overhead.

## How fair is it?

* Every transport runs in the modes that suit this traffic. ENet's packet throttle and
  its early disconnect are turned off. By default it dropped 4 % of the voice even
  without loss, because delays vary on a busy machine, and gave up at 20 % loss.
* ENet doubles its timeout with every loss of a message, and its reliable channels wait
  for the missing one. Three losses in a row stall such a channel for about two seconds.
  A busy machine inflates its timeout further.
* ENet is `rusty_enet`, a translation of the C library, not the C library itself.
  Neither it nor raw UDP encrypts anything.
* Quinn runs with its default settings. Tuning its acknowledgements or congestion
  control could improve it.
* Losses begin after the connection is up, so setup is not compared.
* This is one light workload on one machine with simulated loss. There is no bottleneck,
  no competing traffic and no real network in it. RakNet, Steam's sockets and commercial
  remote desktop protocols are missing.
