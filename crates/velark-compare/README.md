# velark-compare

Compares velark-native with other transports, in two ways: over a line of the Linux kernel, where
TCP can take part, and over a simulated relay for UDP.

## Is it "TCP, but faster"?

No. **On a clean and fast line TCP moves a file faster and for less processor time.** A game that
sends nothing but small messages over a line without loss gains nothing either: all transports, TCP
included, deliver nearly all of them within about 1 ms of each other. What velark-native is better at
is keeping small messages on time once packets get lost or a file shares the line, and up to 5 %
loss it still moves that file at nearly the speed of TCP with BBR. Some alternatives come close to
it or are ahead on some lines, see below.

This was measured with all transports over the same line of the Linux kernel, TCP with TLS 1.3
included, on 2026-12-27: 2800 runs, five for every figure. [LINES.md](LINES.md) has all figures with their spread.
"TCP one" sends everything over one connection, "TCP each" opens one for every kind of data.
It uses CUBIC unless it says BBR.

**A game beside a file on 20 Mbit/s.** Button presses that came later than 200 ms, in % / age of
the newest position that the server has, 99th percentile in ms / the file in Mbit/s. A line is
named after its round trip and its loss in each direction.

| Line | velark | TCP one | TCP one, BBR | TCP each | TCP each, BBR | Quinn | Quinn, BBR | ENet | KCP, told | GNS, told |
|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|
| 20 ms | 0 / 37 / 18.9 | 0 / 121 / 18.9 | 0.2 / 113 / 18.5 | 0 / 75 / 18.9 | 0 / 34 / 18.5 | 0 / 75 / 18.9 | 0 / 49 / 18.8 | 0 / 33 / 18.8 | 0 / 50 / 18.9 | 0 / 28 / 18.3 |
| 20 ms, 1 % | 0 / 38 / 18.2 | 0.5 / 206 / 5.8 | 0.2 / 119 / 18.4 | 0 / 56 / 5.9 | 0 / 66 / 18.3 | 0 / 41 / 6.8 | 0 / 60 / 18.7 | 0 / 43 / 5.7 | 0 / 102 / 13.9 | 0 / 29 / 18.1 |
| 20 ms, 5 % | 0 / 42 / 17.3 | 48 / 661 / 1.7 | 0.2 / 146 / 17.6 | 1.2 / 244 / 1.9 | 0.8 / 89 / 17.5 | 0 / 60 / 2.9 | 0 / 90 / 17.9 | 6.8 / 42 / 1.8 | 0 / 105 / 11.0 | 0 / 41 / 17.3 |
| 20 ms, 20 % | 0 / 52 / 14.2 | 100 / 14.2 s / 0.0 | 23 / 862 / 3.3 | 54 / 10.2 s / 0.1 | 67 / 3.3 s / 3.3 | 5.5 / 265 / 0.9 | 1.2 / 101 / 15.0 | 94 / 59 / 0.1 | 0.5 / 192 / 6.2 | 1.2 / 79 / 12.5 |
| 50 ms | 0 / 52 / 18.9 | 0 / 150 / 18.9 | 1.0 / 202 / 18.5 | 0 / 89 / 18.9 | 0 / 55 / 18.4 | 0 / 89 / 18.9 | 0 / 91 / 18.7 | 0 / 44 / 9.2 | 0 / 78 / 18.5 | 0 / 42 / 18.3 |
| 50 ms, 1 % | 0 / 57 / 17.8 | 34 / 417 / 2.3 | 1.0 / 201 / 18.2 | 0 / 98 / 2.3 | 0 / 108 / 18.2 | 0 / 73 / 2.6 | 0 / 92 / 18.6 | 0 / 57 / 6.0 | 0 / 132 / 11.6 | 0 / 45 / 18.1 |
| 50 ms, 5 % | 0 / 59 / 16.9 | 89 / 1.2 s / 0.7 | 1.8 / 260 / 17.4 | 3.2 / 188 / 0.8 | 0.2 / 132 / 17.3 | 0.2 / 111 / 1.1 | 0.5 / 105 / 17.9 | 5.8 / 57 / 2.2 | 0.2 / 166 / 9.3 | 0.5 / 57 / 17.3 |
| 50 ms, 20 % | 0 / 70 / 13.9 | 100 / 11.2 s / 0.0 | 44 / 448 / 4.8 | 72 / 3.9 s / 0.1 | 56 / 1.8 s / 4.4 | 12 / 358 / 0.4 | 9.8 / 122 / 15.0 | 89 / 75 / 0.1 | 6.0 / 291 / 5.5 | 25 / 216 / 7.6 |
| 150 ms | 0 / 108 / 18.9 | 2.5 / 291 / 18.9 | 2.8 / 507 / 18.6 | 0 / 138 / 18.8 | 0 / 312 / 18.8 | 0 / 139 / 18.8 | 0.2 / 142 / 18.7 | 0 / 93 / 3.1 | 0 / 135 / 7.8 | 0 / 93 / 18.3 |
| 150 ms, 1 % | 0 / 120 / 18.0 | 94 / 958 / 0.9 | 64 / 859 / 18.0 | 2.0 / 270 / 1.0 | 3.5 / 337 / 18.1 | 2.5 / 198 / 0.8 | 2.5 / 149 / 18.2 | 6.2 / 103 / 2.3 | 1.5 / 260 / 6.9 | 1.8 / 95 / 18.1 |
| 150 ms, 5 % | 0 / 119 / 16.9 | 100 / 2.5 s / 0.2 | 99 / 836 / 16.5 | 13 / 453 / 0.3 | 12 / 524 / 16.4 | 12 / 285 / 0.3 | 16 / 157 / 17.1 | 19 / 107 / 1.1 | 10 / 403 / 6.3 | 10 / 107 / 17.3 |
| 150 ms, 20 % | 0.2 / 128 / 14.5 | 100 / 10.6 s / 0.0 | 100 / 1.1 s / 1.6 | 86 / 3.2 s / 0.1 | 52 / 699 / 1.7 | 52 / 757 / 0.1 | 58 / 175 / 14.8 | 91 / 124 / 0.1 | 53 / 859 / 4.0 | 73 / 886 / 3.0 |
| 50 ms, 5 % in bursts | 0 / 70 / 16.1 | 100 / 17.5 s / 0.1 | 1.5 / 244 / 17.2 | 9.0 / 1.2 s / 1.5 | 1.0 / 142 / 17.2 | 17 / 1.1 s / 2.0 | 1.0 / 105 / 17.9 | 3.2 / 113 / 0.1 | 0 / 162 / 10.5 | 0.2 / 81 / 16.8 |
| 50 ms, jitter 5 ms | 0 / 72 / 18.9 | 0 / 164 / 17.1 | 19 / 283 / 18.0 | 0 / 82 / 17.3 | 0 / 92 / 18.3 | 0 / 86 / 0.7 | 0 / 98 / 7.1 | 0 / 51 / 8.4 | 0 / 105 / 13.8 | 0 / 50 / 16.1 |
| 50 ms, held up for 5-25 ms | 0 / 69 / 12.8 | 0 / 145 / 18.7 | 100 / 824 / 17.9 | 0 / 97 / 18.7 | 0.2 / 220 / 18.0 | 0 / 97 / 18.9 | 0 / 114 / 18.0 | 0 / 64 / 6.5 | 0 / 103 / 11.2 | 0 / 61 / 18.3 |
| 50 ms, 20 and 5 Mbit/s in turn | 1.5 / 220 / 11.0 | 44 / 513 / 11.7 | 36 / 724 / 8.1 | 21 / 297 / 11.5 | 37 / 408 / 8.0 | 19 / 236 / 11.7 | 46 / 240 / 11.7 | 1.0 / 195 / 6.7 | 0 / 107 / 5.1 | 0 / 43 / 4.5 |
| 50 ms, deep queue of 300 ms | 0 / 52 / 18.9 | 95 / 658 / 18.9 | 0.5 / 176 / 18.5 | 94 / 338 / 18.9 | 0 / 55 / 18.4 | 100 / 339 / 19.0 | 0 / 96 / 18.8 | 0 / 44 / 9.2 | 60 / 604 / 12.4 | 0 / 43 / 18.3 |

