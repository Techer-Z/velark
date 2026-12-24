# velark-app

![The start screen: your name, start a room, or join with an invite](https://raw.githubusercontent.com/Techer-Z/velark/main/docs/app-start.png)

[`velark-voice`](../velark-voice/README.md) with a window: talk and write with friends, without an account and without a company in between. One of you opens the room, on their own computer.

It is experimental. It has had no security audit, and nobody has used it with a real microphone yet.

## Talk to somebody

1. Start `velark-app` and type a name.
2. One of you presses **Start**, then **Copy invite**, and sends the invite to the others in any chat.
3. The others paste it (the whole message is fine) and press **Join**.

If your friends are not in your home, tick **Friends outside my home can join** before you start. That asks your router to let them in, and closes the way again when you leave. If your router refuses, there is another way: your friends join with the invite, their window shows a short code, they send it to you, and you paste it under **Let a friend in**. For that, both programs ask public servers of Google, Cloudflare and Nextcloud for your address. Only some company and mobile networks allow neither; the window then says so. Whoever has the invite can enter, so send it only to whom you want there.

* **Mute** is also Ctrl+M (Cmd+M on a Mac). A green ring shows who is talking.
* The slider under a name sets how loud *you* hear that person, from silent to twice as loud. It is remembered until you close the program.
* **Join the last room again** brings you back to the last friend's room that let you in, as long as its host opens it again on the same computer and its address has not changed. **Forget it** deletes the invite from your computer.
* **Show it to everybody in this network** lets others at home press **Search** and enter without an invite. The first time, they are asked to compare a code with yours, since anybody in a network can give a room your name.
* **Sound** chooses the microphone and the speakers, before you enter a room.
* Whoever opened the room ends it for everybody by leaving.
* If the connection breaks, it dials again by itself.
* The window cuts a chat message at 2000 characters and keeps about the last 100 kB of chat.

## First start

The programs are not signed, so your system warns about them.

* **Windows**: "More info", then "Run anyway". The firewall may ask too: whoever opens a room has to allow it.
* **macOS**: allow it in System Settings, under Privacy & Security. It then asks for the microphone.
* **Linux**: it needs Vulkan or OpenGL, and X11 or Wayland.

It keeps the name, the choice of devices, the invite of the last room you joined, the key of your room and the keys of rooms found nearby in `%APPDATA%\velark` on Windows, `~/Library/Application Support/velark` on macOS and `~/.config/velark` on Linux.

## Build it

```sh
cargo run --release -p velark-app
```

On Linux that needs `libasound2-dev`. The window is made with [egui](https://github.com/emilk/egui).

The tests open windows without a screen, on loopback and without sound: two of them meet in a real room, write to each other and leave.
