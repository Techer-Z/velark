//! The command line of velark-lan: host or join a network and stay in it.
use std::{
    io::{self, BufRead, Write},
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    process::ExitCode,
    sync::Arc,
    time::{Duration, SystemTime},
};
use tokio::sync::mpsc;
use velark_lan::{
    Event, HostSettings, Network, Options, Protocol, Route, STUN_SERVERS, Subnets, device,
    invite::Invite, reach, tun,
};

const USAGE: &str = "velark-lan create [--network NAME] [--password WORD] [--subnet 10.A.B]
                  [--approve] [--hub]
velark-lan join INVITE [--password WORD]
velark-lan                       again in the networks of before, as they were left
velark-lan in NAME COMMAND       which network is meant, if there are several
velark-lan knock CODE | trust NAME
velark-lan list | ping ADDRESS | invite | leave | stop
velark-lan kick | ban | unban | approve | deny KEY
velark-lan password NEW | lock | unlock | allow tcp|udp PORT | guard tcp|udp PORT | online | offline

For create and join:
  --name NAME          how others see you
  --state DIR          where the keys and the networks are kept
  --bind IP:PORT       default 0.0.0.0:0, or port 7700 for create
  --address IP:PORT    another address others reach you at, such as a forwarded port
  --port N             the UDP port, to forward it in the router by hand
  --map-port           ask the router to forward the port, until the program ends
  --door               for when that does not work: asks servers of Google, Cloudflare and
                       Nextcloud which address you have, and you knock with a friend's code
  --no-adapter         take part without a network adapter, to try it out
  --relay-only         never connect to others directly
  --lan-games on|off   Windows: whether broadcasts of games go into the network rather than
                       to the physical LAN. Kept, on at first

