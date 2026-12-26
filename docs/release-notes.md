Ready-made programs. No Rust needed.

* **`velark-app`: talk to each other in a window.** Unpack, start it, type your name, press Start, and send your friends the invite. They paste it and press Join. On a Mac it is `Velark.app`.
* `velark-voice`: the same in a terminal, also for a room that runs on its own.
* `velark-share` and `velark-lan`: LAN games with friends, in the terminal.
* **`sdk`: the engine for your own game or program**, in C, C++, C# (Unity too) or Python. The README in that folder shows how.
* `velark-probe`: measures the connection between two devices.
* `velark-room`: chat, positions and reconnecting without sound, to try the framework.

If in doubt, wear headphones. The README in the package says more.

## New in 0.14.0

For those who build on the engine from C, C++, C# or Python.

* **Coming back is twice as fast.** The first message can travel with the handshake, and with a token of an earlier session its answer takes one round trip and not two: 102 ms where it was 204, at a round trip of 100 ms. It is off by default, because such a message is less well protected: whoever steals the key of the server can read it later, and can make one up. A first visit is no faster.
* **C# can receive without garbage**, into a buffer of your own. It was up to about 1 KB for each message. Measured with .NET Framework, not inside Unity.

## New in 0.13.0

* **Rooms, shared state, calls and streams from C, C++, C# and Python**, not only the bare engine. See `velark_kit.h`, `VelarkKit.cs` and `velark_kit.py` in `sdk`. Tested on one computer, not yet inside Unity, Unreal or Godot.
* **Messages arrive sooner after a short dropout**, as on Wi-Fi. With dropouts of 300 ms and a round trip of 40 ms, the slowest 1 % took 704 ms instead of 760, where 681 is the best possible. It costs up to 10 % more data around long ones. Simulated.
* **Connecting directly copes better with loss.** On a line that loses 10 % at a round trip of 20 ms, the slowest 1 % took 0.21 seconds instead of 0.51. Simulated.

## New in 0.12.0

This one is about the engine.

* **Use it from other languages.** The package has a library with one header for C and C++, and one file each for C# and Python. It starts no threads and never blocks a frame. Tested in all four on Linux and Windows, not yet inside Unity, Unreal or Godot.
* **Direct ways are found sooner**, for programs built on the framework (`velark-kit`). It always took 2.4 seconds, and now about five round trips: 0.11 seconds where one takes 20 ms. Both ends need 0.12.0 for it. Simulated.
* **Messages stay quick beside a big transfer**, and on lines whose speed goes up and down.
* **The engine does its encryption itself now**, as in the original project, without outside packages. It agrees with two well-known libraries in every test, but nobody independent has reviewed it.
* **`velark-probe`** is in the package: run it on two computers and it shows how good the way between them is.

## New in 0.11.0

* **Be right back.** One press, and your computer writes down what the others say until you return. Then you get a recap with decisions, tasks, questions and what was said to you. It all stays on your computer, everybody sees it, and everybody can say no.
* **Hear again what the network lost.** The last minute of each speaker can be asked for once more.
* **How is the connection?** in plain words, and as numbers in the report that you can copy.
* **Play LAN games together**: share one port with friends, each with an invite that you can take back.
* **A virtual LAN** in the manner of Hamachi, in the window and as `velark-lan` for the terminal: networks with an invite and a password, addresses that stay, direct ways or through the host, approval, kick and ban. New, and tried between two network namespaces on Linux only. On Windows it needs `wintun.dll` from wintun.net and administrator rights, and was not run with it yet.

Recaps, replay and being away need 0.11.0 on both sides. With older versions a call works as before.

## New in 0.10.0

* **Windows 11 no longer slows programs down that have no visible window.** It took the precise clock away from them after about three seconds. By what Microsoft writes that includes a minimised window, though only programs without any were measured. Files then crawled: on a line of 20 Mbit/s they went at about 6, and now at 19. All timing in a call runs on the same clock.
* **Files go through pipes**, up to 2.7 times as fast on fast or long lines: 90 Mbit/s of 100 with a round trip of 50 ms, 60 before. While such a file fills the line, chat takes a little longer, 72 ms where it was 30. Everybody involved and the room need 0.10.0 for that. With older ones files go as before.
* **The engine below** has pipes for any amount of data, and small data that goes at once or not at all, for those who build on it.

These were measured in simulations and on one computer, not between two homes.

It works together with 0.6.0 and newer, and invites stay the same.

If you come from a version before 0.5.0: private rooms need a new invite, and older programs refuse it.

No program can keep the people in a call from recording it.

**Experimental.** Nobody independent has checked the security, so do not use it for anything sensitive. The sound has been measured in simulated rooms and never been listened to, no real router was tried, no two homes were connected, push to talk was never tried beside a real game, no real headset was unplugged in a call, and the window has only been seen on Windows. The programs are not signed, so Windows and macOS warn before the first start. The `.sha256` files let you check a download.