**The same game alone.** Voice later than 150 ms or lost, in % / age of the button presses, 99th
percentile in ms / age of the newest position, 99th percentile in ms.

| Line | velark | TCP one | TCP one, BBR | TCP each | TCP each, BBR | Quinn | Quinn, BBR | ENet | KCP | GNS | bare UDP |
|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|
| 20 ms | 0 / 12 / 28 | 0 / 11 / 28 | 0 / 11 / 28 | 0 / 12 / 28 | 0 / 12 / 28 | 0 / 12 / 28 | 0 / 12 / 28 | 0 / 12 / 27 | 0 / 12 / 28 | 0 / 11 / 27 | 0 / 12 / 28 |
| 20 ms, 1 % | 0 / 12 / 28 | 0 / 41 / 51 | 0 / 41 / 52 | 0 / 81 / 51 | 0 / 81 / 55 | 0 / 42 / 30 | 0 / 12 / 31 | 1.0 / 12 / 29 | 0 / 12 / 45 | 1.0 / 81 / 27 | 1.0 / 12 / 30 |
| 20 ms, 5 % | 0 / 15 / 42 | 2.4 / 216 / 250 | 0.7 / 68 / 111 | 3.6 / 258 / 259 | 1.3 / 131 / 92 | 0 / 48 / 42 | 0 / 48 / 42 | 4.7 / 44 / 41 | 0 / 51 / 65 | 4.1 / 131 / 41 | 4.4 / lost / 42 |
| 20 ms, 20 % | 0 / 22 / 44 | 68 / 5.0 s / 4.0 s | 46 / 3.7 s / 3.7 s | 75 / lost / 3.3 s | 62 / 6.1 s / 3.4 s | 0.1 / 112 / 58 | 0.1 / 111 / 58 | 22 / 12.0 s / 63 | 0.4 / 112 / 139 | 21 / 252 / 60 | 21 / lost / 66 |
| 50 ms | 0 / 27 / 43 | 0 / 27 / 43 | 0 / 27 / 43 | 0 / 27 / 43 | 0 / 27 / 43 | 0 / 27 / 43 | 0 / 27 / 43 | 0 / 26 / 42 | 0 / 27 / 43 | 0 / 26 / 42 | 0 / 27 / 43 |
| 50 ms, 1 % | 0 / 26 / 43 | 0 / 87 / 99 | 0 / 86 / 98 | 0 / 76 / 99 | 0 / 76 / 105 | 0 / 43 / 44 | 0 / 43 / 43 | 1.0 / 38 / 44 | 0 / 37 / 85 | 1.1 / 185 / 43 | 1.2 / 27 / 44 |
| 50 ms, 5 % | 0 / 31 / 50 | 2.2 / 233 / 244 | 0.3 / 144 / 133 | 2.0 / 275 / 249 | 0.3 / 176 / 125 | 0.3 / 94 / 57 | 0.1 / 93 / 57 | 5.1 / 113 / 56 | 0.3 / 96 / 106 | 5.2 / 235 / 56 | 4.9 / lost / 57 |
| 50 ms, 20 % | 0 / 65 / 60 | 89 / lost / 11.2 s | 18 / 1.8 s / 1.8 s | 64 / 3.9 s / 3.2 s | 35 / 7.3 s / 2.6 s | 3.1 / 166 / 78 | 3.0 / 186 / 76 | 21 / 5.8 s / 76 | 12 / 326 / 258 | 20 / 446 / 74 | 21 / lost / 80 |
| 150 ms | 0 / 77 / 93 | 0 / 77 / 93 | 0.4 / 109 / 126 | 0 / 76 / 93 | 0 / 77 / 98 | 0 / 77 / 93 | 0 / 77 / 93 | 0 / 76 / 92 | 0 / 77 / 93 | 0 / 76 / 92 | 0 / 77 / 93 |
| 150 ms, 1 % | 0 / 82 / 93 | 9.8 / 257 / 269 | 12 / 256 / 269 | 6.1 / 276 / 267 | 6.8 / 227 / 264 | 1.2 / 261 / 141 | 1.1 / 243 / 94 | 1.1 / 190 / 94 | 5.3 / 236 / 238 | 0.9 / 336 / 94 | 1.1 / 77 / 96 |
| 150 ms, 5 % | 0 / 84 / 96 | 52 / 612 / 624 | 43 / 378 / 389 | 33 / 327 / 408 | 30 / 377 / 366 | 8.5 / 327 / 201 | 5.3 / 246 / 107 | 5.1 / 239 / 106 | 26 / 286 / 259 | 5.3 / 435 / 106 | 5.0 / lost / 107 |
| 150 ms, 20 % | 0 / 96 / 107 | 99 / lost / 5.8 s | 90 / 670 / 676 | 88 / 2.8 s / 4.1 s | 74 / 826 / 777 | 43 / 1.3 s / 519 | 20 / 480 / 126 | 22 / 5.7 s / 125 | 82 / 587 / 817 | 21 / 976 / 125 | 21 / lost / 129 |
| 50 ms, 5 % in bursts | 0 / 80 / 80 | 92 / lost / 18.3 s | 25 / 3.7 s / 3.7 s | 29 / 3.7 s / 3.9 s | 2.5 / 279 / 236 | 11 / 1.1 s / 1.1 s | 1.6 / 167 / 116 | 5.0 / 213 / 113 | 0.9 / 117 / 159 | 5.2 / 236 / 125 | 4.6 / lost / 119 |
| 50 ms, jitter 5 ms | 0 / 38 / 50 | 0 / 36 / 50 | 0 / 38 / 51 | 0 / 37 / 50 | 0 / 38 / 50 | 0 / 37 / 50 | 0 / 37 / 50 | 0 / 38 / 49 | 0 / 37 / 50 | 0 / 36 / 49 | 0 / 38 / 50 |
| 50 ms, held up for 5-25 ms | 0 / 47 / 60 | 0 / 48 / 61 | 0 / 49 / 61 | 0 / 48 / 61 | 0 / 47 / 61 | 0 / 48 / 60 | 0 / 47 / 60 | 0 / 48 / 61 | 0 / 48 / 60 | 0 / 47 / 60 | 0 / 48 / 61 |
| 50 ms, 20 and 5 Mbit/s in turn | 0 / 27 / 43 | 0 / 27 / 43 | 0 / 27 / 43 | 0 / 26 / 43 | 0 / 27 / 43 | 0 / 26 / 43 | 0 / 26 / 43 | 0 / 26 / 42 | 0 / 27 / 43 | 0 / 26 / 42 | 0 / 27 / 43 |
| 50 ms, deep queue of 300 ms | 0 / 27 / 43 | 0 / 26 / 43 | 0 / 27 / 43 | 0 / 27 / 43 | 0 / 27 / 43 | 0 / 27 / 43 | 0 / 27 / 43 | 0 / 26 / 42 | 0 / 27 / 43 | 0 / 26 / 42 | 0 / 27 / 43 |

