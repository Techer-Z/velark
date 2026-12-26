//! The command line of velark-lan: host or join a network and stay in it.
use std::{
    io::{self, BufRead, Write},
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    process::ExitCode,
    sync::Arc,
    time::Duration,
};
use velark_lan::{
    Event, HostSettings, Network, Options, Protocol, Route, STUN_SERVERS, device, invite::Invite,
    reach, tun,
};

const USAGE: &str = "velark-lan create [--network NAME] [--password WORD] [--subnet 10.A.B]
                  [--approve] [--hub]
velark-lan join INVITE [--password WORD]
velark-lan                       again in the network of before, as it was left
velark-lan knock CODE | trust NAME
velark-lan list | ping ADDRESS | invite | leave | stop
velark-lan kick | ban | unban | approve | deny KEY
velark-lan password NEW | lock | unlock | allow tcp|udp PORT | guard tcp|udp PORT | online | offline

For create and join:
  --name NAME          how others see you
  --state DIR          where the key and the network are kept
  --bind IP:PORT       default 0.0.0.0:0, or port 7700 for create
  --address IP:PORT    another address others reach you at, such as a forwarded port
  --port N             the UDP port, to forward it in the router by hand
  --map-port           ask the router to forward the port, until the program ends
  --door               for when that does not work: asks servers of Google, Cloudflare and
                       Nextcloud which address you have, and you knock with a friend's code
  --no-adapter         take part without a network adapter, to try it out
  --relay-only         never connect to others directly

The other commands speak to the program that runs with the same --state, and can also be
typed into it.";

const HOST_ONLY: [&str; 9] = [
    "kick", "ban", "unban", "approve", "deny", "lock", "unlock", "password", "knock",
];
/// The longest a command waits to be picked up.
const PATIENCE: Duration = Duration::from_secs(5);

