# velark-kit

A framework on top of [`velark-native`](../velark-native/README.md) for applications in which several people share something live. A server owns rooms. Clients join them. In a room they send messages, see shared state, call the server and talk. The [design](../../docs/framework.md) describes the whole plan.

It is experimental. It has had no security audit and no test on a real network. The API and the wire format can still change.

## Try it

```sh
cargo run -p velark-kit --example room -- serve                  # prints the server key
cargo run -p velark-kit --example room -- join <addr> <key> ann  # on each other device
cargo run -p velark-kit --example room -- selftest               # all of it on one machine
```

[The example](examples/room.rs) has chat, a position in shared state, a call and voice. The voice is a generated tone. No audio device is used.

## A short example

```rust,no_run
use std::time::Duration;
use velark_kit::{Event, Identity, Limits, Node};

const ECHO: u16 = 1;

# async fn example() -> Result<(), Box<dyn std::error::Error>> {
let identity = Identity::generate()?;
let server_key = identity.public(); // hand this to the clients

// Admit 32 clients whose keys we do not know in advance.
let mut limits = Limits::default();
limits.strangers = 32;
let mut server = Node::listen("127.0.0.1:0".parse()?, identity, [], limits).await?;
let addr = server.local_addr();

tokio::spawn(async move {
    while let Ok(event) = server.next().await {
        // Errors here mean that somebody has left, so they are ignored.
        match event {
            Event::JoinRequest(ask) if ask.ticket() == b"secret" => {
                if let Ok((room, _member)) = ask.accept().await {
                    let _ = room.set(1, b"open").await; // shared state
                }
            }
            Event::JoinRequest(ask) => drop(ask.refuse(1).await),
            Event::Message { room, from, body } => {
                drop(room.send_to_others(from, &body).await);
            }
            Event::Call(call) if call.method() == ECHO => {
                let body = call.body().to_vec();
                drop(call.answer(&body).await);
            }
            _ => {}
        }
    }
});

let mut client = Node::connect(addr, server_key, Identity::generate()?, Limits::default()).await?;
let room = client.join("lobby", b"secret").await?;
room.send(b"hello").await?;
let answer = client.call(ECHO, b"ping", Duration::from_secs(2)).await?;
assert_eq!(answer, b"ping");
loop {
    if let Event::State { key, value, .. } = client.next().await? {
        println!("{key} is now {value:?}");
    }
}
# }
```

For voice, a client calls `room.open_stream(StreamKind::Voice)` and then `push` for every frame. The others get `Event::Stream`.

Every event about a room carries a `Room`, which you can act on at once. `room.members()` says who is in it. `MemberId::get` and `MemberId::from` turn an id into a number and back, to use as a state key or in a message. `join` and `call` return futures that do not borrow the node, so `next` can run beside them.

A `Room` stops working when what it named has ended: on a server the room, on a client the session. It then fails with `Gone`, or `Closed` for streams.

## Promises

These hold while the session lasts.

| What | Promise | Not promised |
| --- | --- | --- |
| Room message | Arrives once and in order per sender, or the session ends | Order between senders |
| State | Every member ends up with the newest value of every key | Seeing every value in between |
| Call | Runs at most once. The caller gets an answer, an error or `Unknown` | A retry |
| Stream frame | Arrives in time or is dropped | Arriving at all |

`Unknown` means that nobody can know whether the call ran. Do not simply call again.

Different kinds of data do not wait for each other. A message can arrive before or after a state change that the server made first.

## Limits

Defaults are in `Limits`. Fixed sizes are not configurable.

| What | Limit |
| --- | --- |
| Sessions | 1024, of which 4 with one key |
| Clients with unknown keys | 0 unless `strangers` says otherwise |
| Room name, join ticket | 64 bytes, 1024 bytes |
| Room message | 64,000 bytes |
| Call body and answer | 60,000 bytes |
| Calls in flight per peer | 64 |
| Rooms per session | 8 |
| Members per room | 256, at most 1024 |
| State per room | 4096 keys, 1 MiB, 1024 bytes per value, sent 20 times a second |
| Open streams per client | 8 |
| Voice frame, video frame | 2027 bytes, 256 KiB less 21 bytes |
| Room messages waiting to be sent to one peer | 1 MiB |

* **`send` returns before delivery.** On a client it waits while a lot is on its way. On a server it never waits, since one slow member would hold up all others: a member that falls 1 MiB behind is disconnected with `Reason::Slow`.
* An application that stops calling `next` does not stall voice or other sessions. A client that keeps sending to it is cut off.
* A peer that disappears without a word is noticed after `Limits::idle_timeout`: 15 seconds by default, held to 1 to 60.

## What it does not do

* **No end-to-end encryption between members.** Traffic is encrypted between each client and the server. The server sees everything, including all voice.
* **No direct connections** between clients. Everything goes through the server.
* No reopening of streams after a lost connection. The client dials and joins its rooms again by itself, but the application has to open its streams anew after `Rejoined`.
* No audio or video capture, codecs or playback. Frames are bytes.
* No browsers.

## For those who build the parts

| File | Holds |
|---|---|
| `part.rs` | The `Part` trait that every part implements, and `Out`, which collects what it wants to send and report |
| `wire.rs` | Channels, message kinds, reading and writing |
| `hub.rs` | Sessions, the hello, and handing messages to the parts. No I/O and no clock |
| `handle.rs` | `Handle`, which runs code in the task of the node, and `Room`, to which every part adds its own methods |