**A file alone.** Mbit/s / processor seconds per gigabyte of both programs together. "–": it moved
too little to tell. Each line ran on a machine of its own, so compare along the rows only.

| Line | velark | TCP one | TCP one, BBR | Quinn | Quinn, BBR | ENet | KCP, told | GNS, told |
|---|--:|--:|--:|--:|--:|--:|--:|--:|
| no limit | 2645 / 3.8 | 3578 / 2.64 | 3595 / 2.63 | 2481 / 3.94 | 2406 / 4.02 | 1549 / 8.52 | 1098 / 6.57 | 658.7 / 12.36 |
| no limit, 64 kB blocks | 9379 / 1.00 | 16646 / 0.44 | 14977 / 0.51 | 8229 / 0.84 | 7893 / 0.86 | 1590 / 8.33 | 1115 / 6.33 | 659.8 / 11.78 |
| 1 Gbit/s, 20 ms | 895.8 / 7.88 | 955.0 / 10.11 | 934.1 / 10.03 | 946.8 / 9.76 | 944.9 / 9.72 | 26.0 / – | 549.1 / 10.99 | 493.2 / 22.14 |
| 100 Mbit/s, 20 ms | 95.0 / 7.35 | 95.5 / 4.59 | 93.5 / 4.34 | 94.9 / 13.08 | 94.0 / 17.21 | 26.1 / – | 95.4 / 7.66 | 91.8 / 15.64 |
| 100 Mbit/s, 50 ms | 94.4 / 9.97 | 95.5 / 5.14 | 93.1 / 5.07 | 94.9 / 19.13 | 89.8 / 21.88 | 10.5 / – | 65.8 / – | 91.8 / 21.43 |
| 100 Mbit/s, 150 ms | 92.9 / 4.73 | 79.1 / 2.65 | 88.8 / 3.56 | 97.0 / 9.1 | 80.0 / 10.87 | 3.5 / – | 35.1 / – | 91.8 / 9.63 |
| 100 Mbit/s, 50 ms, 1 % | 91.0 / 5.2 | 2.4 / – | 92.0 / 0.43 | 2.6 / – | 87.2 / 11.02 | 7.4 / – | 54.8 / – | 90.8 / 13.1 |

