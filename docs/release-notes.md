Ready-made programs. No Rust needed.

* **`velark-app`: talk to each other in a window.** Unpack, start it, type your name, press Start, and send your friends the invite. They paste it and press Join. On a Mac it is `Velark.app`.
* `velark-voice`: the same in a terminal, also for a room that runs on its own.
* `velark-room`: chat, positions and reconnecting without sound, to try the framework.

If in doubt, wear headphones. The README in the package says more.

## New in 0.7.0

Nothing new to click this time. The engine below got sturdier:

* **A lost sound packet can no longer use up memory for good.** On a bad line that could end the connection.
* **Files keep their speed when a VPN starts or the network changes.** Between computers near each other they could drop to a twentieth of it, and stay there.
* **The engine no longer takes a fast line for a slow one** when a program sends now and then. It waited longer than needed before it sent lost packets again.
* **Late sound is skipped sooner on a line that is too slow**, and equally important kinds of data take turns instead of waiting for each other.

It works together with 0.6.0, and invites stay the same. To send and get files, everybody needs 0.6.0 or newer.

If you come from a version before 0.5.0: private rooms need a new invite, and older programs refuse it.

No program can keep the people in a call from recording it.

**Experimental.** Nobody independent has checked the security, so do not use it for anything sensitive. The sound has been measured in simulated rooms and never been listened to, no real router was tried, no two homes were connected, push to talk was never tried beside a real game, no real headset was unplugged in a call, and the window has only been seen on Windows. The programs are not signed, so Windows and macOS warn before the first start. The `.sha256` files let you check a download.
