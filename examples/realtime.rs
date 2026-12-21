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
    Ok(())
}