**A new connection**, from the call to the arrival of its first message, median / 99th percentile
in ms. "Early data" goes with the first packet to a server known from before.

| Line | velark | velark, early data | TCP one | TCP, early data | Quinn | Quinn, early data | ENet | GNS |
|---|--:|--:|--:|--:|--:|--:|--:|--:|
| 20 ms | 31 / 32 | 11 / 11 | 53 / 53 | 32 / 32 | 33 / 34 | 12 / 12 | 30 / 30 | 52 / 53 |
| 50 ms | 76 / 76 | 26 / 26 | 127 / 128 | 76 / 76 | 77 / 78 | 26 / 26 | 75 / 75 | 127 / 128 |
| 150 ms | 226 / 226 | 76 / 76 | 378 / 380 | 227 / 227 | 228 / 231 | 77 / 77 | 225 / 225 | 377 / 378 |
| 50 ms, 5 % | 76 / 234 | 26 / 176 | 127 / 1.4 s | 77 / 1.1 s | 78 / 1.1 s | 27 / 1.1 s | 75 / 1.6 s | 127 / 1.1 s |
| 150 ms, 5 % | 226 / 683 | 76 / 227 | 378 / 1.4 s | 227 / 1.3 s | 228 / 1.4 s | 77 / 1.4 s | 225 / 1.7 s | 377 / 1.4 s |
| 50 ms, 20 % | 76 / 1.0 s | 26 / 477 | 385 / 6.9 s | 330 / 3.5 s | 485 / 5.3 s | 26 / 2.9 s | 76 / lost | 627 / 2.7 s |

### Where velark-native is behind

* **A file on a clean line.** Without a limit TCP was 1.35 times as fast (3578 against 2645 Mbit/s),
  and velark-native took 1.4 times its processor time. With a network card that takes blocks of 64 kB
  TCP was 1.8 times as fast (16.6 against 9.4 Gbit/s) for less than half the processor time. At
  1 Gbit/s and 20 ms it was behind TCP and Quinn, 896 against 955 and 947 Mbit/s. At 100 Mbit/s
  the difference is about 1 %, at 150 ms Quinn was 4 % faster. TCP took less processor time on every line
  but the one with 1 Gbit/s, Quinn only with blocks of 64 kB.
* **A file on a line with loss.** Up to 50 ms of round trip and 5 % loss it was 1 to 3 % slower than TCP with BBR and
  3 to 6 % slower than Quinn with BBR, with losses in bursts 6 and 10 %. At 50 ms and
  20 % loss Quinn with BBR was 7 % faster, and TCP far slower. At 150 ms they are level.
* **A line that holds packets back for 5 to 25 ms**, as some radio links do. The file got 12.8 Mbit/s,
  with TCP 17.9 to 18.7, and the rate varied most between the runs (see LINES.md). Small messages beside it were older than with KCP and GNS.
* **A line with jitter.** Beside a file the button presses were 61 ms old (99th percentile), with KCP, GNS and ENet 38 to 43.
  Their files were slower, the best of them 16.1 against 18.9 Mbit/s. Alone, 1 % of the positions got lost to newer ones.
* **A line that gets slower.** Where 20 and 5 Mbit/s take turns, 1.5 % of the button presses and
  3.5 % of the voice came too late. That is far better than TCP and Quinn, but KCP and GNS missed none. Their
  file is slower. velark-native's was slower than that of TCP with CUBIC and of Quinn, 11.0 against 11.5 to 11.7 Mbit/s.
* **The queue that its own file builds.** On 20 Mbit/s without loss small messages were 10 to 13 ms older
  beside a file than alone (99th percentile). KCP and GNS, whose file does not fill the line or was told
  its rate, had less of a queue. ENet stayed lower as well, and at 20 ms TCP with BBR on several connections.
* **Positions that need every update.** The `latest` channel gives up a position once a newer one is
  there. At 20 ms and 5 % loss 5.1 % of them never arrived, where Quinn, which repeats each, lost almost none. For
  a game only the newest counts, and there velark-native was level or ahead without a file.
* **Without loss GNS is about 1 ms quicker.** Its program looks for work every 0.25 ms, while
  the others wait for timers of Tokio, which count whole milliseconds.
* **A new connection** of velark-native without early data is of course slower than one of Quinn with it. Like for like the two and ENet are level.

<details>
<summary>Every figure in which another transport was ahead, listed by a fixed rule</summary>

Shares, rates and processor time are listed when the ranges of the five runs do not touch, ages when
the 99th percentile is lower by more than 1 ms and a tenth. `tests/behind.awk` makes this list.
"Lost" as an age means that more than 1 % never arrived. That includes positions given up for newer ones.

**A game alone**

