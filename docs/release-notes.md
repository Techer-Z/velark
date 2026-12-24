Ready-made programs. No Rust needed.

* **`velark-app`: talk to each other in a window.** Unpack, start it, type your name, press Start, and send your friends the invite. They paste it and press Join. On a Mac it is `Velark.app`.
* `velark-voice`: the same in a terminal, also for a room that runs on its own.
* `velark-room`: chat, positions and reconnecting without sound, to try the framework.

If in doubt, wear headphones. The README in the package says more.

## New in 0.3.0

* **A window.** Start or join a room, see who is talking, chat, mute with Ctrl+M, choose the microphone and speakers, and set the volume of each person.
* "Join the last room again" brings you back to a friend's room with one press.
* "Friends outside my home can join" asks your router to let them in, and closes the port again when you leave. Not every router allows it.
* A server with 64 talking clients no longer delivers some of the voice late, and one that hangs for a second gets over it in place of falling behind.
* A port is no longer left open when the router's answer to the usual two protocols gets lost.
* The licences of everything built into the programs are in the package, which 0.1.0 and 0.2.0 lacked.

0.2.0 and 0.3.0 can talk to each other.

**Experimental.** Nobody independent has checked the security, so do not use it for anything sensitive. The computer that runs the room can hear everything. The sound has been measured in simulated rooms and never been listened to, no real router was tried, and the window has only been seen on Windows. The programs are not signed, so Windows and macOS warn before the first start. The `.sha256` files let you check a download.
