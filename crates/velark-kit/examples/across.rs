//! Everything the kit offers at once, while the network below changes. `across server ADDR`,
//! `across client ADDR KEY SECONDS`. Both must share a clock.
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime},
};
use velark_kit::{Event, Hear, Identity, Limits, Node, StreamKind, key_from_text, key_to_text};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
fn now() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_micros() as u64
}
/// Of one kind in one second: how many, the oldest in ms, and since when none came.
struct Kind { count: u32, oldest: u64, last: Instant, gap: u64, wrong: u32, next: u64 }
impl Kind {
    fn new() -> Self { Self { count: 0, oldest: 0, last: Instant::now(), gap: 0, wrong: 0, next: 0 } }
    fn add(&mut self, sent: u64) {
        self.count += 1;
        self.oldest = self.oldest.max(now().saturating_sub(sent) / 1000);
        self.gap = self.gap.max(self.last.elapsed().as_millis() as u64);
        self.last = Instant::now();
    }
    fn line(&mut self) -> String {
        let gap = self.gap.max(self.last.elapsed().as_millis() as u64);
        let s = format!("{}/{}/{}/{}", self.count, self.oldest, gap, self.wrong);
        (self.count, self.oldest, self.gap) = (0, 0, 0);
        s
    }
}
type Kinds = Arc<Mutex<Vec<Kind>>>;
fn kinds(n: usize) -> Kinds { Arc::new(Mutex::new((0..n).map(|_| Kind::new()).collect())) }
fn stamp(n: u64, len: usize) -> Vec<u8> {
    let mut b = [n.to_be_bytes(), now().to_be_bytes()].concat();
    b.resize(len, 7);
    b
}
fn read(b: &[u8]) -> (u64, u64) {
    (u64::from_be_bytes(b[..8].try_into().unwrap()), u64::from_be_bytes(b[8..16].try_into().unwrap()))
}
fn report(name: &'static str, k: Kinds) {
    tokio::spawn(async move {
        for s in 1.. {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let all: Vec<_> = k.lock().unwrap().iter_mut().map(Kind::line).collect();
            println!("{name} {s} {}", all.join(" "));
        }
    });
}
#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        ["server", addr] => server(addr.parse()?).await,
        ["client", addr, key, secs] => client(addr.parse()?, key, secs.parse()?).await,
        _ => Err("usage".into()),
    }
}
async fn server(addr: std::net::SocketAddr) -> Result<()> {
    let identity = Identity::generate()?;
    println!("key {}", key_to_text(&identity.public()));
    let mut node = Node::listen(addr, identity, [], Limits::anyone(16)).await?;
    // chat, input, pipe
    let k = kinds(3);
    report("UP", k.clone());
    loop {
        match node.next().await? {
            Event::JoinRequest(ask) => {
                let room = ask.accept().await?;
                room.hear(StreamKind::Data, Hear::Alone).await?;
                let voice = room.open_stream(StreamKind::Voice).await?;
                tokio::spawn(async move {
                    let (start, mut n) = (Instant::now(), 0);
                    let mut tick = tokio::time::interval(Duration::from_millis(20));
                    loop {
                        tick.tick().await;
                        if voice.push(start.elapsed(), &stamp(n, 80)).is_err() { break; }
                        if n % 2 == 0 && room.set((n / 2 % 20) as u32, &stamp(n, 24)).await.is_err() { break; }
                        if n % 3 == 0 && room.send(&stamp(n / 3, 60)).await.is_err() { break; }
                        n += 1;
                    }
                });
            }
            Event::Message { body, .. } => {
                let (n, t) = read(&body);
                let mut k = k.lock().unwrap();
                if n != k[0].next { k[0].wrong += 1; }
                k[0].next = n + 1;
                k[0].add(t);
            }
            Event::Stream { frame, .. } => k.lock().unwrap()[1].add(read(&frame.data).1),
            Event::Call(call) => {
                let body = call.body().to_vec();
                let _ = call.answer(&body).await;
            }
            Event::Pipe(offer) => {
                let k = k.clone();
                let mut r = offer.accept().unwrap();
                tokio::spawn(async move {
                    let mut at = 0u64;
                    loop {
                        match r.read().await {
                            Ok(Some(b)) => {
                                let wrong = b.iter().enumerate().any(|(i, &x)| x != ((at + i as u64) % 251) as u8);
                                at += b.len() as u64;
                                let mut k = k.lock().unwrap();
                                k[2].wrong += u32::from(wrong);
                                k[2].add(now());
                                k[2].count += b.len() as u32 / 1000 - 1;
                            }
                            other => { println!("pipe ended {:?}", other.err()); break; }
                        }
                    }
                });
            }
            Event::Disconnected { reason, .. } => println!("LEFT {reason:?}"),
            _ => {}
        }
    }
}
async fn client(addr: std::net::SocketAddr, key: &str, secs: u64) -> Result<()> {
    let key = key_from_text(key).ok_or("bad key")?;
    let mut node = Node::connect(addr, key, Identity::generate()?, Limits::default()).await?;
    let room = {
        let join = node.join("room", b"");
        tokio::pin!(join);
        loop {
            tokio::select! { r = &mut join => break r?, e = node.next() => { e?; } }
        }
    };
    // chat, state, voice, calls
    let k = kinds(4);
    report("DOWN", k.clone());
    let input = room.open_stream(StreamKind::Data).await?;
    let start = Instant::now();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_millis(20));
        for n in 0.. {
            tick.tick().await;
            if let Err(e) = input.push(start.elapsed(), &stamp(n, 40)) { println!("input {e:?}"); break; }
            if n % 3 == 0 && let Err(e) = room.send(&stamp(n / 3, 60)).await { println!("chat {e:?}"); break; }
        }
    });
    let pipe = node.open_pipe(b"file");
    tokio::spawn(async move {
        let mut w = pipe.await.unwrap();
        let bytes: Vec<u8> = (0..251 * 64u32).map(|i| (i % 251) as u8).collect();
        loop { if let Err(e) = w.write(&bytes).await { println!("pipe {e:?}"); break; } }
    });
    let mut tick = tokio::time::interval(Duration::from_millis(50));
    while start.elapsed() < Duration::from_secs(secs) {
        tokio::select! {
            _ = tick.tick() => {
                let (call, k) = (node.call(1, &stamp(0, 32), Duration::from_secs(8)), k.clone());
                tokio::spawn(async move {
                    let r = call.await;
                    let mut k = k.lock().unwrap();
                    match r { Ok(b) => k[3].add(read(&b).1), Err(e) => { k[3].wrong += 1; println!("call {e:?}"); } }
                });
            }
            e = node.next() => match e? {
                Event::Message { body, .. } => {
                    let (n, t) = read(&body);
                    let mut k = k.lock().unwrap();
                    if k[0].next > 0 && n != k[0].next { k[0].wrong += 1; }
                    k[0].next = n + 1;
                    k[0].add(t);
                }
                Event::State { value: Some(v), .. } => k.lock().unwrap()[1].add(read(&v).1),
                Event::Stream { frame, .. } if frame.data.len() >= 16 => k.lock().unwrap()[2].add(read(&frame.data).1),
                e @ (Event::Disconnected { .. } | Event::Rejoined { .. } | Event::RejoinFailed { .. }) => println!("EVENT {e:?}"),
                _ => {}
            }
        }
    }
    Ok(())
}
