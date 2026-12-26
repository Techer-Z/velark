//! `velark-share host --game minecraft --guest ann`, and `velark-share join <invite>` at
//! Ann's.
use std::{
    io::{self, BufRead, ErrorKind},
    net::{Ipv4Addr, SocketAddr},
    path::PathBuf,
    process::ExitCode,
    time::Duration,
};
use tokio::sync::mpsc;
use velark_share::{
    Event, Guest, Host, HostConfig, Invite, JoinConfig, Named, PRESETS, Stats, Store,
    store::default_folder,
};

const USAGE: &str = "usage:
  velark-share host [--tcp PORT]... [--udp PORT]... [--game NAME] [--guest NAME]...
                    [--folder DIR] [--listen IP|PORT|IP:PORT] [--address IP:PORT] [--map]
  velark-share join INVITE [--port PORT]

While hosting, type: invite NAME, remove NAME, guests or stop. While joined: leave.
  --tcp, --udp  a port of this computer to share, up to 4 of each
  --game        minecraft, factorio, terraria or valheim
  --guest       make an invite for this friend; invites are kept for the next run
  --folder      where the key and the friends are kept
  --listen      where friends reach the share (default: the port of the last run)
  --address     one more address for the invites, such as the public one
  --map         ask the router to forward the port
  --port        listen on this port (and the next ones) instead; 0 takes any free one";

type Failure = Box<dyn std::error::Error>;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("velark-share: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Failure> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    match args.split_first() {
        Some((command, rest)) if command == "host" => runtime.block_on(host(rest)),
        Some((command, rest)) if command == "join" => runtime.block_on(join(rest)),
        Some((command, _)) if matches!(command.as_str(), "help" | "--help" | "-h") => {
            println!("velark-share {USAGE}");
            Ok(())
        }
        _ => Err(USAGE.into()),
    }
}

/// Lines from the keyboard, read on a thread of their own.
fn typed() -> mpsc::Receiver<String> {
    let (lines, typed) = mpsc::channel(4);
    std::thread::spawn(move || {
        for line in io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if lines.blocking_send(line).is_err() {
                break;
            }
        }
    });
    typed
}

struct Hosting {
    config: HostConfig,
    folder: PathBuf,
    names: Vec<String>,
    port: Option<u16>,
    map: bool,
}

fn options(mut args: &[String], mut config: HostConfig) -> Result<Hosting, Failure> {
    let (mut folder, mut names, mut port, mut map) = (default_folder(), Vec::new(), None, false);
    let number = |name: &str, value: &str| -> Result<u16, Failure> {
        let port = value.parse().ok().filter(|&p| p != 0);
        port.ok_or_else(|| format!("{name} needs a port number, not {value:?}").into())
    };
    let local = |port| SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    while let Some((name, rest)) = args.split_first() {
        args = rest;
        if name == "--map" {
            map = true;
            continue;
        }
        let (value, rest) = args
            .split_first()
            .ok_or_else(|| format!("{name} needs a value\n{USAGE}"))?;
        args = rest;
        match name.as_str() {
            "--tcp" => config.tcp.push(local(number(name, value)?)),
            "--udp" => config.udp.push(local(number(name, value)?)),
            "--game" => {
                let word = value.to_lowercase();
                let preset = PRESETS
                    .iter()
                    .find(|p| p.name.to_lowercase().split(' ').next() == Some(&word));
                let preset = preset.ok_or_else(|| format!("no game {value:?} is known"))?;
                config.tcp.extend(preset.tcp.iter().map(|&p| local(p)));
                config.udp.extend(preset.udp.iter().map(|&p| local(p)));
            }
            "--guest" => names.push(value.clone()),
            "--folder" => folder = value.into(),
            "--listen" => {
                if let Ok(addr) = value.parse::<SocketAddr>() {
                    config.listen.set_ip(addr.ip());
                    port = Some(addr.port());
                } else if let Ok(ip) = value.parse() {
                    config.listen.set_ip(ip);
                } else {
                    let any = value == "0";
                    port = Some(if any { 0 } else { number(name, value)? });
                }
            }
            "--address" => {
                let addr = value.parse();
                let bad = || format!("--address needs IP:PORT, not {value:?}");
                config.advertise.push(addr.map_err(|_| bad())?);
            }
            _ => return Err(format!("unknown option {name}\n{USAGE}").into()),
        }
    }
    if config.tcp.is_empty() && config.udp.is_empty() {
        return Err(format!("name a port to share with --tcp, --udp or --game\n{USAGE}").into());
    }
    Ok(Hosting {
        config,
        folder,
        names,
        port,
        map,
    })
}

