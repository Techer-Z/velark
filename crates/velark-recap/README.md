# velark-recap

Turns the voices of a call into a transcript and a short recap, on your own computer. It is what
"Be right back" uses: while you are away the others are written down, and on your return you see
what was decided, what is to be done, what was asked, and where your name came up.

It knows nothing of networks or microphones. It takes each speaker's voice by itself:

```rust
let model = Model::open(folder)?; // checks the files, fetches nothing
let mut recorder = Recorder::new(Limits::default(), model);
recorder.push(speaker_id, name, at, &frame); // 20 ms at 24 kHz; never waits for the model
recorder.forget(speaker_id); // opted out: audio and lines are gone
let transcript = recorder.finish(); // blocks: call it where waiting is fine
let recap = recap(&transcript, my_name); // every entry names its lines
```

Audio is kept in memory till it is written down, never on disk. Nothing uses the network, and
what was said is left out of `Debug` output and errors.

## Models

The files are not in this repository. `Model::open` takes only files whose SHA-256 is the one
in `src/models.rs`, so one folder for one model:

| name      | download | what for                          |
| --------- | -------- | --------------------------------- |
| `tiny.en` | 154 MB   | English; the one to take          |
| `base.en` | 293 MB   | English, twice the work and memory |
| `tiny`    | 154 MB   | many languages                    |

All are OpenAI's Whisper as published at huggingface.co/openai (code and weights MIT, the model
cards say Apache-2.0). `fetch` downloads one with `curl` and only when called; ask the user first.

```sh
cargo run --release -p velark-recap --example recap -- models
cargo run --release -p velark-recap --example recap -- fetch tiny.en FOLDER
cargo run --release -p velark-recap --example recap -- wav FOLDER MyName 00-Alex.wav ...
```

## What it takes

Measured on an i7-11700K with one thread, on 38 s of a scripted meeting read by two voices of
Windows' synthesiser. **No real voice, microphone or call has been tried.** Clean made speech
is far easier than real speech, so expect many more mistakes than these.

| model     | words wrong (clean / noise 10 dB) | processor seconds a second of speech | peak memory |
| --------- | --------------------------------- | ------------------------------------ | ----------- |
| `tiny.en` | 0% / 2%                           | 0.11 to 0.2                          | 300 MB      |
| `base.en` | 1% / 3%                           | 0.23 to 0.3                          | 565 MB      |
| `tiny`    | 2% / 5%                           | 0.18 to 0.3                          | 300 MB      |

Whisper is made to hear 30 s at once. Here it hears only as much as an utterance is long, plus
some silence, which made the whole 2 to 4 times as fast with the same words.

## Measured and not

Measured: the figures above, on recordings made for this by `System.Speech` of Windows (voices
David and Zira) from nine sentences of our own, 38 s, not in the repository. The noise is white
noise added by a script. Six bursts of noise and hum alone gave no lines. A made 2 hours of
speech in a 3 hour call ran through the recorder with a model that only counts.

Not measured: real voices, accents, several people at once, other languages, long calls with
a real model, Linux, macOS, ARM, machines without AVX2.

## What does not work, or not well

- **The recap is not a summary.** It picks sentences by their words ("we decided", "I'll",
  "can you", a name). What is decided in other words is missed, what is only said in jest is
  taken, and main points are just sentences with frequent words.
- A task is given to a name only if a speaker or you are called exactly as in the call. A name
  that the model spells differently is not found.
- English. With the `.en` models other speech comes out as nonsense. With `tiny` it gets main
  points only; this was tested with made text, **not with any foreign speech**.
- On noise a model makes up words. Those it is very unsure of are dropped, so quiet or unclear
  real speech can go missing too, with no gap noted.
- Utterances are cut by loudness. Loud steady noise counts as speech; whispering may not.
- What the model has in hand when somebody is forgotten stays in memory till it is done, and is
  then thrown away. Memory is freed, not overwritten.
- If the computer cannot keep up, the oldest waiting speech is left out, and listed in
  `Transcript::gaps`, as is what `finish` had no time for.
- The priority of the threads is lowered where the system lets us. Built and tried on Windows
  only.
- candle is held at 0.9: 0.10 brings C and C++ code along, and 0.11 has threads of its own
  that spin while they wait and takes their number only from the environment.
