#[path = "../../tests/common/mod.rs"]
mod common;
use common::identity;
use velark::{
    tls::Error,
    transport::{Client, Listener, peer_leaf},
};
pub async fn pair() -> Result<(quinn::Connection, quinn::Connection), Error> {
    let addr = "127.0.0.1:0".parse()?;
    let a = identity();
    let b = identity();
    let ac = a.chain.clone();
    let bc = b.chain.clone();
    let client = Client::bind(addr, a, bc.clone())?;
    let server = Listener::bind(addr, b, ac.clone())?;
    let addr = server.local_addr()?;
    let (a, b) = tokio::try_join!(client.connect(addr, "localhost"), server.accept())?;
    if peer_leaf(&a).as_ref() != bc.first() || peer_leaf(&b).as_ref() != ac.first() {
        return Err("unauthorized peer".into());
    }
    Ok((a, b))
}
