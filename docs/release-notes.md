Ready-made programs. No Rust needed.

* **`velark-app`: talk to each other in a window.** Unpack, start it, type your name, press Start, and send your friends the invite. They paste it and press Join. On a Mac it is `Velark.app`.
* `velark-voice`: the same in a terminal, also for a room that runs on its own.
* `velark-room`: chat, positions and reconnecting without sound, to try the framework.

If in doubt, wear headphones. The README in the package says more.

## New in 0.8.0

* **Voices take a third less data, and up to 60 % less in a big room**, packed with Opus. That helps most whoever opens the room. It is used in private rooms where everybody has 0.8.0.
* **The window says when the connection is weak or bad.** Rest the mouse on it for the numbers.
* **It tells you when your microphone gives only silence**, for example because it is muted or your system keeps programs from using it.
* **Copy report**, on the start screen after a call: if something went wrong, paste it into a bug report. It holds no names, messages, invites or addresses, and goes nowhere by itself.

It works together with 0.6.0 and 0.7.0, and invites stay the same.

If you come from a version before 0.5.0: private rooms need a new invite, and older programs refuse it.

No program can keep the people in a call from recording it.

**Experimental.** Nobody independent has checked the security, so do not use it for anything sensitive. The sound has been measured in simulated rooms and never been listened to, no real router was tried, no two homes were connected, push to talk was never tried beside a real game, no real headset was unplugged in a call, and the window has only been seen on Windows. The programs are not signed, so Windows and macOS warn before the first start. The `.sha256` files let you check a download.
