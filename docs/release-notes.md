Ready-made programs. No Rust needed.

* **`velark-app`: talk to each other in a window.** Unpack, start it, type your name, press Start, and send your friends the invite. They paste it and press Join. On a Mac it is `Velark.app`.
* `velark-voice`: the same in a terminal, also for a room that runs on its own.
* `velark-room`: chat, positions and reconnecting without sound, to try the framework.

If in doubt, wear headphones. The README in the package says more.

## New in 0.6.0

* **Send files**, up to 1 GiB, with the **File** button or by dropping them on the window. They are end-to-end encrypted and only go to who presses **Save**. Voice and chat keep working meanwhile.
* **Plug your headset in or out in a call**, and the sound goes on by itself. Before, it was gone until you joined again.
* **Mute everyone**, with Ctrl+D or Cmd+D, and `/deaf` in the terminal.
* A short, quiet chime when somebody comes, leaves, or writes while you look elsewhere. It can be switched off under **Sound**.
* Fixed: an invite broken over two lines was refused, a link that ends in a bracket led to the wrong place, "AirPods" could pick "AirPods Max", a room could slow the window down with thousands of made-up people, and buttons lay over each other in a small window.

**Everybody needs 0.6.0 to send and get files**, also who opened the room. Talking and writing works with 0.5.0. Invites stay the same.

If you come from a version before 0.5.0: private rooms need a new invite, and older programs refuse it.

No program can keep the people in a call from recording it.

**Experimental.** Nobody independent has checked the security, so do not use it for anything sensitive. The sound has been measured in simulated rooms and never been listened to, no real router was tried, no two homes were connected, push to talk was never tried beside a real game, no real headset was unplugged in a call, and the window has only been seen on Windows. The programs are not signed, so Windows and macOS warn before the first start. The `.sha256` files let you check a download.
