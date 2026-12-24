Ready-made programs. No Rust needed.

* **`velark-app`: talk to each other in a window.** Unpack, start it, type your name, press Start, and send your friends the invite. They paste it and press Join. On a Mac it is `Velark.app`.
* `velark-voice`: the same in a terminal, also for a room that runs on its own.
* `velark-room`: chat, positions and reconnecting without sound, to try the framework.

If in doubt, wear headphones. The README in the package says more.

## New in 0.5.0

* **End-to-end encryption.** Chat and voice can only be read and heard by who has the invite, not by the computer that passes them on. The window says so at the top. It uses the Noise protocol, with fresh keys for every visit, and new ones whenever somebody leaves.
* You are warned if somebody can hear you who is not on the list.
* A room shown to everybody in your network, and one of `velark-voice serve`, are encrypted up to the computer with the room, as before. `velark-voice private <invite>` makes the latter private.

**Everybody needs 0.5.0 for a private room, and a new invite.** Older programs refuse the new invites. With an old invite they get in, but hear nobody who has the new one.

No program can keep the people in a call from recording it.

**Experimental.** Nobody independent has checked the security, so do not use it for anything sensitive. The sound has been measured in simulated rooms and never been listened to, no real router was tried, no two homes were connected, push to talk was never tried beside a real game, and the window has only been seen on Windows. The programs are not signed, so Windows and macOS warn before the first start. The `.sha256` files let you check a download.
