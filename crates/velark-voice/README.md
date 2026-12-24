# velark-voice

A small voice chat over [`velark-kit`](../velark-kit/README.md), with your microphone and speakers. It shows what an application on the kit looks like, and lets you hear how the protocol does on your network.

It is experimental. It has had no security audit.

## Talk to somebody

Wear headphones. There is no echo cancelling, so with speakers the others hear themselves.

Everybody installs it once, from a copy of this repository:

```sh
cargo install --locked --path crates/velark-voice
```

One person starts the room and talks in it:

```sh
velark-voice host ann
```

It prints the line that the others in the same network have to type, with an address and a key. The first time, your firewall may ask whether to let the program accept connections.

A line you type is chat. `/mute` turns your microphone off and on, `/who` lists who is there and `/quit` leaves.

* `devices` lists microphones and speakers. Without a choice it takes the usual ones of your computer. `--mic headset` or `--speakers "line out"` choose by a part of the name.
* `serve` runs only the room, for a computer on which nobody talks.
* The key of the room is kept in `velark-voice.key`, so the same line works again tomorrow. Whoever has that file can pose as your room.
* Over the internet, add `--internet` to `host` or `serve`. It asks your router to forward the UDP port, 7000 by default, prints a second line with your public address and removes the forward on `/quit` and Ctrl+C. Without the flag the router is left alone. It fails behind carrier NAT or a router with this off, and says so; see [velark-portmap](../velark-portmap/README.md). It has not been tried on a real router.
* A client that loses the room dials again by itself.

On Linux it needs the ALSA headers to build: `libasound2-dev` on Debian and Ubuntu, `alsa-lib-devel` on Fedora.

## Who can listen

Traffic is encrypted between each person and the room. Whoever runs the room can hear everything. Anyone with the address and the key may enter, and everybody is told about it.

## How it works

Sound is mono at 24 kHz in frames of 20 ms, packed to 4 bits a sample with IMA ADPCM: about 100 kbit/s for each voice, before headers. A codec like Opus would need a third of that or less, but also a C compiler setup. Frames lost on the way are bridged with a fading copy of the last one.

| File | Holds |
|---|---|
| `sound.rs` | Rates, packing and mixing. No device and no network |
| `device.rs` | The microphone and the speakers, through [cpal](https://github.com/RustAudio/cpal) |
| `chat.rs` | The room and the client |

The tests send tones through a real room over loopback and check who hears what. No test uses a microphone.