| Figure | Line | velark | Ahead of it |
|---|---|--:|---|
| Positions: % later than 100 ms or lost | 20 ms, 1 % | 0.9 | tcp-one 0.0, tcp-one-bbr 0.0, tcp-each 0.0, tcp-each-bbr 0.0, quinn 0.0, quinn-bbr 0.0, enet-reliable 0.0, kcp 0.0 |
| Positions: % later than 100 ms or lost | 20 ms, 5 % | 5.1 | tcp-one-bbr 1.0, tcp-each-bbr 0.8, quinn 0.0, quinn-bbr 0.0, kcp 0.0, gns-reliable 2.3 |
| Positions: % later than 100 ms or lost | 20 ms, 20 % | 4.0 | quinn 1.1, kcp 3.0 |
| Positions: % later than 100 ms or lost | 50 ms, jitter 5 ms | 1.0 | tcp-one 0.0, tcp-one-bbr 0.0, tcp-each 0.0, tcp-each-bbr 0.0, quinn 0.0, quinn-bbr 0.0, quinn-datagrams 0.0, enet-reliable 0.0, kcp 0.0, gns 0.0, gns-reliable 0.0, udp 0.0 |
| Positions: age in ms, p99 | 20 ms | 11.9 | gns 10.7, gns-reliable 10.7 |
| Positions: age in ms, p99 | 20 ms, 5 % | lost | tcp-one 239, tcp-one-bbr 95.3, tcp-each 247, tcp-each-bbr 81.8, quinn 48.2, quinn-bbr 48.0, enet-reliable 58.9, kcp 52.0, gns-reliable 110 |
| Positions: age in ms, p99 | 20 ms, 20 % | lost | tcp-one 4974, tcp-one-bbr 3731, tcp-each 3400, tcp-each-bbr 3625, quinn 104, kcp 135, gns-reliable 251 |
| Positions: age in ms, p99 | 50 ms, 20 % | lost | tcp-one-bbr 1770, tcp-each 3947, tcp-each-bbr 1910, enet-reliable 13528, kcp 249, gns-reliable 359 |
| Positions: age in ms, p99 | 150 ms, 20 % | lost | tcp-one-bbr 677, tcp-each 4067, tcp-each-bbr 761, enet-reliable 9009, kcp 806, gns-reliable 812 |
| Positions: age in ms, p99 | 50 ms, 5 % in bursts | lost | tcp-one-bbr 3698, tcp-each 7868, tcp-each-bbr 214, enet-reliable 213, kcp 150, gns-reliable 236 |
| Positions: age in ms, p99 | 50 ms, jitter 5 ms | 42.0 | tcp-one 37.6, tcp-each 37.5, tcp-each-bbr 37.5, quinn 37.5, quinn-bbr 37.3, quinn-datagrams 37.5, enet-reliable 37.3, kcp 37.7, gns 36.9, gns-reliable 36.6, udp 37.6 |
| Voice: age in ms, p99 | 20 ms | 11.8 | gns 10.7, gns-reliable 10.7 |
| Button presses: age in ms, p99 | 20 ms | 11.9 | gns 10.7, gns-reliable 10.7 |

**A game beside a file**

