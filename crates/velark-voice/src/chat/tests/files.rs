//! Files through a real room.
use super::*;
use std::{collections::VecDeque, fs};

struct Folder(PathBuf);
impl Folder {
    fn new(what: &str) -> Self {
        let name = format!("velark-chat-{what}-{}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(path.join("saved")).unwrap();
        Self(path)
    }
    fn file(&self, name: &str, size: usize) -> (PathBuf, Vec<u8>) {
        let bytes: Vec<u8> = (0..size).map(|i| (i * 31 % 251) as u8).collect();
        fs::write(self.0.join(name), &bytes).unwrap();
        (self.0.join(name), bytes)
    }
    fn saved(&self) -> PathBuf {
        self.0.join("saved")
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

async fn offer(from: &Person, to: &Person, path: &std::path::Path) {
    from.typed.send(Wish::Offer(path.into())).await.unwrap();
    to.log.wait(" offers ").await;
}

#[tokio::test]
async fn a_file_goes_through_the_room_to_who_asks_for_it() {
    let folder = Folder::new("goes");
    let (path, bytes) = folder.file("holiday.zip", 1_500_000);
    let (addr, key, _server) = a_room().await;
    let ann = enter_private(addr, key, "ann", None);
    let ben = enter_private(addr, key, "ben", None);
    let eve = enter_private(addr, key, "eve", None);
    for person in [&ann, &ben, &eve] {
        for name in ["ann", "ben", "eve"] {
            person.log.wait(&format!("* {name} is here")).await;
        }
    }
    offer(&ann, &ben, &path).await;
    eve.log.wait("* ann offers holiday.zip (1.5 MB)").await;
    let get = Wish::Get(1, folder.saved());
    ben.typed.send(get).await.unwrap();
    ben.log.wait("* file 1 is saved as").await;
    ann.log.wait("holiday.zip was saved by ben").await;
    let saved = fs::read(folder.saved().join("holiday.zip")).unwrap();
    assert!(saved == bytes);
    ann.typed.send("did you get it?".into()).await.unwrap();
    ben.log.wait("ann: did you get it?").await;
    // Nothing of it looked like chat, and nothing seemed to be missing.
    let log = eve.log.0.lock().unwrap();
    assert!(!log.iter().any(|l| l.contains("held back")), "{log:?}");
}

#[tokio::test]
async fn a_room_that_would_give_it_to_everybody_is_given_no_file() {
    let folder = Folder::new("old");
    let (path, _) = folder.file("a.txt", 100);
    // It passes everything on to everybody, as those before 0.6.0 do.
    let (addr, key, _seen) = a_curious_room().await;
    let ann = enter_private(addr, key, "ann", None);
    let ben = enter_private(addr, key, "ben", None);
    ann.typed.send(Wish::Offer(path.clone())).await.unwrap();
    ann.log.wait("nobody is here yet").await;
    ann.typed.send("hello".into()).await.unwrap();
    ben.log.wait("ann: hello").await;
    ann.typed.send(Wish::Offer(path)).await.unwrap();
    ann.log.wait("is too old for it").await;
    assert!(
        !ben.log
            .0
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.contains("offers"))
    );
}

#[tokio::test]
async fn in_a_room_that_is_not_private_no_file_is_sent() {
    let folder = Folder::new("open");
    let (path, _) = folder.file("a.txt", 100);
    let (addr, key, _server) = a_room().await;
    let ann = enter(addr, key, "ann", None);
    ann.log.wait("ann is here").await;
    ann.typed.send(Wish::Offer(path)).await.unwrap();
    ann.log
        .wait("only be sent in a room that is end-to-end")
        .await;
}

/// Like `relay`, but what goes up takes its time, as on a line of this many bytes a second.
/// It holds a quarter of a second, and loses what is more.
async fn slow_relay(server: SocketAddr, rate: f64) -> SocketAddr {
    let near = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let far = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let addr = near.local_addr().unwrap();
    tokio::spawn(async move {
        let mut client = None;
        let (mut up, mut down) = ([0; 2048], [0; 2048]);
        let mut line: VecDeque<(Instant, Vec<u8>)> = VecDeque::new();
        let mut free = Instant::now();
        loop {
            let next = line.front().map(|(at, _)| *at);
            let due = async {
                match next {
                    Some(at) => tokio::time::sleep_until(at.into()).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                () = due => {
                    let (_, packet) = line.pop_front().unwrap();
                    let _ = far.send_to(&packet, server).await;
                }
                Ok((n, from)) = near.recv_from(&mut up) => {
                    client = Some(from);
                    let now = Instant::now();
                    free = free.max(now);
                    if free - now < Duration::from_millis(250) {
                        free += Duration::from_secs_f64(n as f64 / rate);
                        line.push_back((free, up[..n].to_vec()));
                    }
                }
                Ok((n, _)) = far.recv_from(&mut down) => {
                    if let Some(client) = client {
                        let _ = near.send_to(&down[..n], client).await;
                    }
                }
            }
        }
    });
    addr
}

#[tokio::test]
async fn a_file_on_a_slow_line_leaves_room_for_the_voice_and_the_chat() {
    let folder = Folder::new("slow");
    let (path, _) = folder.file("film.mp4", 20_000_000);
    let (addr, key, _server) = a_room().await;
    // 2 Mbit/s up. Voice takes about 100 kbit/s of it.
    let ann = enter_private(slow_relay(addr, 250e3).await, key, "ann", Some(400.0));
    let ben = enter_private(addr, key, "ben", None);
    ann.log.wait("* ben is here").await;
    ben.log.wait("* ann is here").await;
    offer(&ann, &ben, &path).await;
    let before = loudness(&ben).await;
    let get = Wish::Get(1, folder.saved());
    ben.typed.send(get).await.unwrap();
    ben.log.wait("* file 1: ").await;
    let mut heard = vec![];
    for _ in 0..5 {
        heard.push(ben.listen([400.0, 1000.0]).await.0[0]);
    }
    let asked = Instant::now();
    ann.typed.send("still there?".into()).await.unwrap();
    ben.log.wait("ann: still there?").await;
    let chat = asked.elapsed();
    let done = ben.log.0.lock().unwrap();
    let last = done.iter().rfind(|l| l.contains("* file 1:")).cloned();
    println!("voice {before:.3} before, {heard:.3?} with the file; chat {chat:?}; {last:?}");
    assert!(chat < Duration::from_secs(2), "{chat:?}");
    let mean = heard.iter().sum::<f32>() / heard.len() as f32;
    assert!(mean > 0.8 * before, "{mean} instead of {before}");
}

#[tokio::test]
async fn who_did_not_ask_for_a_file_is_spared_its_bytes() {
    let folder = Folder::new("spared");
    let (path, _) = folder.file("a.bin", 500_000);
    let (addr, key, _server) = a_room().await;
    let ann = enter_private(addr, key, "ann", None);
    let ben = enter_private(addr, key, "ben", None);
    ann.log.wait("* ben is here").await;
    ben.log.wait("* ann is here").await;
    let bytes = Arc::new(Mutex::new(0));
    let count = bytes.clone();
    tokio::spawn(async move {
        let (mut node, _) = reach::connect(&[addr], None, key).await.unwrap();
        let _room = node.join(ROOM, b"eve").await.unwrap();
        while let Ok(event) = node.next().await {
            if let Event::Message { body, .. } = event {
                *count.lock().unwrap() += body.len();
            }
        }
    });
    ann.log.wait("* eve is here").await;
    offer(&ann, &ben, &path).await;
    let get = Wish::Get(1, folder.saved());
    ben.typed.send(get).await.unwrap();
    ann.log.wait("a.bin was saved by ben").await;
    // What is said last comes last.
    ann.typed.send("done".into()).await.unwrap();
    ben.log.wait("ann: done").await;
    sleep(Duration::from_millis(200)).await;
    let bytes = *bytes.lock().unwrap();
    assert!((1..5000).contains(&bytes), "{bytes}");
}

/// A line both ways: so many bytes a second, and as much time each way. It holds what comes
/// in a tenth of a second.
async fn line(server: SocketAddr, rate: f64, each_way: Duration) -> SocketAddr {
    let near = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let far = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let addr = near.local_addr().unwrap();
    let client = Arc::new(Mutex::new(None::<SocketAddr>));
    for up in [true, false] {
        let (from, to) = if up { (&near, &far) } else { (&far, &near) };
        let (from, to) = (from.clone(), to.clone());
        // Who is at the near end is learned from what goes up.
        let (client, learns) = (client.clone(), up.then(|| client.clone()));
        let (tx, mut rx) = mpsc::unbounded_channel::<(Instant, Vec<u8>)>();
        tokio::spawn(async move {
            while let Some((at, packet)) = rx.recv().await {
                tokio::time::sleep_until(at.into()).await;
                let to_whom = if up {
                    Some(server)
                } else {
                    *client.lock().unwrap()
                };
                if let Some(to_whom) = to_whom {
                    let _ = to.send_to(&packet, to_whom).await;
                }
            }
        });
        tokio::spawn(async move {
            let mut buffer = [0; 65536];
            let mut free = Instant::now();
            loop {
                let Ok((n, who)) = from.recv_from(&mut buffer).await else {
                    continue;
                };
                if let Some(client) = &learns {
                    *client.lock().unwrap() = Some(who);
                }
                let now = Instant::now();
                free = free.max(now);
                if free - now < Duration::from_millis(100) {
                    free += Duration::from_secs_f64(n as f64 / rate);
                    let _ = tx.send((free + each_way, buffer[..n].to_vec()));
                }
            }
        });
    }
    addr
}
/// Ann and Ben in a room, each on a line of this many bytes a second, once both have the keys.
async fn two_on_lines(rate: f64) -> (Person, Person, SocketAddr, PublicKey) {
    let (addr, key, _) = a_room().await;
    let each_way = Duration::from_millis(10);
    let ann = enter_private(line(addr, rate, each_way).await, key, "ann", None);
    let ben = enter_private(line(addr, rate, each_way).await, key, "ben", None);
    ann.log.wait("* ben is here").await;
    ben.log.wait("* ann is here").await;
    ann.typed.send("hello".into()).await.unwrap();
    ben.log.wait("ann: hello").await;
    (ann, ben, addr, key)
}

#[tokio::test]
async fn more_files_than_pipes_all_arrive() {
    let folder = Folder::new("many");
    let (ann, ben, addr, key) = two_on_lines(5e6).await;
    let eve = enter_private(addr, key, "eve", None);
    let dan = enter_private(addr, key, "dan", None);
    for person in [&eve, &dan] {
        person.log.wait("* ann is here").await;
        person.typed.send("hello".into()).await.unwrap();
    }
    ann.log.wait("eve: hello").await;
    ann.log.wait("dan: hello").await;
    let files = [("1.bin", 700_001), ("2.bin", 700_002)].map(|(n, size)| folder.file(n, size));
    let everybody = [(&ben, "ben"), (&eve, "eve"), (&dan, "dan")];
    for (path, _) in &files {
        ann.typed.send(Wish::Offer(path.clone())).await.unwrap();
        let name = path.file_name().unwrap().to_str().unwrap();
        for (person, _) in everybody {
            person.log.wait(&format!("offers {name}")).await;
        }
    }
    // Six at once.
    for (person, name) in everybody {
        for nth in 1..=2 {
            let get = Wish::Get(nth, folder.saved().join(name));
            person.typed.send(get).await.unwrap();
        }
    }
    for (_, name) in everybody {
        for (path, bytes) in &files {
            let file = path.file_name().unwrap().to_str().unwrap();
            ann.log.wait(&format!("{file} was saved by {name}")).await;
            assert!(fs::read(folder.saved().join(name).join(file)).unwrap() == *bytes);
        }
    }
}

#[tokio::test]
async fn a_file_stopped_half_way_leaves_nothing_and_can_be_had_again() {
    let folder = Folder::new("stopped");
    // Three seconds or so.
    let (path, bytes) = folder.file("long.bin", 1_500_000);
    let (ann, ben, ..) = two_on_lines(500e3).await;
    offer(&ann, &ben, &path).await;
    let part = folder.saved().join("long.bin.part");
    let until = async |there: &dyn Fn() -> bool| {
        let limit = Instant::now() + Duration::from_secs(10);
        while !there() {
            assert!(Instant::now() < limit);
            sleep(Duration::from_millis(5)).await;
        }
    };
    ben.typed.send(Wish::Get(1, folder.saved())).await.unwrap();
    until(&|| fs::metadata(&part).is_ok_and(|m| m.len() > 100_000)).await;
    ben.typed.send(Wish::Stop(1)).await.unwrap();
    until(&|| fs::read_dir(folder.saved()).unwrap().next().is_none()).await;
    ben.typed.send(Wish::Get(1, folder.saved())).await.unwrap();
    ann.log.wait("long.bin was saved by ben").await;
    assert!(fs::read(folder.saved().join("long.bin")).unwrap() == bytes);
    // Now who has it takes it back.
    ben.typed.send(Wish::Get(1, folder.saved())).await.unwrap();
    let part = folder.saved().join("long (2).bin.part");
    until(&|| fs::metadata(&part).is_ok_and(|m| m.len() > 100_000)).await;
    ann.typed.send(Wish::Stop(1)).await.unwrap();
    until(&|| fs::read_dir(folder.saved()).unwrap().count() == 1).await;
}

#[tokio::test]
async fn nobody_can_push_a_pipe_on_somebody() {
    let (ann, ben, addr, key) = two_on_lines(5e6).await;
    let (mut node, _) = reach::connect(&[addr], None, key).await.unwrap();
    let _room = node.join(ROOM, b"eve").await.unwrap();
    for member in 0..5 {
        for run in [0, 1, 2] {
            let label = Label { member, run }.write();
            let opened = node.open_pipe(&label);
            // Whether it was taken shows at its end.
            let opened = async { opened.await?.finish().await };
            tokio::pin!(opened);
            // It has to be heard for the answer to come.
            let answer = loop {
                tokio::select! {
                    answer = &mut opened => break answer,
                    event = node.next() => drop(event.unwrap()),
                }
            };
            // Ann and Ben are 1 and 2. They refuse it themselves, which only the room hears.
            let there = [1, 2].contains(&member);
            assert!(there || answer.is_err(), "to {member}, run {run}");
        }
    }
    ben.typed.send("still here".into()).await.unwrap();
    ann.log.wait("ben: still here").await;
}

/// How fast a file is, and how long chat takes meanwhile. Run it with `--nocapture`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "measures"]
async fn measure_files() {
    let lines = [
        ("no limit", None, 40_000_000),
        ("100 Mbit/s, 50 ms", Some((12.5e6, 12)), 40_000_000),
        ("100 Mbit/s, 200 ms", Some((12.5e6, 50)), 40_000_000),
        ("20 Mbit/s, 50 ms", Some((2.5e6, 12)), 12_000_000),
        ("2 Mbit/s, 50 ms", Some((250e3, 12)), 2_000_000),
    ];
    let only = std::env::var("LINE").ok().and_then(|n| n.parse().ok());
    for (nth, (what, limits, size)) in lines.into_iter().enumerate() {
        if only.is_some_and(|only: usize| only != nth) {
            continue;
        }
        let folder = Folder::new(&format!("measure-{nth}"));
        let (path, bytes) = folder.file("film.mp4", size);
        let (addr, key, _server) = a_room().await;
        let (mut a, mut b) = (addr, addr);
        if let Some((rate, ms)) = limits {
            // Both people have such a line, so the file takes both.
            a = line(addr, rate, Duration::from_millis(ms)).await;
            b = line(addr, rate, Duration::from_millis(ms)).await;
        }
        let ann = enter_private(a, key, "ann", None);
        let ben = enter_private(b, key, "ben", None);
        ann.log.wait("* ben is here").await;
        ben.log.wait("* ann is here").await;
        // It waits for the keys, which come after the names.
        ann.typed.send("hello".into()).await.unwrap();
        ben.log.wait("ann: hello").await;
        offer(&ann, &ben, &path).await;
        let began = Instant::now();
        ben.typed.send(Wish::Get(1, folder.saved())).await.unwrap();
        let mut chat = vec![];
        let saved = || {
            let log = ben.log.0.lock().unwrap();
            log.iter().any(|l| l.contains("is saved as"))
        };
        while !saved() && chat.len() < 2000 {
            let text = format!("word {}.", chat.len());
            let asked = Instant::now();
            ann.typed.send(text.as_str().into()).await.unwrap();
            while !ben.log.0.lock().unwrap().iter().any(|l| l.contains(&text)) {
                sleep(Duration::from_millis(1)).await;
            }
            chat.push(asked.elapsed());
            sleep(Duration::from_millis(20)).await;
        }
        let took = began.elapsed().as_secs_f64();
        assert!(fs::read(folder.saved().join("film.mp4")).unwrap() == bytes);
        chat.sort();
        let ms = |at: usize| chat[at].as_secs_f64() * 1e3;
        println!(
            "{what:20} {:7.1} Mbit/s   chat median {:5.0} ms, worst {:5.0} ms",
            size as f64 * 8.0 / took / 1e6,
            ms(chat.len() / 2),
            ms(chat.len() - 1)
        );
    }
}
