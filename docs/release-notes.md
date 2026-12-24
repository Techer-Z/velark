Ready-made programs. No Rust needed.

* **`velark-app`: talk to each other in a window.** Unpack, start it, type your name, press Start, and send your friends the invite. They paste it and press Join. On a Mac it is `Velark.app`.
* `velark-voice`: the same in a terminal, also for a room that runs on its own.
* `velark-room`: chat, positions and reconnecting without sound, to try the framework.

If in doubt, wear headphones. The README in the package says more.

## New in 0.4.0

* **Friends elsewhere can join even if your router refuses to let them in.** Their window shows a short code, they send it to you, you paste it under "Let a friend in". A few company and mobile networks still make it impossible, and the window says so. For this, both programs ask public servers of Google, Cloudflare and Nextcloud for your address.
* **Test your microphone** before you enter a room: see how loud you are, or hear yourself the way your friends would.
* **Push to talk.** On Windows it also works while a game is in front. On macOS and Linux only while the Velark window is.
* Links in the chat open in your browser, a message that nobody got comes back to be sent again, and the title of the window counts what you missed.

0.2.0 and later can talk to each other, except that the new way in needs 0.4.0 on both sides.

**Experimental.** Nobody independent has checked the security, so do not use it for anything sensitive. The computer that runs the room can hear everything. The sound has been measured in simulated rooms and never been listened to, no real router was tried, no two homes were connected, push to talk was never tried beside a real game, and the window has only been seen on Windows. The programs are not signed, so Windows and macOS warn before the first start. The `.sha256` files let you check a download.