| Figure | Line | velark | Ahead of it |
|---|---|--:|---|
| Positions: % later than 100 ms or lost | 20 ms, 1 % | 0.8 | tcp-each 0.0, tcp-each-bbr 0.0, quinn 0.0, kcp 0.0 |
| Positions: % later than 100 ms or lost | 20 ms, 5 % | 2.2 | quinn 0.0, kcp 0.0, kcp-told 0.8 |
| Positions: % later than 100 ms or lost | 20 ms, 20 % | 7.6 | kcp 1.6 |
| Positions: % later than 100 ms or lost | 50 ms, 1 % | 0.6 | kcp 0.0 |
| Positions: % later than 100 ms or lost | 150 ms | 0.9 | enet 0.0, kcp 0.0, gns 0.0, gns-told 0.0 |
| Positions: % later than 100 ms or lost | 50 ms, 5 % in bursts | 5.1 | kcp 1.6 |
| Positions: % later than 100 ms or lost | 50 ms, jitter 5 ms | 2.2 | tcp-each 0.0, tcp-each-bbr 0.5, quinn 0.0, kcp 0.0, gns 0.0, gns-told 0.0 |
| Positions: % later than 100 ms or lost | 50 ms, held up for 5-25 ms | 3.3 | tcp-each 0.0, quinn 0.0, enet 0.0, kcp 0.0, kcp-told 0.5, gns 0.0, gns-told 0.0 |
| Positions: % later than 100 ms or lost | 50 ms, 20 and 5 Mbit/s in turn | 4.8 | kcp 0.0, kcp-told 0.8, gns 0.0, gns-told 0.0 |
| Positions: age in ms, p99 | 20 ms | 22.4 | tcp-each-bbr 19.8, enet 17.8, kcp 18.9, gns 15.4, gns-told 11.6 |
| Positions: age in ms, p99 | 20 ms, 1 % | 25.5 | gns 19.1 |
| Positions: age in ms, p99 | 20 ms, 5 % | lost | tcp-one 656, tcp-one-bbr 137, tcp-each 233, tcp-each-bbr 80.0, quinn 56.0, quinn-bbr 130, kcp 48.2, kcp-told 95.2 |
| Positions: age in ms, p99 | 20 ms, 20 % | lost | tcp-one-bbr 846, tcp-each 9975, tcp-each-bbr 3311, kcp 111, kcp-told 180 |
| Positions: age in ms, p99 | 50 ms | 37.9 | enet 29.4, kcp 29.5, gns 30.3, gns-told 26.5 |
| Positions: age in ms, p99 | 50 ms, 1 % | 45.9 | gns 39.1 |
| Positions: age in ms, p99 | 50 ms, 5 % | lost | tcp-one 1141, tcp-one-bbr 249, tcp-each 175, tcp-each-bbr 127, kcp 133, kcp-told 154 |
| Positions: age in ms, p99 | 50 ms, 20 % | lost | tcp-one-bbr 436, tcp-each 4060, tcp-each-bbr 1783, kcp 260, kcp-told 283 |
| Positions: age in ms, p99 | 150 ms | 90.2 | enet 79.0, kcp 78.1, gns 80.4, gns-told 76.6 |
| Positions: age in ms, p99 | 150 ms, 1 % | 114 | gns 80.7 |
| Positions: age in ms, p99 | 150 ms, 5 % | lost | tcp-one 2526, tcp-one-bbr 740, tcp-each 444, tcp-each-bbr 509, kcp 320, kcp-told 392 |
| Positions: age in ms, p99 | 150 ms, 20 % | lost | tcp-one-bbr 1110, tcp-each 4602, tcp-each-bbr 692, kcp 643, kcp-told 843 |
| Positions: age in ms, p99 | 50 ms, 5 % in bursts | lost | tcp-one-bbr 232, tcp-each 1787, tcp-each-bbr 132, kcp 137, kcp-told 154 |
| Positions: age in ms, p99 | 50 ms, jitter 5 ms | lost | tcp-one 155, tcp-one-bbr 275, tcp-each 70.4, tcp-each-bbr 79.6, quinn 76.5, quinn-bbr 156, kcp 38.0, kcp-told 93.6, gns 40.6, gns-told 38.7 |
| Positions: age in ms, p99 | 50 ms, held up for 5-25 ms | lost | tcp-one 133, tcp-one-bbr 814, tcp-each 85.6, tcp-each-bbr 210, quinn 85.4, quinn-bbr 140, enet 52.6, kcp 48.6, kcp-told 92.1, gns 50.6, gns-told 48.1 |
| Positions: age in ms, p99 | 50 ms, 20 and 5 Mbit/s in turn | lost | tcp-one 502, tcp-one-bbr 714, tcp-each 281, tcp-each-bbr 397, quinn 223, enet 185, kcp 34.1, kcp-told 95.4, gns 30.5, gns-told 27.6 |
| Positions: age in ms, p99 | 50 ms, deep queue of 300 ms | 38.0 | enet 29.6, kcp 28.5, gns 30.4, gns-told 26.6 |
| Newest position there: age in ms, p99 | 20 ms | 36.8 | enet 33.0, kcp 32.3, gns 30.5, gns-told 27.7 |
| Newest position there: age in ms, p99 | 20 ms, 1 % | 38.2 | gns 31.6, gns-told 28.7 |
| Newest position there: age in ms, p99 | 50 ms | 52.4 | enet 44.0, kcp 43.2, gns 45.4, gns-told 42.3 |
| Newest position there: age in ms, p99 | 50 ms, 1 % | 57.3 | gns 46.5, gns-told 44.7 |
| Newest position there: age in ms, p99 | 150 ms | 108 | enet 92.6, kcp 92.9, gns 95.5, gns-told 92.6 |
| Newest position there: age in ms, p99 | 150 ms, 1 % | 120 | enet 103, gns 96.5, gns-told 94.7 |
| Newest position there: age in ms, p99 | 150 ms, 5 % | 119 | enet 107, gns 108, gns-told 107 |
| Newest position there: age in ms, p99 | 50 ms, jitter 5 ms | 71.6 | enet 51.2, kcp 50.1, gns 51.8, gns-told 50.3 |
| Newest position there: age in ms, p99 | 50 ms, held up for 5-25 ms | 69.2 | kcp 60.8, gns-told 60.8 |
| Newest position there: age in ms, p99 | 50 ms, 20 and 5 Mbit/s in turn | 220 | enet 195, kcp 44.4, kcp-told 107, gns 45.5, gns-told 43.2 |
| Newest position there: age in ms, p99 | 50 ms, deep queue of 300 ms | 52.3 | enet 44.1, kcp 42.9, gns 45.5, gns-told 42.6 |
| Voice: % later than 150 ms or lost | 50 ms, 20 and 5 Mbit/s in turn | 3.5 | kcp 0.0, kcp-told 0.0, gns 0.0, gns-told 0.0 |
| Voice: age in ms, p99 | 20 ms | 22.4 | tcp-each-bbr 20.0, enet 17.8, kcp 19.5, gns 15.4, gns-told 11.6 |
| Voice: age in ms, p99 | 20 ms, 1 % | 25.5 | gns 19.1, gns-told 12.5 |
| Voice: age in ms, p99 | 50 ms | 38.2 | enet 29.3, kcp 30.7, gns 30.4, gns-told 26.5 |
| Voice: age in ms, p99 | 150 ms | 90.1 | enet 79.0, kcp 78.7, gns 80.4, gns-told 76.6 |
| Voice: age in ms, p99 | 150 ms, 1 % | 112 | gns-told 76.7 |
| Voice: age in ms, p99 | 50 ms, jitter 5 ms | 58.9 | enet 39.8, kcp 37.7, gns 40.6, gns-told 38.9 |
| Voice: age in ms, p99 | 50 ms, held up for 5-25 ms | 58.0 | enet 52.3, kcp 49.1, gns 50.5, gns-told 48.1 |
| Voice: age in ms, p99 | 50 ms, 20 and 5 Mbit/s in turn | lost | tcp-one 501, tcp-one-bbr 718, tcp-each 276, tcp-each-bbr 403, quinn 224, quinn-bbr 225, enet 186, kcp 33.8, kcp-told 98.1, gns 30.5, gns-told 27.6 |
| Voice: age in ms, p99 | 50 ms, deep queue of 300 ms | 38.2 | enet 29.4, kcp 29.5, gns 30.4, gns-told 26.6 |
| Button presses: % later than 200 ms or lost | 50 ms, 20 and 5 Mbit/s in turn | 1.5 | kcp 0.0, kcp-told 0.0, gns 0.0, gns-told 0.0 |
| Button presses: age in ms, p99 | 20 ms | 22.3 | tcp-each-bbr 20.0, enet 17.8, kcp 19.4, gns 15.3, gns-told 11.6 |
| Button presses: age in ms, p99 | 20 ms, 1 % | 24.2 | kcp 16.5 |
| Button presses: age in ms, p99 | 50 ms | 38.2 | enet 29.8, kcp 31.4, gns 30.2, gns-told 26.5 |
| Button presses: age in ms, p99 | 150 ms | 89.9 | kcp 78.7, gns 80.4, gns-told 76.6 |
| Button presses: age in ms, p99 | 50 ms, jitter 5 ms | 60.6 | enet 42.6, kcp 37.6, gns 39.7, gns-told 38.8 |
| Button presses: age in ms, p99 | 50 ms, held up for 5-25 ms | 57.9 | kcp 48.4, gns 49.9, gns-told 47.8 |
| Button presses: age in ms, p99 | 50 ms, 20 and 5 Mbit/s in turn | 215 | kcp 36.7, kcp-told 95.9, gns 30.4, gns-told 27.6 |
| Button presses: age in ms, p99 | 50 ms, deep queue of 300 ms | 38.1 | enet 29.9, kcp 29.2, gns 30.4, gns-told 26.6 |
| File: Mbit/s | 20 ms, 1 % | 18.2 | tcp-one-bbr 18.4, tcp-each-bbr 18.3, quinn-bbr 18.7 |
| File: Mbit/s | 20 ms, 5 % | 17.3 | tcp-one-bbr 17.6, quinn-bbr 17.9 |
| File: Mbit/s | 50 ms, 1 % | 17.8 | tcp-one-bbr 18.2, tcp-each-bbr 18.2, quinn-bbr 18.6, gns-told 18.1 |
| File: Mbit/s | 50 ms, 5 % | 16.9 | tcp-one-bbr 17.4, tcp-each-bbr 17.3, quinn-bbr 17.9, gns-told 17.3 |
| File: Mbit/s | 50 ms, 20 % | 13.9 | quinn-bbr 15.0 |
| File: Mbit/s | 50 ms, 5 % in bursts | 16.1 | tcp-each-bbr 17.2, quinn-bbr 17.9 |
| File: Mbit/s | 50 ms, held up for 5-25 ms | 12.8 | tcp-one 18.7, tcp-one-bbr 17.9, tcp-each 18.7, tcp-each-bbr 18.0, quinn 18.9, quinn-bbr 18.0, gns-told 18.3 |
| File: Mbit/s | 50 ms, 20 and 5 Mbit/s in turn | 11.0 | tcp-one 11.7, tcp-each 11.5, quinn 11.7, quinn-bbr 11.7 |
| File: Mbit/s | 50 ms, deep queue of 300 ms | 18.9 | quinn 19.0 |

