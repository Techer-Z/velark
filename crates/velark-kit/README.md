# velark-kit

A framework on top of [`velark-native`](../velark-native/README.md) for applications in which several people share something live. The [design](../../docs/framework.md) describes the whole plan.

**Rooms, calls, shared state and streams are built. Dialing again after a lost session is not.** Nodes connect, agree on a version and notice when the other side leaves. Clients join rooms and talk in them, and both sides can ask each other for something and get an answer. The server gives a room values, and every member ends up with them. Members open voice and video streams, which the server passes on to the others.

```rust,no_run
use velark_kit::{Event, Identity, Limits, Node};

# async fn example() -> Result<(), Box<dyn std::error::Error>> {
let (server, client) = (Identity::generate()?, Identity::generate()?);
let server_key = server.public();

// The engine only accepts keys that it knows in advance.
let allowed = vec![client.public()];
let mut host = Node::listen("127.0.0.1:0".parse()?, server, allowed, Limits::default()).await?;

let guest = Node::connect(host.local_addr(), server_key, client, Limits::default()).await?;
if let Event::Connected { peer, key } = host.next().await? {
    println!("{peer:?} is here with key {key:02x?}");
}

// The application of the server decides who may enter.
let (lobby, served) = tokio::join!(guest.join("lobby", b"a ticket"), async {
    loop {
        if let Event::JoinRequest(ask) = host.next().await? {
            break Ok::<_, Box<dyn std::error::Error>>(ask.accept().await?);
        }
    }
});
lobby?.send(b"hello").await?;
if let Event::Message { room, from, body } = host.next().await? {
    room.send_to_others(from, &body).await?;
}
guest.close().await;
# Ok(())
# }
```

It has the limits of the engine: experimental, unaudited, and never tested on a real network.

## For those who build the parts

| File | Holds |
|---|---|
| `part.rs` | The `Part` trait that every part implements, and `Out`, which collects what it wants to send and report |
| `wire.rs` | Channels, message kinds, reading and writing |
| `hub.rs` | Sessions, the hello, and handing messages to the parts. No I/O and no clock |
| `handle.rs` | `Handle`, which runs code in the task of the node, and `Room`, to which every part adds its own methods |
| `node.rs` | Runs the hub over a socket in one Tokio task |
| `sim.rs` | Runs several hubs over a simulated network that loses and reorders. For tests |
| `rooms.rs` | Joining, leaving, and messages to everyone in a room |
| `calls.rs` | Requests with an answer, which run at most once |
| `state.rs` | Values that every member of a room ends up with |
| `streams.rs` | Voice and video frames that arrive in time or not at all |
| `jitter.rs` | Plays voice evenly although it arrives unevenly |

A part sees a peer from `came` to `gone`, and only in between. Returning `Violation` disconnects the peer that sent the message.
