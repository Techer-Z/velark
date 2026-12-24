Ready-made programs. No Rust needed.

* `velark-voice`: talk to each other. One person runs `velark-voice host <name>` and sends the others the invite that it prints. With `--internet` it asks your router to let friends elsewhere in. If in doubt, wear headphones.
* `velark-room`: chat, positions and reconnecting without sound, to try the framework.

Unpack, open a terminal in the folder and start them from there. The README in the package says more.

## New in 0.2.0

* **Invites.** One word to paste into a chat, in place of an address and a long key. The old way still works.
* **Rooms nearby.** `host <name> --nearby` lets others in your network find the room with `find`. Off by default, because everybody in that network can then enter.
* **Even volume** for loud and quiet microphones, and lost sound is filled at the pitch of the voice.
* A busy server carries more: 256 talking clients on one PC without a lost voice frame, where the version before broke down in two of three runs.
* Opening the port on the router copes with lost answers and odd routers, and leaves nothing open behind.
* Fixed: a microphone that stayed dead after many `/mute`, names that look the same but are not, and "left" for people who only reconnected.

0.1.0 and 0.2.0 can talk to each other.

**Experimental.** Nobody independent has checked the security, so do not use it for anything sensitive. The sound has been measured in simulated rooms and never been listened to, and no real router was tried. The programs are not signed, so Windows and macOS warn before the first start. The `.sha256` files let you check a download.
