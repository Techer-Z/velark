Ready-made programs. No Rust needed.

* **`velark-app`: talk to each other in a window.** Unpack, start it, type your name, press Start, and send your friends the invite. They paste it and press Join. On a Mac it is `Velark.app`.
* `velark-voice`: the same in a terminal, also for a room that runs on its own.
* `velark-room`: chat, positions and reconnecting without sound, to try the framework.

If in doubt, wear headphones. The README in the package says more.

## New in 0.10.0

* **Windows 11 no longer slows programs down that have no visible window.** It took the precise clock away from them after about three seconds. By what Microsoft writes that includes a minimised window, though only programs without any were measured. Files then crawled: on a line of 20 Mbit/s they went at about 6, and now at 19. All timing in a call runs on the same clock.
* **Files go through pipes**, up to 2.7 times as fast on fast or long lines: 90 Mbit/s of 100 with a round trip of 50 ms, 60 before. While such a file fills the line, chat takes a little longer, 72 ms where it was 30. Everybody involved and the room need 0.10.0 for that. With older ones files go as before.
* **The engine below** has pipes for any amount of data, and small data that goes at once or not at all, for those who build on it.

These were measured in simulations and on one computer, not between two homes.

It works together with 0.6.0 and newer, and invites stay the same.

If you come from a version before 0.5.0: private rooms need a new invite, and older programs refuse it.

No program can keep the people in a call from recording it.

**Experimental.** Nobody independent has checked the security, so do not use it for anything sensitive. The sound has been measured in simulated rooms and never been listened to, no real router was tried, no two homes were connected, push to talk was never tried beside a real game, no real headset was unplugged in a call, and the window has only been seen on Windows. The programs are not signed, so Windows and macOS warn before the first start. The `.sha256` files let you check a download.