async fn host(args: &[String]) -> Result<(), Failure> {
    // The key is replaced by the kept one once the folder is known.
    let placeholder = velark_share::Identity::generate().map_err(|e| e.to_string())?;
    let Hosting {
        mut config,
        folder,
        mut names,
        port,
        map,
    } = options(args, HostConfig::new(placeholder))?;
    let store = Store::open(&folder)?;
    config.identity = store.identity()?;
    if names.is_empty() && store.guests()?.is_empty() {
        names.push("friend".into());
    }
    for name in &names {
        store.add(name)?;
    }
    let friends = store.guests()?;
    config.invites = friends.iter().map(|g| g.secret).collect();
    // The same port as last time, or the invites of then would lead nowhere.
    config.listen.set_port(port.or(store.port()).unwrap_or(0));
    let wanted = config.listen.port();
    let mut host = Host::start(config).await.map_err(|e| match e.kind() {
        ErrorKind::AddrInUse => format!(
            "port {wanted} is in use; is a share running already? --listen 0 takes a new \
             port, and old invites then stop working"
        ),
        _ => e.to_string(),
    })?;
    store.set_port(host.local_addr().port())?;
    let mut mapping = None;
    if map {
        let hour = Duration::from_secs(3600);
        match velark_portmap::open(host.local_addr().port(), 0, hour).await {
            Ok(got) => {
                host.set_public(got.external());
                mapping = Some(got);
            }
            Err(e) => eprintln!("the router did not forward the port: {e}"),
        }
    }
    println!("sharing on {}", host.local_addr());
    let show = |host: &Host, friend: &Named| {
        let text = host.invite_for(friend.secret).to_text();
        println!("invite for {}:\n{text}", friend.name);
    };
    for friend in &friends {
        show(&host, friend);
    }
    let mut lines = typed();
    let mut listening = true;
    let name_of = |store: &Store, key: [u8; 32]| {
        let friends = store.guests().unwrap_or_default();
        let found = friends.into_iter().find(|g| g.key() == key);
        found.map_or_else(|| "somebody".into(), |g| g.name)
    };
    // Who is in, to name them when they leave.
    let mut inside = std::collections::HashMap::new();
    loop {
        tokio::select! {
            event = host.next_event() => match event {
                Some(Event::Joined { guest, addr, invite }) => {
                    let name = name_of(&store, invite);
                    println!("{name} joined from {addr}");
                    inside.insert(guest, name);
                }
                Some(Event::Left { guest }) => {
                    let name = inside.remove(&guest).unwrap_or_else(|| "somebody".into());
                    println!("{name} left");
                }
                Some(_) => {}
                None => return Err("the share stopped unexpectedly".into()),
            },
            line = lines.recv(), if listening => {
                let Some(line) = line else {
                    listening = false;
                    continue;
                };
                match line.split_whitespace().collect::<Vec<_>>()[..] {
                    ["guests" | "stats"] => print_guests(&store.guests()?, &host.stats().await?),
                    ["invite", name] => match store.add(name) {
                        Ok(friend) => {
                            host.allow(friend.secret).await?;
                            show(&host, &friend);
                        }
                        Err(e) => println!("{e}"),
                    },
                    ["remove", name] => match store.remove(name)? {
                        Some(gone) => {
                            host.revoke(gone.secret).await?;
                            println!("{name} is removed");
                        }
                        None => println!("there is no {name}"),
                    },
                    ["stop"] => break,
                    [] => {}
                    _ => println!("invite NAME, remove NAME, guests or stop"),
                }
            }
            event = async { mapping.as_mut()?.next_event().await }, if mapping.is_some() => {
                use velark_portmap::Event as Router;
                match event {
                    Some(Router::Changed(at) | Router::Recovered(at)) => {
                        host.set_public(at);
                        println!("the router's address changed, these are the invites now");
                        for friend in &store.guests()? {
                            show(&host, friend);
                        }
                    }
                    Some(Router::Failed(e)) => println!("the router did not renew the port: {e}"),
                    None => {}
                }
            }
            _ = tokio::signal::ctrl_c() => break,
        }
    }
    host.stop().await;
    if let Some(mapping) = mapping {
        let _ = mapping.close().await;
    }
    println!("stopped");
    Ok(())
}

fn print_guests(friends: &[Named], stats: &Stats) {
    for friend in friends {
        match stats.paths.iter().find(|p| p.invite == friend.key()) {
            Some(path) => println!(
                "{}: connected, round trip {:.1} ms, loss {:.2} %",
                friend.name,
                path.rtt.unwrap_or_default().as_secs_f64() * 1000.0,
                f64::from(path.loss_ppm) / 10_000.0
            ),
            None => println!("{}: not connected", friend.name),
        }
    }
    println!(
        "sent {} B, received {} B, {} connections open, {} datagrams dropped",
        stats.sent,
        stats.received,
        stats.flows.len(),
        stats.dropped
    );
}

async fn join(args: &[String]) -> Result<(), Failure> {
    let mut config = JoinConfig::default();
    let invite = match args {
        [invite] => invite,
        [invite, name, port] if name == "--port" => {
            let bad = || format!("--port needs a port number, not {port:?}");
            let port = Some(port.parse().map_err(|_| bad())?);
            (config.tcp_port, config.udp_port) = (port, port);
            invite
        }
        _ => return Err(USAGE.into()),
    };
    let mut guest = Guest::join(Invite::from_text(invite)?, config).await?;
    for at in guest.tcp_addrs() {
        println!("TCP: connect your program to {at}");
    }
    for at in guest.udp_addrs() {
        println!("UDP: connect your program to {at}");
    }
    let mut lines = typed();
    let mut listening = true;
    loop {
        tokio::select! {
            event = guest.next_event() => match event {
                Some(Event::Connected { .. }) => println!("connected again"),
                Some(Event::Disconnected) => println!("lost the host, trying again"),
                Some(Event::Removed) => return Err("the host removed you".into()),
                Some(_) => {}
                None => return Err("the share stopped unexpectedly".into()),
            },
            line = lines.recv(), if listening => match line.as_deref().map(str::trim) {
                Some("leave" | "stop") => break,
                Some(_) => {}
                None => listening = false,
            },
            _ = tokio::signal::ctrl_c() => break,
        }
    }
    guest.leave().await;
    println!("left");
    Ok(())
}
