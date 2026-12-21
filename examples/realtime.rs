mod support;
use std::time::Duration;
use velark::tls::Error;
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Error> {
    tokio::time::timeout(Duration::from_secs(10), demo()).await?
}
async fn demo() -> Result<(), Error> {
    let (a, b) = support::pair().await?;
    println!(
        "Mutually authenticated {} and {}",
        a.remote_address(),
        b.remote_address()
    );
    game(a, b).await?;
    let (a, b) = support::pair().await?;
    voice(a, b).await?;
    let (a, b) = support::pair().await?;
    let budget = velark::media::ReassemblyBudget::new(64 * 1024);
    tokio::try_join!(
        video(a.clone(), b.clone(), 1, budget.clone()),
        video(b, a, 2, budget)
    )?;
    let (a, b) = support::pair().await?;
    desktop(a, b).await?;
    mixed().await?;
    Ok(())
}
use velark::{
    profile::{Map, Profile},
    queue::Queue,
    session::{Event, split},
};
async fn game(a: quinn::Connection, b: quinn::Connection) -> Result<(), Error> {
    let (mut tx, _) = split(a);
    let (_, mut rx) = split(b);
    let mut map = Map::default();
    map.set(1, Some(Profile::GAME_STATE));
    let mut q = Queue::new(2, 64);
    let now = std::time::Instant::now();
    for x in [10u16, 11, 12] {
        q.push(
            Profile::GAME_STATE
                .packet(1, &x.to_be_bytes(), now)
                .ok_or("bad state")?,
            now,
        );
    }
    let packet = q.pop(now).ok_or("missing state")?;
    tx.send_pending(packet).await?.ok_or("expired")?;
    let Event::Data(msg) = rx.recv_checked(&map).await? else {
        return Err("rejected update".into());
    };
    let x = u16::from_be_bytes(msg.payload.as_ref().try_into()?);
    assert_eq!(x, 12);
    assert_eq!(q.depth(), 0);
    println!("Game position {x}");
    Ok(())
}
use velark::media::{Chunk, SampleClock};
async fn voice(a: quinn::Connection, b: quinn::Connection) -> Result<(), Error> {
    let (mut tx, _) = split(a);
    let (_, mut rx) = split(b);
    let mut map = Map::default();
    map.set(3, Some(Profile::VOICE));
    let mut clock = SampleClock::new(48000, 0).ok_or("bad clock")?;
    let mut interval = tokio::time::interval(clock.duration(480));
    let step = clock.duration(480);
    let capture = std::time::Instant::now();
    let first_tick = capture + step * 2;
    let mut playout =
        velark::playout::Playout::new(0, first_tick, step, 8).ok_or("invalid schedule")?;
    for frame in 0..5 {
        interval.tick().await;
        let pcm: Vec<_> = (0..480)
            .flat_map(|n| {
                let s: i16 = if n % 48 < 24 { 500 } else { -500 };
                s.to_le_bytes()
            })
            .collect();
        let ts = clock.advance(480);
        if !tx
            .send_media(
                3,
                frame,
                ts,
                &pcm,
                tokio::time::Instant::now() + Profile::VOICE.lifetime,
            )
            .await?
        {
            return Err("audio expired".into());
        }
        let Event::Data(m) = rx.recv_checked(&map).await? else {
            return Err("audio rejected".into());
        };
        let part = Chunk::parse(&m.payload).ok_or("invalid audio")?;
        assert_eq!(part.timestamp, frame * 480);
        assert_eq!(part.data, pcm);
        assert_eq!(
            playout.insert(part, capture + step * frame),
            velark::playout::Admission::Buffered
        );
    }
    // Drive the local clock deterministically so scheduler jitter cannot alter this demo.
    for frame in 0..5 {
        let tick = playout
            .poll(first_tick + step * frame)
            .ok_or("missing tick")?;
        assert_eq!(tick.sample.ok_or("audio gap")?.frame, frame);
    }
    println!("Audio delivered 2400 synthetic samples");
    Ok(())
}
async fn video(
    a: quinn::Connection,
    b: quinn::Connection,
    source: u8,
    budget: velark::media::ReassemblyBudget,
) -> Result<(), Error> {
    let (mut tx, _) = split(a);
    let (_, mut rx) = split(b);
    let mut map = Map::default();
    map.set(4, Some(Profile::VIDEO));
    let data = vec![source; 3000];
    let ttl = Profile::VIDEO.lifetime;
    let mut r = velark::media::Reassembler::with_budget(ttl, budget);
    if !tx
        .send_media(4, 0, 0, &data, tokio::time::Instant::now() + ttl)
        .await?
    {
        return Err("frame expired".into());
    }
    loop {
        let Event::Data(m) = rx.recv_checked(&map).await? else {
            return Err("video rejected".into());
        };
        let p = Chunk::parse(&m.payload).ok_or("invalid video")?;
        if let Some(sample) = r.try_push(p, std::time::Instant::now())? {
            assert_eq!(sample.data, data);
            println!("Video source {source} delivered {} bytes", data.len());
            return Ok(());
        }
    }
}
async fn desktop(a: quinn::Connection, b: quinn::Connection) -> Result<(), Error> {
    use velark::control::{ControlPolicy, StreamLimits, Writer};
    let mut writer = Writer::open(&a, 9).await?;
    writer.send(b"press").await?;
    writer.send(b"release").await?;
    writer.finish()?;
    let (mut tx, _) = split(a);
    let (_, mut rx) = split(b.clone());
    let mut map = Map::default();
    map.set(2, Some(Profile::CURSOR));
    tx.send(2, Profile::CURSOR.mode, &[0, 42, 0, 24])?;
    let mut policy = ControlPolicy::default();
    policy.allow(9, StreamLimits::new(7, 12, 2).ok_or("bad limits")?);
    let end = tokio::time::Instant::now() + Duration::from_secs(2);
    let mut controls = policy.accept_until(&b, end).await?;
    assert_eq!(controls.channel(), 9);
    for expected in [b"press".as_slice(), b"release"] {
        assert_eq!(
            controls.recv_until(end).await?.ok_or("missing event")?,
            expected
        )
    }
    let Event::Data(m) = rx.recv_checked(&map).await? else {
        return Err("cursor rejected".into());
    };
    assert_eq!(m.payload.as_ref(), [0, 42, 0, 24]);
    println!("Desktop controls and absolute pointer delivered");
    Ok(())
}
async fn mixed() -> Result<(), Error> {
    use velark::queue::{Pacer, Policy};
    let (a, b) = support::pair().await?;
    let (mut tx, _) = split(a);
    let (_, mut rx) = split(b);
    let mut q = Queue::new(3, 2000);
    assert!(q.reserve_interactive(1, 128));
    let now = std::time::Instant::now();
    let mut map = Map::default();
    for (ch, p) in [
        (4, Profile::VIDEO),
        (3, Profile::VOICE),
        (2, Profile::CURSOR),
    ] {
        map.set(ch, Some(p));
        q.push(p.packet(ch, &[ch], now).ok_or("invalid packet")?, now);
    }
    let mut pacer = Pacer::for_datagrams(100000, 1200, now).ok_or("invalid rate")?;
    let first = tx.flush(&mut q, Policy::Priority, &mut pacer, 1).await?;
    assert_eq!(first.sent, 1);
    let Event::Data(m) = rx.recv_checked(&map).await? else {
        return Err("input rejected".into());
    };
    assert_eq!(m.header.channel, 2);
    assert_eq!(
        tx.flush(&mut q, Policy::Priority, &mut pacer, 2)
            .await?
            .sent,
        2
    );
    let mut channels = vec![];
    for _ in 0..2 {
        let Event::Data(m) = rx.recv_checked(&map).await? else {
            return Err("media rejected".into());
        };
        channels.push(m.header.channel)
    }
    channels.sort_unstable();
    assert_eq!(channels, [3, 4]);
    println!("Mixed traffic delivered cursor first");
    Ok(())
}