struct Arguments {
    words: Vec<String>,
    options: Vec<(String, String)>,
}
impl Arguments {
    fn read(mut given: impl Iterator<Item = String>) -> Result<Self, String> {
        const FLAGS: [&str; 6] = [
            "approve",
            "hub",
            "no-adapter",
            "relay-only",
            "map-port",
            "door",
        ];
        const VALUES: [&str; 8] = [
            "network", "password", "subnet", "name", "state", "bind", "address", "port",
        ];
        let mut words = Vec::new();
        let mut options = Vec::new();
        while let Some(next) = given.next() {
            match next.strip_prefix("--") {
                None => words.push(next),
                Some(flag) if FLAGS.contains(&flag) => options.push((flag.into(), String::new())),
                Some(name) if VALUES.contains(&name) => {
                    let value = given.next().ok_or(format!("--{name} needs a value"))?;
                    options.push((name.into(), value));
                }
                Some(other) => return Err(format!("unknown option --{other}")),
            }
        }
        Ok(Self { words, options })
    }
    fn get(&self, name: &str) -> Option<&str> {
        let found = self.options.iter().find(|(n, _)| n == name);
        found.map(|(_, value)| value.as_str())
    }
    fn parse<T: std::str::FromStr>(&self, name: &str) -> Result<Option<T>, String> {
        let bad = |value: &str| format!("--{name}: cannot read {value}");
        self.get(name)
            .map(|value| value.parse().map_err(|_| bad(value)))
            .transpose()
    }
    fn state(&self) -> PathBuf {
        if let Some(state) = self.get("state") {
            return state.into();
        }
        let base = std::env::var_os("APPDATA")
            .or_else(|| std::env::var_os("XDG_STATE_HOME"))
            .map(PathBuf::from)
            .or_else(|| {
                let home = std::env::var_os("HOME")?;
                Some(PathBuf::from(home).join(".local/state"))
            });
        base.unwrap_or_default().join("velark-lan")
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    let done = match Arguments::read(std::env::args().skip(1)) {
        Ok(arguments) => match arguments.words.first().map(String::as_str) {
            Some("create") => run(&arguments, Start::Create).await,
            Some("join") => match arguments.words.get(1) {
                Some(invite) => run(&arguments, Start::Join(invite)).await,
                None => Err("join needs an invite".into()),
            },
            None => run(&arguments, Start::Resume).await,
            Some("help") => {
                println!("{USAGE}");
                Ok(())
            }
            Some(_) => tell(&arguments.state(), &arguments.words.join(" ")),
        },
        Err(e) => Err(e),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// Hand a command to the running program through a file, which needs no port that others
/// on this computer could use too.
fn tell(state: &Path, command: &str) -> Result<(), String> {
    let status = state.join("status");
    let request = state.join("command");
    let answer = state.join("answer");
    let _ = std::fs::remove_file(&answer);
    if !status.exists() {
        return Err(format!("nothing is running with {}", state.display()));
    }
    // In one step, so that half a command is never read.
    let new = state.join("command.new");
    std::fs::write(&new, command)
        .and_then(|()| std::fs::rename(&new, &request))
        .map_err(|e| e.to_string())?;
    let started = std::time::Instant::now();
    while started.elapsed() < PATIENCE {
        std::thread::sleep(Duration::from_millis(100));
        if let Ok(text) = std::fs::read_to_string(&answer)
            && text.ends_with('\n')
        {
            print!("{text}");
            let _ = std::fs::remove_file(&answer);
            return Ok(());
        }
    }
    let _ = std::fs::remove_file(&request);
    Err("no answer. Is it still running?".into())
}

enum Start<'a> {
    Create,
    Join(&'a str),
    Resume,
}

async fn run(arguments: &Arguments, start: Start<'_>) -> Result<(), String> {
    let state = arguments.state();
    let said = |e: io::Error| e.to_string();
    let kept = velark_lan::kept(&state).map_err(said)?;
    let hosting = match start {
        Start::Create => true,
        Start::Join(_) => false,
        Start::Resume => match &kept {
            Some(kept) => kept.hosting,
            None => {
                println!("{USAGE}");
                return Ok(());
            }
        },
    };
    let default = SocketAddr::from(([0; 4], if hosting { 7700 } else { 0 }));
    let name = arguments.get("name").map(str::to_owned).unwrap_or_else(|| {
        let host = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME"));
        // Resuming keeps the name of before.
        match start {
            Start::Resume if !hosting => String::new(),
            _ => host.unwrap_or_else(|_| "friend".into()),
        }
    });
    let mut bind: SocketAddr = arguments.parse("bind")?.unwrap_or(default);
    if let Some(port) = arguments.parse("port")? {
        bind.set_port(port);
    }
    let (happens, mut events) = tokio::sync::mpsc::channel(256);
    let options = Options {
        bind,
        map_port: arguments
            .get("map-port")
            .map(|_| Arc::new(reach::Router) as Arc<dyn reach::Mapper>),
        door: arguments
            .get("door")
            .map(|_| STUN_SERVERS.map(str::to_owned).to_vec()),
        events: Some(happens),
        addresses: arguments.parse("address")?.into_iter().collect(),
        name,
        state: Some(state.clone()),
        direct: arguments.get("relay-only").is_none(),
    };
    let said = |e: io::Error| e.to_string();
    let network = async {
        Ok::<_, String>(match start {
            Start::Resume => Network::resume(options).await.map_err(said)?,
            Start::Create => {
                let subnet = match arguments.get("subnet") {
                    Some(text) => Some(subnet(text)?),
                    None => None,
                };
                let settings = HostSettings {
                    network: arguments.get("network").unwrap_or("velark").into(),
                    password: arguments.get("password").map(str::to_owned),
                    subnet,
                    approve: arguments.get("approve").is_some(),
                    hub: arguments.get("hub").is_some(),
                };
                Network::create(options, settings).await.map_err(said)?
            }
            Start::Join(invite) => {
                let invite: Invite = invite.parse().map_err(|e| format!("{e}"))?;
                let password = arguments.get("password");
                println!("joining, this waits for the host");
                Network::join(options, &invite, password)
                    .await
                    .map_err(said)?
            }
        })
    };
    // Joining may take a code to be sent first, so say what happens meanwhile.
    let mut network = std::pin::pin!(network);
    let network = loop {
        tokio::select! {
            joined = &mut network => break joined?,
            Some(event) = events.recv() => report(&event),
        }
    };
    if kept.is_some_and(|k| k.leaving) && matches!(start, Start::Resume) {
        println!("telling the host that you left");
        return match network.leave().await {
            true => Ok(()),
            false => Err("the host is not reached. Run this again later".into()),
        };
    }
    // Held so that the adapter stays. Without one, packets have nowhere to go.
    let mut tap = None;
    if arguments.get("no-adapter").is_some() {
        let (device, other) = device::memory(64);
        network.attach(device);
        tap = Some(other);
    } else {
        let adapter = tun::open("velark0", network.address()).map_err(said)?;
        network.attach(adapter);
    }
    println!("your address is {}", network.address());
    if velark_lan::kept(&state)
        .ok()
        .flatten()
        .is_some_and(|k| !k.online)
    {
        println!("you are offline, type online to come back");
    }
    if let Some(invite) = network.invite() {
        println!("invite (holds the password, give it to friends only):\n{invite}");
    }
    let (lines, mut typed) = tokio::sync::mpsc::channel::<String>(16);
    // Ends with the input, which a service does not have.
    std::thread::spawn(move || {
        for line in io::stdin().lock().lines().map_while(Result::ok) {
            if lines.blocking_send(line).is_err() {
                break;
            }
        }
    });
    let status = state.join("status");
    let request = state.join("command");
    let _ = std::fs::remove_file(&request);
    let mut every = tokio::time::interval(Duration::from_millis(250));
    let leaving = loop {
        tokio::select! {
            event = events.recv() => match event {
                Some(Event::Removed { .. }) => break false,
                Some(event) => report(&event),
                None => break false,
            },
            Some(line) = typed.recv() => {
                match command(&network, &line) {
                    Outcome::Say(text) => println!("{text}"),
                    Outcome::Leave => break true,
                    Outcome::Stop => break false,
                }
            }
            _ = every.tick() => {
                let _ = std::fs::write(&status, list(&network));
                if let Ok(line) = std::fs::read_to_string(&request) {
                    let _ = std::fs::remove_file(&request);
                    let (text, end) = match command(&network, &line) {
                        Outcome::Say(text) => (text, None),
                        Outcome::Leave => ("left".into(), Some(true)),
                        Outcome::Stop => ("stopped".into(), Some(false)),
                    };
                    let _ = std::fs::write(state.join("answer"), format!("{text}\n"));
                    if let Some(leave) = end {
                        break leave;
                    }
                }
            }
            _ = tokio::signal::ctrl_c() => break false,
        }
    };
    let _ = std::fs::remove_file(&status);
    if !leaving {
        network.shutdown().await;
    } else if !network.leave().await {
        println!("the host has not heard it yet: run velark-lan once more when it is up");
    }
    drop(tap);
    Ok(())
}

fn subnet(text: &str) -> Result<[u8; 3], String> {
    let bad = || format!("--subnet takes three numbers such as 10.20.30, not {text}");
    let full: Ipv4Addr = format!("{text}.0").parse().map_err(|_| bad())?;
    // Only addresses that belong to nobody on the internet.
    if !full.is_private() {
        return Err("--subnet has to be private: 10.x.y, 172.16-31.x or 192.168.x".into());
    }
    let [a, b, c, _] = full.octets();
    Ok([a, b, c])
}

fn report(event: &Event) {
    match event {
        Event::MemberOnline(at) => println!("{at} is here"),
        Event::MemberOffline(at) => println!("{at} is gone"),
        Event::Route(at, Route::Direct) => println!("{at}: direct"),
        Event::Route(at, Route::Relayed) => println!("{at}: by way of the host"),
        Event::Route(_, Route::Offline) => {}
        Event::JoinRequest { key, name } => {
            let key = hex(key);
            println!("{name} asks to join: approve {key} or deny {key}");
        }
        Event::Waiting => println!("waiting for the host to let you in"),
        Event::Refused(_) | Event::Removed { .. } => println!("the host has put you out"),
        Event::KeyChanged(who) => println!(
            "WARNING: {} at {} now has another key than before. Either they installed anew, or \
             the host put somebody in their place. Nothing is sent to them. Ask your friend, \
             and if it is them: trust {}",
            who.name, who.address, who.name
        ),
        Event::HostLost => println!("lost the host, trying again"),
        Event::HostBack => println!("the host is back"),
        Event::PortOpen(at) => println!("your router forwards a port: {at}"),
        Event::PortFailed(why) => println!("your router did not forward the port: {why}"),
        Event::Public(at) => println!("from outside you are at {at}"),
        Event::DoorUseless => println!("your router uses another port for everybody"),
        Event::Code(code) => {
            println!("if nothing happens, send the host this code to knock with:\n{code}")
        }
    }
    let _ = io::stdout().flush();
}

enum Outcome {
    Say(String),
    Leave,
    Stop,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The member whose key starts with `start`, if only one does.
fn member(network: &Network, start: &str) -> Option<velark_lan::PublicKey> {
    let mut found = network.status().members.into_iter();
    let mut matching = found.by_ref().filter(|m| hex(&m.key).starts_with(start));
    let one = matching.next()?.key;
    (start.len() >= 4 && matching.next().is_none()).then_some(one)
}
/// A whole key, for those who are not members.
fn whole_key(text: &str) -> Option<velark_lan::PublicKey> {
    if text.len() != 64 || !text.is_ascii() {
        return None;
    }
    let mut key = [0; 32];
    for (i, byte) in key.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(key)
}

fn list(network: &Network) -> String {
    let status = network.status();
    let mut text = format!(
        "{}: you are {}{}{}",
        status.network,
        network.address(),
        if status.locked { ", locked" } else { "" },
        if status.connected { "" } else { ", host lost" },
    );
    for m in status.members {
        let route = match m.route {
            Route::Offline => "offline",
            Route::Direct => "direct",
            Route::Relayed => "relayed",
        };
        text += &format!("\n{:<15} {:<8} {}", m.address, route, m.name);
        if let Some(round_trip) = m.round_trip.filter(|_| m.route != Route::Offline) {
            text += &format!(
                "  {:.1} ms, {:.1}% lost",
                round_trip.as_secs_f64() * 1e3,
                f64::from(m.loss_ppm) / 1e4
            );
        }
        text += &format!("  key {}", &hex(&m.key)[..16]);
    }
    for who in status.distrusted {
        text += &format!(
            "\n{:<15} REFUSED  {}: its key is not the one {} had. trust {} if it is them",
            who.address, who.name, who.name, who.name
        );
    }
    text
}

fn command(network: &Network, line: &str) -> Outcome {
    let words: Vec<&str> = line.split_whitespace().collect();
    let with_key = |start: &str, act: &dyn Fn(velark_lan::PublicKey)| match member(network, start)
        .or_else(|| whole_key(start))
    {
        Some(key) => {
            act(key);
            "done".to_owned()
        }
        None => "no member has a key that starts so (give at least 4 digits)".to_owned(),
    };
    let done = || "done".to_owned();
    let text = match words[..] {
        [] => String::new(),
        [verb, ..] if network.invite().is_none() && HOST_ONLY.contains(&verb) => {
            "only the host can do that".into()
        }
        ["list"] => list(network),
        ["ping", address] => {
            let found = address.parse().ok().and_then(|a| network.member(a));
            match found.and_then(|m| Some((m.round_trip?, m.route))) {
                Some((round_trip, route)) => format!(
                    "{address}: {:.1} ms, {route:?}",
                    round_trip.as_secs_f64() * 1e3
                ),
                None => format!("{address} is not reached"),
            }
        }
        ["invite"] => match network.invite() {
            Some(invite) => invite.to_string(),
            None => "only the host has one".into(),
        },
        ["kick", key] => with_key(key, &|k| network.kick(k)),
        ["ban", key] => with_key(key, &|k| network.ban(k)),
        ["unban", key] => with_key(key, &|k| network.unban(k)),
        ["approve", key] => with_key(key, &|k| network.approve(k)),
        ["deny", key] => with_key(key, &|k| network.deny(k)),
        ["lock"] | ["unlock"] => {
            network.lock(words[0] == "lock");
            done()
        }
        ["online"] | ["offline"] => {
            network.set_online(words[0] == "online");
            done()
        }
        [verb @ ("allow" | "guard"), protocol @ ("tcp" | "udp"), port] => {
            let protocol = if protocol == "tcp" {
                Protocol::Tcp
            } else {
                Protocol::Udp
            };
            match port.parse() {
                Ok(port) => {
                    if verb == "allow" {
                        network.allow_port(protocol, port);
                    } else {
                        network.guard_port(protocol, port);
                    }
                    done()
                }
                Err(_) => "that is no port".into(),
            }
        }
        ["trust", ..] if words.len() > 1 => {
            network.trust(&words[1..].join(" "));
            done()
        }
        ["knock", code] => match network.knock(code) {
            Ok(()) => done(),
            Err(e) => e.to_string(),
        },
        ["password", new] if new.len() <= 64 => {
            network.set_password(new);
            done()
        }
        ["leave"] => return Outcome::Leave,
        ["stop"] => return Outcome::Stop,
        _ => USAGE.into(),
    };
    Outcome::Say(text)
}
