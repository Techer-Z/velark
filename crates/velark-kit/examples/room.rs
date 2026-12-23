//! Chat, move and talk in one room, from two devices.
//!
//! `room serve [addr]`                      on one device, by default 0.0.0.0:7000
//! `room join <addr> <server-key> <name>`   on each other device
//! `room selftest`                          all of it in one process, over loopback
//!
//! The server prints its key when it starts. It is new with every start.
//!
//! In the room, a line is chat. `/move x y` (0 to 100) asks the server to move you,
//! `/who` lists who is there, `/talk` sends 3 s of a generated tone and `/quit` leaves.
//! No audio device is used: nothing is recorded or played. Listeners only print how many
//! frames came in time and how much their delay varied.
//!
//! Anyone who can reach the server and has its key may enter, and the server sees all
//! that is said. There is no end-to-end encryption between members.
use std::{
    collections::{BTreeMap, HashMap},
    error::Error,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{sync::mpsc, task::JoinHandle, time::timeout};
use velark_kit::{
    CallError, Event, Identity, JoinError, Limits, MemberId, Node, PeerId, PublicKey, Room,
    StreamId, StreamKind,
};

type Failure = Box<dyn Error + Send + Sync>;
/// Where lines for the user go.
type Say = Arc<dyn Fn(String) + Send + Sync>;

const ROOM: &str = "demo";
const MOVE: u16 = 1;
/// Refusal codes, of joins and of calls.
const BAD_NAME: u8 = 1;
const NAME_TAKEN: u8 = 2;
const OUTSIDE: u16 = 3;
/// First byte of what the server sends to members.
const CHAT: u8 = b'C';
const VOICE_OF: u8 = b'V';

/// 20 ms of 16-bit mono at 8 kHz.
const SAMPLES: usize = 160;
const FRAME: Duration = Duration::from_millis(20);
const FRAMES: u32 = 150;

fn hex(key: &PublicKey) -> String {
    key.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<PublicKey> {
    if text.len() != 64 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut key = [0; 32];
    for (i, byte) in key.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(key)
}

fn good_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 32 && !name.chars().any(|c| c.is_control() || c == ' ')
}

/// A position and a name, as the server keeps them in the state of the room.
fn place(x: i32, y: i32, name: &str) -> Vec<u8> {
    [&x.to_be_bytes()[..], &y.to_be_bytes(), name.as_bytes()].concat()
}

fn read_place(value: &[u8]) -> Option<(i32, i32, String)> {
    let (x, rest) = value.split_first_chunk()?;
    let (y, name) = rest.split_first_chunk()?;
    let name = String::from_utf8_lossy(name).into_owned();
    Some((i32::from_be_bytes(*x), i32::from_be_bytes(*y), name))
}

// ---- server ----

struct Guest {
    name: String,
    room: Room,
    /// Known once `MemberJoined` has said it.
    member: Option<MemberId>,
    /// Our key for this guest in the state of the room.
    seat: u32,
}

/// A server that anyone may enter.
async fn listen(addr: SocketAddr) -> Result<(Node, PublicKey), Failure> {
    let identity = Identity::generate()?;
    let key = identity.public();
    let mut limits = Limits::default();
    limits.strangers = 32;
    let node = Node::listen(addr, identity, [], limits).await?;
    Ok((node, key))
}

async fn serve(mut node: Node, say: Say) -> Result<(), Failure> {
    let mut guests: HashMap<PeerId, Guest> = HashMap::new();
    let mut seats = 0;
    loop {
        match node.next().await? {
            Event::JoinRequest(ask) => {
                let name = String::from_utf8_lossy(ask.ticket()).into_owned();
                let taken = guests.values().any(|g| g.name == name);
                if ask.room() != ROOM || !good_name(&name) || taken {
                    let code = if taken { NAME_TAKEN } else { BAD_NAME };
                    // It may have left already.
                    let _ = ask.refuse(code).await;
                    continue;
                }
                let Ok(room) = ask.accept().await else {
                    continue;
                };
                seats += 1;
                // The client may be gone again. Then `MemberLeft` follows and tidies up.
                let _ = room.set(seats, &place(0, 0, &name)).await;
                say(format!("{name} joined"));
                let guest = Guest {
                    name,
                    room,
                    member: None,
                    seat: seats,
                };
                guests.insert(ask.peer(), guest);
            }
            Event::MemberJoined { member, peer, .. } => {
                if let Some(guest) = peer.and_then(|p| guests.get_mut(&p)) {
                    guest.member = Some(member);
                }
            }
            Event::MemberLeft { peer, .. } => {
                if let Some(guest) = peer.and_then(|p| guests.remove(&p)) {
                    // The state goes with the last member.
                    let _ = guest.room.remove(guest.seat).await;
                    say(format!("{} left", guest.name));
                }
            }
            Event::Message { room, from, body } => {
                let Some(guest) = guests.values().find(|g| g.member == Some(from)) else {
                    continue;
                };
                let text = String::from_utf8_lossy(&body);
                say(format!("{}: {text}", guest.name));
                let mut message = vec![CHAT];
                message.extend(format!("{}: {text}", guest.name).bytes());
                if let Err(e) = room.send_to_others(from, &message).await {
                    say(format!("could not pass that on: {e}"));
                }
            }
            Event::Call(call) => {
                let guest = guests.get(&call.peer());
                let wanted = <[u8; 8]>::try_from(call.body()).ok().map(|b| {
                    let [a, b, c, d, e, f, g, h] = b;
                    (
                        i32::from_be_bytes([a, b, c, d]),
                        i32::from_be_bytes([e, f, g, h]),
                    )
                });
                let inside = |v| (0..=100).contains(&v);
                let done = match (guest, wanted) {
                    (Some(g), Some((x, y))) if call.method() == MOVE && inside(x) && inside(y) => {
                        match g.room.set(g.seat, &place(x, y, &g.name)).await {
                            Ok(()) => call.answer(b"").await,
                            Err(_) => call.refuse(OUTSIDE).await,
                        }
                    }
                    _ => call.refuse(OUTSIDE).await,
                };
                // The caller may have given up or left.
                let _ = done;
            }
            Event::StreamOpened { from, .. } => {
                // Listeners only get a member id with the frames. Tell them the name.
                let guest = guests.values().find(|g| g.member == Some(from));
                if let Some(guest) = guest {
                    let mut message = vec![VOICE_OF];
                    message.extend(guest.name.bytes());
                    let _ = guest.room.send_to_others(from, &message).await;
                }
            }
            _ => {}
        }
    }
}

// ---- client ----

/// What one stream of somebody else has sent so far.
#[derive(Default)]
struct Heard {
    frames: u32,
    /// Arrival minus capture time, least and most, in seconds from an unknown zero.
    delay: Option<(f64, f64)>,
}

struct Client {
    room: Room,
    say: Say,
    started: Instant,
    /// Position and name of everyone, by seat.
    places: BTreeMap<u32, (i32, i32, String)>,
    voices: HashMap<MemberId, String>,
    heard: HashMap<(MemberId, StreamId), Heard>,
    talking: Option<JoinHandle<()>>,
}

impl Client {
    fn event(&mut self, event: Event) {
        match event {
            Event::Message { from, body, .. } => match body.split_first() {
                Some((&CHAT, text)) => (self.say)(String::from_utf8_lossy(text).into_owned()),
                Some((&VOICE_OF, name)) => {
                    let name = String::from_utf8_lossy(name).into_owned();
                    self.voices.insert(from, name);
                }
                _ => {}
            },
            Event::State { key, value, .. } => match value.as_deref().and_then(read_place) {
                Some((x, y, name)) => {
                    (self.say)(format!("* {name} is at {x} {y}"));
                    self.places.insert(key, (x, y, name));
                }
                None => {
                    if let Some((_, _, name)) = self.places.remove(&key) {
                        (self.say)(format!("* {name} is gone"));
                    }
                }
            },
            Event::Stream {
                from,
                stream,
                frame,
                ..
            } => {
                let delay = self.started.elapsed().as_secs_f64() - frame.captured_at.as_secs_f64();
                let heard = self.heard.entry((from, stream)).or_default();
                heard.frames += 1;
                let (least, most) = heard.delay.unwrap_or((delay, delay));
                heard.delay = Some((least.min(delay), most.max(delay)));
            }
            Event::StreamClosed { from, stream, .. } => {
                let heard = self.heard.remove(&(from, stream)).unwrap_or_default();
                let name = self.voices.get(&from).map_or("someone", String::as_str);
                let spread = heard.delay.map_or(0.0, |(least, most)| most - least);
                (self.say)(format!(
                    "* voice of {name}: {} of {FRAMES} frames came in time, delay spread {:.0} ms",
                    heard.frames,
                    spread * 1000.0
                ));
            }
            Event::Removed { code, .. } => (self.say)(format!("* put out, code {code}")),
            _ => {}
        }
    }

    /// Returns false to leave.
    async fn line(&mut self, node: &Node, line: &str) -> bool {
        let mut words = line.split_whitespace();
        match words.next() {
            None => {}
            Some("/quit") => return false,
            Some("/who") => {
                let all: Vec<_> = (self.places.values())
                    .map(|(x, y, name)| format!("{name} at {x} {y}"))
                    .collect();
                (self.say)(format!("* here: {}", all.join(", ")));
            }
            Some("/move") => {
                let mut number = || words.next().and_then(|w| w.parse::<i32>().ok());
                let (Some(x), Some(y)) = (number(), number()) else {
                    (self.say)("* use /move x y".into());
                    return true;
                };
                let body = [x.to_be_bytes(), y.to_be_bytes()].concat();
                match node.call(MOVE, &body, Duration::from_secs(2)).await {
                    Ok(_) => (self.say)("* moved".into()),
                    Err(CallError::Refused(_)) => {
                        (self.say)("* the server refused that move".into());
                    }
                    Err(e) => (self.say)(format!("* move: {e}")),
                }
            }
            Some("/talk") => self.talk().await,
            Some(word) if word.starts_with('/') => {
                (self.say)("* commands: /move x y, /who, /talk, /quit".into());
            }
            Some(_) => {
                if let Err(e) = self.room.send(line.as_bytes()).await {
                    (self.say)(format!("* not sent: {e}"));
                }
            }
        }
        true
    }

    /// Send the tone from a task of its own, so that we still hear the others.
    async fn talk(&mut self) {
        if self.talking.as_ref().is_some_and(|t| !t.is_finished()) {
            (self.say)("* you are talking already".into());
            return;
        }
        let stream = match self.room.open_stream(StreamKind::Voice).await {
            Ok(stream) => stream,
            Err(e) => return (self.say)(format!("* cannot talk: {e}")),
        };
        (self.say)("* talking for 3 s".into());
        let say = self.say.clone();
        self.talking = Some(tokio::spawn(async move {
            let mut beat = tokio::time::interval(FRAME);
            let start = Instant::now();
            let mut dropped = 0;
            for n in 0..FRAMES {
                beat.tick().await;
                let tone: Vec<u8> = (0..SAMPLES)
                    .flat_map(|i| {
                        let t = (n as usize * SAMPLES + i) as f32 / 8000.0;
                        let sample = (t * 440.0 * std::f32::consts::TAU).sin() * 8000.0;
                        (sample as i16).to_le_bytes()
                    })
                    .collect();
                if stream.push(start.elapsed(), &tone).is_err() {
                    dropped += 1;
                }
            }
            say(format!("* done talking, {dropped} frames not sent"));
        }));
    }
}

async fn join(
    addr: SocketAddr,
    key: PublicKey,
    name: &str,
    mut lines: mpsc::Receiver<String>,
    say: Say,
) -> Result<(), Failure> {
    let mut node = Node::connect(addr, key, Identity::generate()?, Limits::default()).await?;
    let room = match node.join(ROOM, name.as_bytes()).await {
        Ok(room) => room,
        Err(JoinError::Refused(NAME_TAKEN)) => return Err("that name is taken".into()),
        Err(JoinError::Refused(BAD_NAME)) => return Err("the server refused that name".into()),
        Err(e) => return Err(e.into()),
    };
    say(format!("* you are in the room as {name}"));
    let mut client = Client {
        room,
        say,
        started: Instant::now(),
        places: BTreeMap::new(),
        voices: HashMap::new(),
        heard: HashMap::new(),
        talking: None,
    };
    loop {
        tokio::select! {
            line = lines.recv() => match line {
                Some(line) if client.line(&node, &line).await => {}
                // `/quit` or the end of the input.
                _ => break,
            },
            event = node.next() => match event? {
                Event::Disconnected { reason, .. } => {
                    return Err(format!("lost the server: {reason:?}").into());
                }
                event => client.event(event),
            },
        }
    }
    // Finish the sentence before leaving.
    if let Some(talking) = client.talking.take() {
        talking.await?;
    }
    node.close().await;
    Ok(())
}

// ---- self test ----

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<String>>>);
impl Log {
    fn say(&self) -> Say {
        let log = self.0.clone();
        Arc::new(move |line| log.lock().unwrap_or_else(|e| e.into_inner()).push(line))
    }
    fn find(&self, what: &str) -> Option<String> {
        let log = self.0.lock().unwrap_or_else(|e| e.into_inner());
        log.iter().find(|line| line.contains(what)).cloned()
    }
    async fn wait(&self, what: &str) -> Result<String, Failure> {
        let found = async {
            loop {
                if let Some(line) = self.find(what) {
                    return line;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        let found = timeout(Duration::from_secs(5), found).await;
        found.map_err(|_| format!("never saw {what:?}").into())
    }
}

struct User {
    log: Log,
    lines: mpsc::Sender<String>,
    task: JoinHandle<Result<(), Failure>>,
}
impl User {
    async fn enter(addr: SocketAddr, key: PublicKey, name: &'static str) -> Result<Self, Failure> {
        let log = Log::default();
        let (lines, typed) = mpsc::channel(8);
        let say = log.say();
        let task = tokio::spawn(async move { join(addr, key, name, typed, say).await });
        log.wait("you are in the room").await?;
        Ok(Self { log, lines, task })
    }
    async fn types(&self, line: &str) -> Result<(), Failure> {
        Ok(self.lines.send(line.into()).await?)
    }
}

async fn selftest() -> Result<(), Failure> {
    let (node, key) = listen("127.0.0.1:0".parse()?).await?;
    let addr = node.local_addr();
    let server = tokio::spawn(serve(node, Log::default().say()));

    let ann = User::enter(addr, key, "ann").await?;
    let bob = User::enter(addr, key, "bob").await?;
    let cyd = User::enter(addr, key, "cyd").await?;
    let (_nobody, typed) = mpsc::channel(1);
    let twin = join(addr, key, "ann", typed, Log::default().say()).await;
    if twin.is_ok() {
        return Err("two got the same name".into());
    }
    println!("joined: three, and a second ann was refused");

    ann.types("hello").await?;
    ann.types("again").await?;
    for user in [&bob, &cyd] {
        user.log.wait("ann: hello").await?;
        user.log.wait("ann: again").await?;
    }
    println!("chat: reached both others");

    bob.types("/move 3 4").await?;
    bob.types("/move 500 0").await?;
    bob.log.wait("refused that move").await?;
    for user in [&ann, &bob, &cyd] {
        user.log.wait("bob is at 3 4").await?;
    }
    cyd.types("/who").await?;
    let who = cyd.log.wait("* here:").await?;
    if !who.contains("ann at 0 0") || !who.contains("bob at 3 4") || !who.contains("cyd at 0 0") {
        return Err(format!("wrong: {who}").into());
    }
    println!("move: {who}");

    ann.types("/talk").await?;
    for user in [&bob, &cyd] {
        let line = user.log.wait("voice of ann").await?;
        let frames: Option<u32> = (line.split(": ").nth(1))
            .and_then(|rest| rest.split(' ').next())
            .and_then(|n| n.parse().ok());
        // A busy machine may make a few late.
        if frames.is_none_or(|n| n < FRAMES * 4 / 5) {
            return Err(format!("too little voice: {line}").into());
        }
        println!("{line}");
    }

    cyd.types("/quit").await?;
    cyd.task.await??;
    ann.log.wait("cyd is gone").await?;
    bob.log.wait("cyd is gone").await?;
    println!("leave: the others saw it");

    for user in [ann, bob] {
        user.types("/quit").await?;
        user.task.await??;
    }
    server.abort();
    Ok(())
}

const HELP: &str = "\
room serve [addr]                      (default 0.0.0.0:7000)
room join <addr> <server-key> <name>
room selftest
In the room a line is chat. /move x y (0 to 100), /who, /talk, /quit.
/talk sends 3 s of a generated tone. No audio device is used: listeners only print how
many frames came in time and how much their delay varied.";

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Failure> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let print: Say = Arc::new(|line| println!("{line}"));
    match args[..] {
        ["serve"] | ["serve", _] => {
            let addr = args.get(1).copied().unwrap_or("0.0.0.0:7000");
            let (node, key) = listen(addr.parse()?).await?;
            println!("listening on {}", node.local_addr());
            println!("server key {}", hex(&key));
            serve(node, print).await
        }
        ["join", addr, key, name] => {
            let key = unhex(key).ok_or("a server key is 64 hex digits")?;
            if !good_name(name) {
                return Err("a name is 1 to 32 bytes without spaces".into());
            }
            let (typed, lines) = mpsc::channel(8);
            // Reading blocks, so it gets a thread of its own.
            std::thread::spawn(move || {
                for line in std::io::stdin().lines() {
                    if line.map_or(true, |line| typed.blocking_send(line).is_err()) {
                        break;
                    }
                }
            });
            join(addr.parse()?, key, name, lines, print).await
        }
        ["selftest"] => {
            let done = timeout(Duration::from_secs(9), selftest()).await;
            done.map_err(|_| "took more than 9 s")??;
            println!("selftest passed");
            Ok(())
        }
        _ => {
            println!("{HELP}");
            Ok(())
        }
    }
}