create and join add a network to those kept, and run them all. The other commands speak to
the program that runs with the same --state, and can also be typed into it, as can join.";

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
        const VALUES: [&str; 9] = [
            "network",
            "password",
            "subnet",
            "name",
            "state",
            "bind",
            "address",
            "port",
            "lan-games",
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
    let first = std::env::args().nth(1);
    if matches!(first.as_deref(), Some("help" | "--help" | "-h")) {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let done = match Arguments::read(std::env::args().skip(1)) {
        Ok(arguments) => match arguments.words.first().map(String::as_str) {
            Some("create") => run(&arguments, Start::Create).await,
            Some("join") => match arguments.words.get(1) {
                // A running program takes it in.
                Some(_) if running(&arguments.state()) => {
                    tell(&arguments.state(), &arguments.words.join(" "))
                }
                Some(invite) => run(&arguments, Start::Join(invite)).await,
                None => Err("join needs an invite".into()),
            },
            None => run(&arguments, Start::Resume).await,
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

/// Whether a program with this state directory wrote its status a moment ago.
fn running(state: &Path) -> bool {
    let written = std::fs::metadata(state.join("status")).and_then(|m| m.modified());
    written.is_ok_and(|at| {
        SystemTime::now()
            .duration_since(at)
            .is_ok_and(|age| age < Duration::from_secs(3))
    })
}

/// Hand a command to the running program through a file, which needs no port that others
/// on this computer could use too.
fn tell(state: &Path, command: &str) -> Result<(), String> {
    let request = state.join("command");
    let answer = state.join("answer");
    let _ = std::fs::remove_file(&answer);
    if !running(state) {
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

/// One network that the program is in.
struct One {
    directory: PathBuf,
    network: Network,
    /// Held so that a made-up adapter stays.
    tap: Option<device::Tap>,
}
impl One {
    /// What it is called, to tell it from the others.
    fn name(&self) -> String {
        let name = self.network.status().network;
        if name.is_empty() {
            self.folder_name()
        } else {
            name
        }
    }
    fn folder_name(&self) -> String {
        let name = self.directory.file_name().unwrap_or_default();
        name.to_string_lossy().into_owned()
    }
}

/// What all networks of the program share.
struct Program<'a> {
    arguments: &'a Arguments,
    state: PathBuf,
    subnets: Subnets,
    events: mpsc::Sender<(String, Event)>,
}
impl Program<'_> {
    /// The options for the network in `directory`.
    fn options(&self, directory: &Path, hosting: bool, fresh: bool) -> Result<Options, String> {
        let arguments = self.arguments;
        // A port that was used before is taken again by itself.
        let default = if hosting && fresh && free(7700) {
            7700
        } else {
            0
        };
        let mut bind = SocketAddr::from(([0; 4], default));
        if let Some(given) = arguments.parse("bind")? {
            bind = given;
        }
        if let Some(port) = arguments.parse("port")?
            && fresh
        {
            bind.set_port(port);
        }
        // Resuming keeps the name of before.
        let name = arguments.get("name").map(str::to_owned).unwrap_or_else(|| {
            let host = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME"));
            match fresh || hosting {
                true => host.unwrap_or_else(|_| "friend".into()),
                false => String::new(),
            }
        });
        let (happens, mut heard) = mpsc::channel(64);
        let (all, folder) = (self.events.clone(), directory.to_owned());
        tokio::spawn(async move {
            let folder = folder.file_name().unwrap_or_default();
            let folder = folder.to_string_lossy().into_owned();
            while let Some(event) = heard.recv().await {
                let _ = all.send((folder.clone(), event)).await;
            }
        });
        Ok(Options {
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
            state: Some(directory.to_owned()),
            subnets: self.subnets.clone(),
            direct: arguments.get("relay-only").is_none(),
        })
    }

    /// Give a network its adapter and say what there is to say.
    fn attach(&self, directory: PathBuf, network: Network) -> Result<One, String> {
        let mut tap = None;
        if self.arguments.get("no-adapter").is_some() {
            let (device, other) = device::memory(64);
            network.attach(device);
            tap = Some(other);
        } else {
            let adapter = tun::open(network.address(), velark_lan::lan_games(&self.state))
                .map_err(|e| e.to_string())?;
            network.attach(adapter);
        }
        let one = One {
            directory,
            network,
            tap,
        };
        println!("{}: your address is {}", one.name(), one.network.address());
        let kept = velark_lan::kept(&one.directory).ok().flatten();
        if kept.is_some_and(|k| !k.online) {
            println!("{}: you are offline, type online to come back", one.name());
        }
        if let Some(invite) = one.network.invite() {
            println!("invite (holds the password, give it to friends only):\n{invite}");
        }
        Ok(one)
    }

    /// Make or join one more network.
    async fn add(&self, invite: Option<&str>) -> Result<One, String> {
        let said = |e: io::Error| e.to_string();
        let arguments = self.arguments;
        let directory = velark_lan::new_network(&self.state).map_err(said)?;
        let options = self.options(&directory, invite.is_none(), true)?;
        let joined = match invite {
            None => {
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
                Network::create(options, settings).await
            }
            Some(invite) => {
                let invite: Invite = invite.parse().map_err(|e| format!("{e}"))?;
                println!("joining, this waits for the host");
                Network::join(options, &invite, arguments.get("password")).await
            }
        };
        let added = joined
            .map_err(said)
            .and_then(|network| self.attach(directory.clone(), network));
        if added.is_err() && velark_lan::kept(&directory).ok().flatten().is_none() {
            let _ = std::fs::remove_dir_all(&directory);
        }
        added
    }

    /// Be in a kept network again. `None` if all there was to do was to leave it.
    async fn resume(&self, directory: PathBuf) -> Result<Option<One>, String> {
        let said = |e: io::Error| e.to_string();
        let kept = velark_lan::kept(&directory).map_err(said)?;
        let Some(kept) = kept else { return Ok(None) };
        let options = self.options(&directory, kept.hosting, false)?;
        let network = Network::resume(options).await.map_err(said)?;
        if kept.leaving {
            println!("{}: telling the host that you left", kept.network);
            if !network.leave().await {
                println!("the host is not reached. It is told another time");
            }
            return Ok(None);
        }
        self.attach(directory, network).map(Some)
    }
}

/// Whether nothing else listens on `port`.
fn free(port: u16) -> bool {
    std::net::UdpSocket::bind(("0.0.0.0", port)).is_ok()
}

async fn run(arguments: &Arguments, start: Start<'_>) -> Result<(), String> {
    let state = arguments.state();
    let said = |e: io::Error| e.to_string();
    if running(&state) {
        return Err("it is running already. Stop it first, or type join into it".into());
    }
    let kept = velark_lan::networks(&state).map_err(said)?;
    if kept.is_empty() && matches!(start, Start::Resume) {
        println!("{USAGE}");
        return Ok(());
    }
    match arguments.get("lan-games") {
        Some(choice @ ("on" | "off")) => {
            velark_lan::set_lan_games(&state, choice == "on").map_err(said)?;
        }
        Some(_) => return Err("--lan-games takes on or off".into()),
        None => {}
    }
    let (events, mut happened) = mpsc::channel(256);
    let program = Program {
        arguments,
        state: state.clone(),
        subnets: Subnets::default(),
        events,
    };
    let mut all: Vec<One> = Vec::new();
    for (directory, kept) in kept {
        match program.resume(directory.clone()).await {
            Ok(one) => all.extend(one),
            // One that does not work must not keep the others away.
            Err(e) => eprintln!("{}: {e}", directory.display()),
        }
        drop(kept);
    }
    let invite = match start {
        Start::Join(invite) => Some(Some(invite)),
        Start::Create => Some(None),
        Start::Resume => None,
    };
    if let Some(invite) = invite {
        let mut adding = std::pin::pin!(program.add(invite));
        // Joining may take a code to be sent first, so say what happens meanwhile.
        let one = loop {
            tokio::select! {
                added = &mut adding => break added?,
                Some((network, event)) = happened.recv() => report(&network, &event),
            }
        };
        all.push(one);
    }
    if all.is_empty() {
        return Ok(());
    }
    let (lines, mut typed) = mpsc::channel::<String>(16);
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
    // Joins that were asked for while running.
    let (asked, mut to_join) = mpsc::channel::<String>(8);
    while !all.is_empty() {
        let mut line = None;
        let mut answer = false;
        tokio::select! {
            Some((folder, event)) = happened.recv() => {
                let found = all.iter().position(|o| o.folder_name() == folder);
                if let Some(i) = found {
                    report(&all[i].name(), &event);
                    if matches!(event, Event::Removed { .. } | Event::Refused(_)) {
                        all.remove(i).network.shutdown().await;
                    }
                }
            }
            Some(typed) = typed.recv() => line = Some(typed),
            Some(invite) = to_join.recv() => match program.add(Some(&invite)).await {
                Ok(one) => all.push(one),
                Err(e) => println!("{e}"),
            },
            _ = every.tick() => {
                let _ = std::fs::write(&status, lists(&all));
                if let Ok(asked) = std::fs::read_to_string(&request) {
                    let _ = std::fs::remove_file(&request);
                    line = Some(asked);
                    answer = true;
                }
            }
            _ = tokio::signal::ctrl_c() => break,
        }
        let Some(line) = line else { continue };
        let mut stop = false;
        let text = match command(&all, &line) {
            Outcome::Say(text) => text,
            Outcome::Stop => {
                stop = true;
                "stopped".into()
            }
            Outcome::Join(invite) => {
                let _ = asked.try_send(invite);
                "joining".into()
            }
            Outcome::Leave(i) => {
                let one = all.remove(i);
                let name = one.name();
                drop(one.tap);
                match one.network.leave().await {
                    true => format!("left {name}"),
                    false => format!("the host of {name} has not heard it: it is told next time"),
                }
            }
        };
        if answer {
            let _ = std::fs::write(state.join("answer"), format!("{text}\n"));
        } else {
            println!("{text}");
        }
        if stop {
            break;
        }
    }
    for one in all {
        one.network.shutdown().await;
    }
    let _ = std::fs::remove_file(&status);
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

fn report(network: &str, event: &Event) {
    print!("{network}: ");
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
    Join(String),
    /// The network at this place in the list.
    Leave(usize),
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

fn lists(all: &[One]) -> String {
    let each: Vec<String> = all.iter().map(|o| list(&o.network)).collect();
    each.join("\n\n")
}

/// What a command typed for all, or for one network, does.
fn command(all: &[One], line: &str) -> Outcome {
    let mut words: Vec<&str> = line.split_whitespace().collect();
    let mut meant: Vec<usize> = (0..all.len()).collect();
    if let ["in", name, ..] = words[..] {
        meant.retain(|&i| all[i].name() == name || all[i].folder_name() == name);
        if meant.is_empty() {
            return Outcome::Say(format!("there is no network {name}"));
        }
        words.drain(..2);
    }
    let said = |text: &str| Outcome::Say(text.into());
    match words[..] {
        [] => said(""),
        ["stop"] => Outcome::Stop,
        ["join", invite] => Outcome::Join(invite.into()),
        ["list"] => {
            let each: Vec<String> = meant.iter().map(|&i| list(&all[i].network)).collect();
            Outcome::Say(each.join("\n\n"))
        }
        // These mean one network, and must not guess which.
        ["leave" | "lock" | "unlock" | "password" | "knock", ..] if meant.len() != 1 => {
            said("say which network: in NAME ...")
        }
        ["leave"] => Outcome::Leave(meant[0]),
        _ => {
            let host_only = HOST_ONLY.contains(&words[0]);
            meant.retain(|&i| !host_only || all[i].network.invite().is_some());
            if meant.is_empty() {
                return said("only the host can do that");
            }
            let several = meant.len() > 1;
            let mut answers: Vec<String> = meant
                .iter()
                .map(|&i| one_command(&all[i].network, &words))
                .collect();
            answers.dedup();
            // What one network does not know, another may.
            if several && answers.iter().any(|a| a != UNKNOWN_HERE) {
                answers.retain(|a| a != UNKNOWN_HERE);
            }
            Outcome::Say(answers.join("\n"))
        }
    }
}

const UNKNOWN_HERE: &str = "no member has a key that starts so (give at least 4 digits)";

fn one_command(network: &Network, words: &[&str]) -> String {
    let with_key = |start: &str, act: &dyn Fn(velark_lan::PublicKey)| match member(network, start)
        .or_else(|| whole_key(start))
    {
        Some(key) => {
            act(key);
            "done".to_owned()
        }
        None => UNKNOWN_HERE.to_owned(),
    };
    let done = || "done".to_owned();
    match words[..] {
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
        _ => USAGE.into(),
    }
}