**A file alone**

| Figure | Line | velark | Ahead of it |
|---|---|--:|---|
| File: Mbit/s | no limit | 2645.3 | tcp-one 3577.9, tcp-one-bbr 3594.9 |
| File: Mbit/s | no limit, 64 kB blocks | 9378.7 | tcp-one 16646.0, tcp-one-bbr 14976.9 |
| File: Mbit/s | 1 Gbit/s, 20 ms | 895.8 | tcp-one 955.0, tcp-one-bbr 934.1, quinn 946.8, quinn-bbr 944.9 |
| File: Mbit/s | 100 Mbit/s, 20 ms | 95.0 | tcp-one 95.5 |
| File: Mbit/s | 100 Mbit/s, 50 ms | 94.4 | tcp-one 95.5, quinn 94.9 |
| File: Mbit/s | 100 Mbit/s, 150 ms | 92.9 | quinn 97.0 |
| Processor seconds per gigabyte, client and server | no limit | 3.80 | tcp-one 2.64, tcp-one-bbr 2.63 |
| Processor seconds per gigabyte, client and server | no limit, 64 kB blocks | 1.00 | tcp-one 0.44, tcp-one-bbr 0.51, quinn 0.84, quinn-bbr 0.86 |
| Processor seconds per gigabyte, client and server | 100 Mbit/s, 20 ms | 7.35 | tcp-one 4.59, tcp-one-bbr 4.34 |
| Processor seconds per gigabyte, client and server | 100 Mbit/s, 50 ms | 9.97 | tcp-one 5.14, tcp-one-bbr 5.07 |
| Processor seconds per gigabyte, client and server | 100 Mbit/s, 150 ms | 4.73 | tcp-one 2.65, tcp-one-bbr 3.56 |
| Processor seconds per gigabyte, client and server | 100 Mbit/s, 50 ms, 1 % | 5.20 | tcp-one-bbr 0.43 |
| Processor seconds per gigabyte, whole machine | no limit | 4.54 | tcp-one 2.97, tcp-one-bbr 2.97 |
| Processor seconds per gigabyte, whole machine | no limit, 64 kB blocks | 1.55 | tcp-one 0.70, tcp-one-bbr 0.80 |

**A new connection and its first message**

| Figure | Line | velark | Ahead of it |
|---|---|--:|---|
| Button presses: age in ms, p99 | 20 ms | 31.6 | quinn-early 12.3 |
| Button presses: age in ms, p99 | 50 ms | 76.1 | quinn-early 26.5 |
| Button presses: age in ms, p99 | 150 ms | 226 | quinn-early 77.3 |

</details>

### What was measured, and what it does not show

