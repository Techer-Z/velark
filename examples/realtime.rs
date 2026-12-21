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
    game(a.clone(), b.clone()).await?;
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
