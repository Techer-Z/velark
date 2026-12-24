# velark-voice

A small voice chat over [`velark-kit`](../velark-kit/README.md), with your microphone and speakers. It shows what an application on the kit looks like, and lets you hear how the protocol does on your network.

It is experimental. It has had no security audit.

## Talk to somebody

The program cancels echo and noise, so speakers should work. **This has only been tried on simulated rooms, never in a real one, and nobody has listened to it.** If the others hear themselves or you sound bad, wear headphones, and try `--raw`.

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
* `--raw` sends the microphone as it is: nothing is cancelled or suppressed, and silence is sent too.
* `serve` runs only the room, for a computer on which nobody talks.
* The key of the room is kept in `velark-voice.key`, so the same line works again tomorrow. Whoever has that file can pose as your room.
* Over the internet, add `--internet` to `host` or `serve`. It asks your router to forward the UDP port, 7000 by default, prints a second line with your public address and removes the forward on `/quit` and Ctrl+C. Without the flag the router is left alone. It fails behind carrier NAT or a router with this off, and says so; see [velark-portmap](../velark-portmap/README.md). It has not been tried on a real router.
* A client that loses the room dials again by itself.

On Linux it needs the ALSA headers to build: `libasound2-dev` on Debian and Ubuntu, `alsa-lib-devel` on Fedora.

## Cleaning the microphone

In this order, on your own computer, before anything is sent:

1. **Echo cancelling.** An adaptive filter learns the way from your speakers to your microphone and subtracts it. It finds the delay of the sound cards by itself (up to 300 ms), covers 200 ms of echo after that, and stretches the sound of the speakers if their clock and the microphone's differ. Two filters run, and only what proves better is used, so that talking at the same time does not ruin it.
2. **Suppression** of what is left of the echo and of steady noise such as fans, by at most 15 dB for noise. Steady sounds count as noise: it also takes away a long held tone, and it is bad for music.
3. **Silence is not sent.** A frame before each word and 300 ms after it go along, so nothing starts or ends cut.

4. **Even volume.** Your speech is brought to about -20 dB of full scale, turned up by at most 24 dB and down by at most 18. It only moves while you talk and nothing can be heard from the speakers, so pauses do not pump. It does not turn noise up above -50 dB, and a limiter keeps peaks from clipping. It takes a second or two of talking to find a new microphone. With speakers it only learns while the others are quiet, and with `--raw` there is none.

It adds 10 ms of delay. Each 20 ms of sound takes about half a millisecond of one processor core, outside of the audio callbacks. A microphone quieter than about -50 dB while you talk is still too quiet: turn it up in your system.

### Measured on made-up rooms

The speech is synthesized, the room is 150 ms of random reflections, the speaker distorts a little, and there is fan noise. A real room is worse in ways this does not show: people move, speakers distort more, and laptops add processing of their own.

| | cleaned | untouched | microphone turned down 20 dB while others talk |
|---|---|---|---|
| Echo of the others, how much quieter | 27 dB | 0 dB | 20 dB |
| Your voice while they talk, quiet echo (signal to error) | 27 dB | 23 dB | 9 dB |
| The same, usual echo | 22 dB | 16 dB | 9 dB |
| The same, loud echo | 18 dB | 10 dB | 9 dB |

So turning the microphone down, the plain way, is not nearly as good: it hides echo less and takes your voice with it whenever the others talk. The echo is under the noise or not sent at all: in the simulations 0 to 3 % of it passed as speech.

* The filter is useful about 1 s after the others start talking, and about 1.3 s after the delay jumps. Until then your microphone is turned down while they talk.
* With clocks 100 parts per million apart it still removes 17 to 23 dB.
* Noise gets 14 dB quieter. Speech in loud noise (8 dB above it) gains 4 dB, in quiet noise about 1 dB.
* No speech was cut in the simulations, quiet speech included, and no silence was sent.

The numbers come from `cargo test --release -p velark-voice report -- --ignored --nocapture`.

Volume: six voices on six microphones from 24 dB too quiet to 10 dB too loud were 34 dB apart before and 1 dB apart after (`volume_report`). The gain then stays within 1.5 dB. Real voices and distances will spread more than that.

## Playing the others

Several loud voices are limited, not clipped. A voice fades in and out, so that nothing clicks. Lost or late frames are filled by repeating the last periods of the voice, fading out over 60 ms, which takes at most 0.2 ms of the audio callback for 8 voices.

How far the filled sound is from the lost one, as spectral distance in dB (less is better), on synthetic speech over 60 voices (`hidden_loss`):

| Frames lost | silence | the last frame, fading | at the pitch of the voice |
|---|---|---|---|
| 2 to 10 % one by one | 6.5 | 4.3 | 3.8 to 3.9 |
| 10 % in runs of 2 or 3 | 10.6 | 6.5 | 5.5 |

With a trembling pitch and breath the gain is smaller: 4.2 against 4.5, and 5.9 against 6.8. By signal to error ratio silence is best, as for any guess that is out of step.

Clocks of two sound cards 100 parts per million apart cost little: in half an hour of talking without a pause, a fast sender has 80 ms left out twice, a slow one runs dry 11 times for under a millisecond in all (`clocks_apart`).

## Who can listen

Traffic is encrypted between each person and the room. Whoever runs the room can hear everything. Anyone with the address and the key may enter, and everybody is told about it.

## How it works

Sound is mono at 24 kHz in frames of 20 ms, packed to 4 bits a sample with IMA ADPCM: about 100 kbit/s for each voice, before headers. A codec like Opus would need a third of that or less, but also a C compiler setup. Every voice is mixed with its gaps filled, see above.

| File | Holds |
|---|---|
| `sound.rs` | Rates, packing and mixing. No device and no network |
| `process.rs` | Puts the cleaning together and holds back silence |
| `level.rs` | Even volume, and the limiter |
| `conceal.rs` | Fills gaps, and fades voices in and out |
| `echo.rs`, `drift.rs` | The echo canceller, and two clocks |
| `suppress.rs` | Noise, left over echo, and whether anyone talks |
| `fft.rs` | The Fourier transform that they share |
| `simulation.rs` | Made-up rooms and voices for the tests |
| `device.rs` | The microphone and the speakers, through [cpal](https://github.com/RustAudio/cpal) |
| `chat.rs` | The room and the client |

The tests send tones through a real room over loopback and check who hears what. No test uses a microphone.