* **The commit.** `try/second`, d64b314: main at 1d1c757 with the pull requests 292 and 294 to 319. The engine
  in main at dcb1329 is the same but for three later changes, which were not measured: a limit on how
  often a peer may change keys (#323), handshakes that are handed out evenly (#324) and a second
  way to flush, `flush_all`, which this program does not call. An engine without #297, which
  makes `flush` stop after about 0.1 ms, was run in turn with `try/second` on one machine, five times
  on six of the lines: the ranges of the runs overlap on all of them.
* **The machines** are virtual machines of GitHub (`ubuntu-latest`) with 4 cores, 16 GB, Linux 7.0.0-1024-azure or
  7.0.0-1021-aws and seven models of AMD EPYC and Intel Xeon processors. Built with Rust 1.101.0, GNS with GCC 15.2.0 and OpenSSL 3.5.5.
* **Failures.** 5 of 2800 runs, all of Quinn with BBR and a file alone at 100 Mbit/s: it closed the connection with "too
  many gaps in stream buffer". Its figures there come from the other runs. No run was repeated.
* "KCP, told" and "GNS, told" know the rate of the line from the script. A program on the internet does not.
  Without that their file was much slower, see LINES.md.
* It is a simulated line on one machine. No other flows share it, so nothing here says how fair any of them is to others.
  All data goes one way.
* 20 % loss is rare on real lines. Congestion control that takes loss for congestion, as CUBIC does, has to give up there.
* Processor time of a program leaves out what the kernel does for it in interrupts. LINES.md has that of the whole machine as well.

### How the lines were measured

```sh
sudo apt-get install libssl-dev libprotobuf-dev protobuf-compiler ninja-build cmake   # for GNS only
crates/velark-compare/tests/gns.sh ../gns                                             # fetches and builds v1.6.1
cargo build --release --locked -p velark-compare
for program in game both bulk setup; do
  sudo GNS=../gns/gns crates/velark-compare/tests/lines.sh target/release/lines $program out 5
done
target/release/lines report out
```

A last argument to `lines.sh`, the name of one line, runs only that. This is how it was spread
over machines: one line on each, with every transport on it, one after the other, five times over.

* **The line.** Client and server are processes in network namespaces of their own, two routers in
  namespaces between them. The first has `tbf` with the rate and its queue towards the server, the
  second `netem` with half the round trip and the loss in each direction. Loss is seeded by the
  number of the run. The way back has no rate limit. Every run gets new namespaces.
  Hardware addresses are set beforehand. An earlier full run looked them up through the loss, which
  made some TCP connections fail with "No route to host", so all of it was measured again.
* **Segmentation offload is off** on every interface. With it Linux hands TCP, and UDP with GSO,
  over in blocks of up to 64 kB, which `netem` would lose as a whole. TCP makes such blocks
  even then and splits them only behind the queue of the sender's own interface, so nothing is
  delayed or lost there: the routers do it. A counter in the first router stops the script if a
  packet above 1500 bytes passes. Only the line "64 kB blocks" has offload on, to show what a
  server with a good network card gains. It has neither loss nor a limit.
* **Clocks.** Both ends read the clock of one machine, with `chrony` stopped, so ages need no
  correction. They count from when a message was due, so a sender that is held up shows. A run is
  repeated, up to twice, if the 99th percentile of the sender's lateness exceeds 10 ms.
* **Traffic**, all from the client to the server: a position of 64 bytes 60 times a second, voice of
  120 bytes every 20 ms, a button press of 40 bytes every 50 ms, a file as fast as it goes.
  A run lasts 22 s, for the file alone 12 s. The first two do not count. What has not arrived 5 s
  after the end counts as lost. `setup` opens 50 connections a run, one every 100 ms.

| | Settings |
|---|---|
| velark | `latest` for positions, `unordered` for voice, each with its deadline as `max_age`, `reliable` for presses and the file. The file has the largest `window` there is, 2048, and the lowest priority. |
| tcp | rustls with TLS 1.3 and AES-256-GCM, `TCP_NODELAY`, the kernel's default buffers. *one*: everything on one connection. *each*: one connection per kind of data. *bbr*: BBR version 1 of the kernel, else CUBIC. Beside a game `tcp_notsent_lowat` is 8 kB and the file goes in pieces of 4 kB, so that small messages do not wait behind megabytes. |
| quinn | One stream for presses, one for the file, and one for every position and voice message, reset at its deadline. *datagrams*: positions and voice in datagrams. Priorities as with velark. Windows of 8 MiB for a stream. CUBIC, or Quinn's BBR. |
| enet | `rusty_enet`. Positions unreliable, voice unsequenced, presses and the file reliable, each on a channel of its own. *reliable*: all reliable. Throttle and early disconnect are off. No encryption. |
| kcp | The `kcp` crate, a conversation for each kind, nodelay 1, interval 10 ms, fast resend 2, no congestion window except for the file. *told*: the file has none either, but a window that fits the line, which the script tells it. No encryption. |
| gns | Valve's GameNetworkingSockets 1.6.1 with a lane for each kind, positions and voice unreliable without Nagle. It has no congestion control: *gns* sends at its default of 256 KiB/s, *told* at 95 % of the lowest rate of the line, which the script tells it. *reliable*: positions and voice are reliable as well. |
| udp | Each message once, no encryption: what the line itself does. |

All UDP transports get a receive buffer of 2 MiB (`net.core.rmem_max` is raised for that). They
use AES-256-GCM where they encrypt. velark authenticates both ends, TLS here only the server.

## Over a simulated relay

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
  no competing traffic and no real network in it. TCP and Steam's sockets
  are in the comparison above, RakNet and commercial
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
