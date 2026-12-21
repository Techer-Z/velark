#[path = "../../tests/common/mod.rs"]
mod common;
use common::identity;
use velark::{
    tls::Error,
    transport::{Client, Listener, PeerAllowlist},
};
pub async fn pair() -> Result<(quinn::Connection, quinn::Connection), Error> {
    let addr = "127.0.0.1:0".parse()?;
    let a = identity();
    let b = identity();
    let ac = a.chain.clone();
    let bc = b.chain.clone();
    let client = Client::bind_pinned(addr, a, bc.clone(), PeerAllowlist::new(bc))?;
    let server = Listener::bind_pinned(addr, b, ac.clone(), PeerAllowlist::new(ac))?;
    let addr = server.local_addr()?;
    let (a, b) = tokio::try_join!(client.connect(addr, "localhost"), server.accept())?;
    Ok((a, b))
}
