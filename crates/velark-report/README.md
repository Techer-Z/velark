# velark-report

Private network diagnostics. When a call or a shared screen stutters, the user saves a short
text, reads it, and sends it. It holds numbers only. Whoever gets it reads what was wrong in
plain words and can run made-up traffic over a network that behaves alike.

```sh
velark-report explain report.txt
velark-report replay report.txt        # the worst 30 s of it, on 127.0.0.1 only
velark-report replay report.txt 120
```

## What an app has to do

One `Recorder` for each connection. About four times a second, while it is up:

```rust,ignore
let mut recorder = velark_report::Recorder::new();
// `stats` is a velark_native::Stats, `started` an Instant from when the call began.
recorder.sample(started.elapsed(), &stats, Route::Lan);
// When this computer changes its network or dials again. The engine does not count that.
recorder.path_changed();

let report = recorder.report();
let text = report.to_text();              // show it, then copy or save it
for f in velark_report::explain(&report) {
    println!("{}\n{}", f.headline, f.evidence);
}
```

`velark-kit` does not hand out `Stats` yet. It has them in `Hub::measure`, where the
`Quality` meters are fed, so it needs one method like `Node::quality` that returns them.
`velark-voice` then feeds the recorder and passes the text on to the app.

The route is the app's to say: `SameComputer`, `Lan` for a private or link-local address,
`Direct` across the internet, `Relayed`. The report never sees the address.

## What is in a report

One line for each second of the last three minutes, and before that up to 180 longer lines
that double in length as the call goes on. Times count from when recording began. The type
behind a line, `Window`, holds integers and the route only, so there is no place for a name,
address, key, file or time of day. The parser takes at most 128 KiB and 360 lines.

## What it cannot tell

* Loss and the queue are those of the side that records, on the way out. Loss towards it
  shows only as packets rebuilt, a lower bound. Ask both sides for a report.
* Bytes sent again are not counted by the engine. `repair_kb` is parity and sums only.
* A stop is seen to the nearest sample, 250 ms either way, and only while something is sent.
* How an engine reacts to loss or a full line differs from run to run, and a busy computer
  adds delay of its own. Compare a replay with the report as a sketch, not to the digit.
* Which of upload or download fills a line is a guess from where data waits.
* A replay gives both directions the loss of the way out, does not reorder packets, knows
  nothing of the app's real traffic, and limits the rate only where the upload was full.
  Jitter is taken from the largest variation the engine saw, and comes back smaller or
  larger than it was.
* A replay's voice and events are judged one way, on this computer's clock.
