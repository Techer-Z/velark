//! `velark-share host --tcp 25565`, and `velark-share join <invite>` at the friend's.
use std::{
    error::Error,
    io::BufRead,
    net::{Ipv4Addr, SocketAddr},
    time::Duration,
};
use tokio::sync::mpsc;
use velark_share::{Guest, Host, HostConfig, Identity, Invite, JoinConfig, Stats};

const USAGE: &str = "usage:
  velark-share host [--tcp PORT] [--udp PORT] [--friends N] [--listen PORT]
                    [--address IP:PORT] [--map]
  velark-share join INVITE [--port PORT]

While hosting, type: stats, invite, remove N or stop.
  --listen   port of the share itself, to forward in the router (default: any)
  --address  one more address for the invites, such as the public one
  --map      ask the router to forward the port";

type Failure = Box<dyn Error>;

fn main() -> Result<(), Failure> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    match args.split_first() {
        Some((command, rest)) if command == "host" => runtime.block_on(host(rest)),
        Some((command, rest)) if command == "join" => runtime.block_on(join(rest)),
        _ => Err(USAGE.into()),
    }
}

async fn host(mut args: &[String]) -> Result<(), Failure> {
    let identity = Identity::generate().map_err(|e| e.to_string())?;
    let mut config = HostConfig::new(identity);
    let (mut friends, mut map) = (1, false);
    let service = |port: &str| -> Result<SocketAddr, Failure> {
        Ok((Ipv4Addr::LOCALHOST, port.parse()?).into())
    };
    while let Some((name, rest)) = args.split_first() {
        args = rest;
        if name == "--map" {
            map = true;
            continue;
        }
        let (value, rest) = args.split_first().ok_or(USAGE)?;
        args = rest;
        match name.as_str() {
            "--tcp" => config.tcp = Some(service(value)?),
            "--udp" => config.udp = Some(service(value)?),
            "--friends" => friends = value.parse()?,
            "--listen" => config.listen.set_port(value.parse()?),
            "--address" => config.advertise.push(value.parse()?),
            _ => return Err(USAGE.into()),
        }
    }
    // The router has to know the port before the invite can name its address.
    let mut mapping = None;
    if map {
        if config.listen.port() == 0 {
            let free = std::net::UdpSocket::bind(config.listen)?;
            config.listen = free.local_addr()?;
        }
        let hour = Duration::from_secs(3600);
        match velark_portmap::open(config.listen.port(), 0, hour).await {
            Ok(got) => {
                config.advertise.push(got.external());
                mapping = Some(got);
            }
            Err(e) => eprintln!("the router did not forward the port: {e}"),
        }
    }
    let mut host = Host::start(config).await?;
    println!("sharing on {}", host.local_addr());
    for _ in 0..friends {
        println!("invite for one friend:\n{}", host.invite().await?.to_text());
    }
    let (lines, mut typed) = mpsc::channel(4);
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if lines.blocking_send(line).is_err() {
                break;
            }
        }
    });
    let mut listening = true;
    loop {
        tokio::select! {
            event = host.next_event() => match event {
                Some(event) => println!("{event:?}"),
                None => return Err("the share stopped".into()),
            },
            line = typed.recv(), if listening => {
                let Some(line) = line else {
                    listening = false;
                    continue;
                };
                match line.split_whitespace().collect::<Vec<_>>()[..] {
                    ["stats"] => print(&host.stats().await?),
                    ["invite"] => println!("{}", host.invite().await?.to_text()),
                    ["remove", guest] => match guest.parse() {
                        Ok(guest) if host.remove(guest).await? => println!("removed"),
                        _ => println!("no such guest"),
                    },
                    ["stop"] => break,
                    [] => {}
                    _ => println!("stats, invite, remove N or stop"),
                }
            }
            _ = tokio::signal::ctrl_c() => break,
        }
    }
    host.stop().await;
    if let Some(mapping) = mapping {
        let _ = mapping.close().await;
    }
    Ok(())
}

async fn join(args: &[String]) -> Result<(), Failure> {
    let mut config = JoinConfig::default();
    let invite = match args {
        [invite] => invite,
        [invite, name, port] if name == "--port" => {
            let port = Some(port.parse()?);
            (config.tcp_port, config.udp_port) = (port, port);
            invite
        }
        _ => return Err(USAGE.into()),
    };
    let mut guest = Guest::join(Invite::from_text(invite)?, config).await?;
    if let Some(at) = guest.tcp_addr() {
        println!("TCP: connect your program to {at}");
    }
    if let Some(at) = guest.udp_addr() {
        println!("UDP: connect your program to {at}");
    }
    loop {
        tokio::select! {
            event = guest.next_event() => match event {
                Some(event) => println!("{event:?}"),
                None => return Ok(()),
            },
            _ = tokio::signal::ctrl_c() => break,
        }
    }
    if let Ok(stats) = guest.stats().await {
        print(&stats);
    }
    guest.leave().await;
    Ok(())
}

fn print(stats: &Stats) {
    println!(
        "sent {} B, received {} B, {} datagrams dropped",
        stats.sent, stats.received, stats.dropped
    );
    for path in &stats.paths {
        println!(
            "guest {}: round trip {:?}, loss {:.2} %",
            path.guest,
            path.rtt.unwrap_or_default(),
            f64::from(path.loss_ppm) / 10_000.0
        );
    }
    for f in &stats.flows {
        let kind = if f.tcp { "TCP" } else { "UDP" };
        println!(
            "  {kind} flow {} of guest {}: sent {} B, received {} B",
            f.flow, f.guest, f.sent, f.received
        );
    }
}
