//! Talk to each other from two or more computers, over velark-kit.
#![forbid(unsafe_code)]

mod chat;
mod conceal;
mod device;
mod drift;
mod echo;
mod fft;
mod invite;
mod level;
mod nearby;
mod process;
mod reach;
#[cfg(test)]
mod simulation;
mod sound;
mod suppress;

use chat::{Failure, Say, Visit, Voices, good_name, join, listen, serve};
use invite::Invite;
use std::{
    future::Future, net::SocketAddr, path::Path, pin::pin, process::ExitCode, sync::Arc,
    time::Duration,
};
use tokio::{net::UdpSocket, sync::mpsc, task::JoinHandle};
use velark_kit::{Node, PublicKey, key_from_text, key_to_text, stored_identity};
use velark_portmap::{Error, Event, Mapping};

const HELP: &str = "\
Talk to each other. Echo cancelling and noise suppression are new: if in doubt, wear
headphones.

  velark-voice host <name> [port]        start a room and talk in it. Prints an invite
                                         to send to the others
  velark-voice join <invite> <name>      enter the room of an invite
  velark-voice join <room> <name>        enter a room in your network, by its name or code
  velark-voice find                      list the rooms in your network
  velark-voice join <addr> <key> <name>  enter a room by its address and key
  velark-voice serve [addr] [key-file]   only the room, by default on 0.0.0.0:7000
  velark-voice devices                   list microphones and speakers

It uses the usual devices of your computer. To choose others, add a part of their name:
--mic headset --speakers \"line out\"
--raw sends the microphone as it is: no echo cancelling, no noise suppression, and silence
is sent too.

With --internet, host and serve ask your router to forward the port, print a second invite
for friends elsewhere, and remove the forward when you leave.

With --nearby, host and serve answer `find` in the local network, so nobody has to send
anything. EVERYBODY in that network can then see your room and enter it: use it at home, not
in a cafe. Without it, only who has your invite learns of the room.

In the room, a line is chat. /mute turns your microphone off and on, /who lists who is
there, /quit leaves.

The key of the room is kept in the file velark-voice.key of the folder you start it in, so
the others can use the same line again. Whoever has that file can pose as your room.
Whoever has an invite, or knows the address and the key, may enter. The computer with the room can hear
everything. Over the internet, its router has to forward the UDP port to it, by --internet
or by hand.";

const KEY_FILE: &str = "velark-voice.key";
/// The keys of rooms entered by name.
const KNOWN_FILE: &str = "velark-voice.known";
/// How long `find` and `join <room>` wait for answers.
const SEARCH: Duration = Duration::from_millis(1500);
/// How long the router keeps the port if we crash. Renewed while we run.
const LEASE: Duration = Duration::from_secs(20 * 60);

/// What to send to the others, for a room at these addresses.
fn invite_line(whom: &str, addrs: Vec<SocketAddr>, key: &PublicKey) -> String {
    let invite = Invite { addrs, key: *key };
    format!(
        "{whom}, send this, with their own name at the end:\n\n  velark-voice join {} <name>\n",
        invite.to_text()
    )
}

/// `own` come first, for friends who are at home with us.
fn internet_line(own: &[SocketAddr], at: SocketAddr, key: &PublicKey) -> String {
    let mut addrs = own.to_vec();
    addrs.truncate(invite::MOST - 1);
    addrs.push(at);
    invite_line("To friends anywhere", addrs, key)
}

/// Why the router would not do it, and what the user can do.
fn why_not(error: &Error, port: u16) -> String {
    let advice = match error {
        Error::NotPublic(_) => {
            "Your provider or a second router stands in between. Ask the provider for a public \
             address, forward the port on both routers, or let a friend host the room."
        }
        Error::NoRouter => {
            "Turn on UPnP, NAT-PMP or PCP in the router's settings, or forward the port there \
             by hand."
        }
        Error::OnlyPermanent => {
            "That would stay open after a crash, so nothing was changed. Forward the port in \
             the router's settings by hand."
        }
        _ => "Forward the port in the router's settings by hand.",
    };
    format!(
        "* not reachable from the internet: {error}.\n  {advice}\n  The port is UDP {port}. \
         The room works in your own network."
    )
}

/// Run `work` with `port` forwarded on the router. The forward goes when `work` ends or on
/// Ctrl+C. If it cannot be made, `work` runs without it.
async fn with_internet(
    port: u16,
    own: &[SocketAddr],
    key: PublicKey,
    say: Say,
    work: impl Future<Output = Result<(), Failure>>,
) -> Result<(), Failure> {
    let mut stop = pin!(tokio::signal::ctrl_c());
    say("* asking your router to forward the port ...".into());
    let mut opening = pin!(velark_portmap::open(port, port, LEASE));
    let opened = tokio::select! {
        opened = &mut opening => opened,
        // Let it finish, so that what it makes can be removed.
        _ = &mut stop => return match opening.await {
            Ok(mapping) => removed(mapping, &say).await,
            Err(_) => Ok(()),
        },
    };
    let mut mapping = match opened {
        Ok(mapping) => mapping,
        Err(e) => {
            say(why_not(&e, port));
            // Having listened for Ctrl+C once, it no longer ends the program by itself.
            return tokio::select! {
                done = work => done,
                _ = &mut stop => Ok(()),
            };
        }
    };
    say(format!(
        "* your router forwards UDP port {} to this computer, by {}",
        mapping.external().port(),
        mapping.protocol()
    ));
    say(internet_line(own, mapping.external(), &key));
    say("Whoever has that invite can enter. /quit or Ctrl+C closes the port again.".into());
    let mut work = pin!(work);
    let done = loop {
        tokio::select! {
            done = &mut work => break done,
            _ = &mut stop => break Ok(()),
            Some(event) = mapping.next_event() => match event {
                Event::Changed(at) | Event::Recovered(at) => say(internet_line(own, at, &key)),
                Event::Failed(e) => say(format!(
                    "* the router did not renew the port: {e}. Trying again."
                )),
            },
        }
    };
    removed(mapping, &say).await?;
    done
}

async fn removed(mapping: Mapping, say: &Say) -> Result<(), Failure> {
    match mapping.close().await {
        Ok(()) => say("* the port on your router is closed again".into()),
        Err(e) => say(format!(
            "* could not close the port on your router: {e}. It closes by itself in {} \
             minutes at most.",
            LEASE.as_secs() / 60
        )),
    }
    Ok(())
}

/// Takes `--internet` or `--nearby` out of the arguments. They only go with a room of our
/// own.
fn take_flag(args: &mut Vec<String>, flag: &str) -> Result<bool, Failure> {
    let before = args.len();
    args.retain(|a| a != flag);
    let wanted = args.len() < before;
    if wanted && !matches!(args.first().map(String::as_str), Some("host" | "serve")) {
        return Err(format!("{flag} goes with host or serve").into());
    }
    Ok(wanted)
}

/// A room, its key and where others may find it.
async fn open_room(
    addr: SocketAddr,
    key_file: &str,
) -> Result<(Node, PublicKey, Vec<SocketAddr>), Failure> {
    let identity = stored_identity(Path::new(key_file)).map_err(|e| format!("{key_file}: {e}"))?;
    let key = identity.public();
    let node = listen(addr, identity).await?;
    let port = node.local_addr().port();
    let ips = match addr.ip() {
        ip if ip.is_unspecified() => reach::own_addresses(ip.is_ipv6()),
        ip => vec![ip],
    };
    let own: Vec<_> = ips.iter().map(|&ip| SocketAddr::new(ip, port)).collect();
    if own.is_empty() {
        println!("This computer seems to be in no network. The others would type:\n");
        println!(
            "  velark-voice join <address>:{port} {} <name>\n",
            key_to_text(&key)
        );
    } else {
        println!(
            "{}",
            invite_line("To friends in your network", own.clone(), &key)
        );
    }
    Ok((node, key, own))
}

/// Answer `find` until the task is aborted. The room works without, so failing only warns.
async fn show_nearby(port: u16, key: PublicKey, name: &str) -> Option<JoinHandle<()>> {
    match UdpSocket::bind(("0.0.0.0", nearby::PORT)).await {
        Ok(socket) => {
            println!(
                "* everybody in this network can find the room as {name} and enter it. Its \
                 code is {}\n",
                nearby::code(&key)
            );
            let task = nearby::answer(socket, port, key, name.to_owned());
            Some(tokio::spawn(task))
        }
        Err(e) => {
            println!(
                "* `find` will not show this room: {e}. Is another room open on this computer?"
            );
            None
        }
    }
}

async fn rooms_nearby() -> Result<Vec<nearby::Room>, Failure> {
    let socket = UdpSocket::bind("0.0.0.0:0").await?;
    socket.set_broadcast(true)?;
    let targets = nearby::broadcast_targets(&reach::own_addresses(false));
    Ok(nearby::find(&socket, &targets, SEARCH).await?)
}

fn list(rooms: &[nearby::Room]) {
    if rooms.is_empty() {
        println!("No room answered. Its host has to start with --nearby.");
        return;
    }
    println!("rooms in your network, anybody there can make one up:\n");
    for room in rooms {
        let code = nearby::code(&room.key);
        println!("  {}   code {code}   at {}", room.name, room.addrs[0]);
    }
    println!("\nTo enter one: velark-voice join <room> <your name>");
}

/// Ask before the microphone goes to somebody who only claims to be the host.
fn confirmed() -> Result<bool, Failure> {
    println!(
        "You have not been in this room before, and anybody in your network can use its name.\n\
         Does your host see the same code? Type yes to enter:"
    );
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    Ok(matches!(answer.trim().to_lowercase().as_str(), "yes" | "y"))
}

/// Enter the room of this name or code, and remember its key once it has proven it.
async fn join_nearby(wanted: &str, name: &str, devices: &Devices, say: Say) -> Result<(), Failure> {
    let known_file = Path::new(KNOWN_FILE);
    let known = nearby::recall(known_file).map_err(|e| format!("{KNOWN_FILE}: {e}"))?;
    let rooms = rooms_nearby().await?;
    let room = nearby::choose(&rooms, wanted, &known)?;
    println!("* found {}, code {}", room.name, nearby::code(&room.key));
    if !nearby::vouched(room, wanted, &known) && !confirmed()? {
        return Err("not joined".into());
    }
    let visit = Visit {
        addrs: &room.addrs,
        key: room.key,
        name,
        raw: devices.raw,
    };
    let entered = || {
        if let Err(e) = nearby::remember(known_file, &room.name, &room.key) {
            println!("* could not remember the key of this room: {e}");
        }
    };
    talk(visit, devices, say, entered).await
}

/// Parts of the names of the devices to use, or nothing for the usual ones.
struct Devices {
    mic: Option<String>,
    speakers: Option<String>,
    raw: bool,
}

/// Join with the devices of this computer. Works without either of them. `entered` is called
/// once we are in.
async fn talk(
    visit: Visit<'_>,
    wanted: &Devices,
    say: Say,
    entered: impl FnOnce(),
) -> Result<(), Failure> {
    let voices = Voices::default();
    let (typed, lines) = mpsc::channel(8);
    // Reading blocks, so it gets a thread of its own.
    std::thread::spawn(move || {
        for line in std::io::stdin().lines() {
            if line.map_or(true, |line| typed.blocking_send(line).is_err()) {
                break;
            }
        }
    });
    let mut open = vec![];
    let ready = || {
        entered();
        match device::play(voices.clone(), wanted.speakers.as_deref()) {
            Ok(stream) => open.push(stream),
            Err(e) => println!("* no speakers, you will hear nothing: {e}"),
        }
        let (frames, mic) = mpsc::channel(8);
        match device::record(frames, wanted.mic.as_deref()) {
            Ok(stream) => {
                open.push(stream);
                println!("* your microphone is on, /mute turns it off");
                Some(mic)
            }
            Err(e) => {
                println!("* no microphone, you can only listen and type: {e}");
                None
            }
        }
    };
    join(visit, voices.clone(), ready, lines, say).await
}

fn named(name: &str) -> Result<&str, Failure> {
    let bad = || "a name is 1 to 32 bytes without spaces".into();
    good_name(name).then_some(name).ok_or_else(bad)
}

/// Takes `--mic` and `--speakers` with their values out of the arguments.
fn take_devices(args: &mut Vec<String>) -> Result<Devices, Failure> {
    let raw = args.iter().any(|a| a == "--raw");
    args.retain(|a| a != "--raw");
    let mut take = |option: &str| {
        let Some(at) = args.iter().position(|a| a == option) else {
            return Ok(None);
        };
        let value = args.get(at + 1);
        if value.is_none_or(|v| v.is_empty() || v.starts_with("--")) {
            return Err(format!("{option} needs a part of the name, see `devices`"));
        }
        args.remove(at);
        Ok(Some(args.remove(at)))
    };
    Ok(Devices {
        mic: take("--mic")?,
        speakers: take("--speakers")?,
        raw,
    })
}

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            // Not the debug form that returning it would print.
            eprintln!("velark-voice: {e}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), Failure> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let devices = take_devices(&mut args)?;
    let internet = take_flag(&mut args, "--internet")?;
    let nearby = take_flag(&mut args, "--nearby")?;
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let print: Say = Arc::new(|line| println!("{line}"));
    match args[..] {
        ["host", name] | ["host", name, _] => {
            let name = named(name)?;
            let port: u16 = args.get(2).map_or(Ok(7000), |p| p.parse())?;
            let (node, key, own) = open_room(([0, 0, 0, 0], port).into(), KEY_FILE).await?;
            let port = node.local_addr().port();
            let shown = match nearby {
                true => show_nearby(port, key, name).await,
                false => None,
            };
            let addr = ([127, 0, 0, 1], port).into();
            // The client says who comes and goes.
            let room = tokio::spawn(serve(node, Arc::new(|_| {})));
            let visit = Visit {
                addrs: &[addr],
                key,
                name,
                raw: devices.raw,
            };
            let work = talk(visit, &devices, print.clone(), || {});
            let done = if internet {
                with_internet(port, &own, key, print, work).await
            } else {
                work.await
            };
            room.abort();
            if let Some(task) = shown {
                task.abort();
            }
            done
        }
        ["join", addr, key, name] => {
            let key = key_from_text(key).ok_or("a key is 64 hex digits")?;
            let (addr, name) = (addr.parse()?, named(name)?);
            let visit = Visit {
                addrs: &[addr],
                key,
                name,
                raw: devices.raw,
            };
            talk(visit, &devices, print, || {}).await
        }
        ["join", invite, name] if invite::looks_like_one(invite) => {
            let invite = Invite::from_text(invite)?;
            let name = named(name)?;
            let visit = Visit {
                addrs: &invite.addrs,
                key: invite.key,
                name,
                raw: devices.raw,
            };
            talk(visit, &devices, print, || {}).await
        }
        ["join", addr, _] if addr.parse::<SocketAddr>().is_ok() => {
            Err("an address needs the key of its room too. Paste the whole invite instead".into())
        }
        ["join", room, name] => join_nearby(room, named(name)?, &devices, print).await,
        ["find"] => {
            list(&rooms_nearby().await?);
            Ok(())
        }
        ["serve"] | ["serve", _] | ["serve", _, _] => {
            let addr: SocketAddr = args.get(1).copied().unwrap_or("0.0.0.0:7000").parse()?;
            let file = args.get(2).copied().unwrap_or(KEY_FILE);
            if (internet || nearby) && addr.ip().is_loopback() {
                return Err("--internet and --nearby need an address that others can reach".into());
            }
            let (node, key, own) = open_room(addr, file).await?;
            let port = node.local_addr().port();
            // Not the name of the computer, which often is that of its owner. Part of the
            // code keeps two such rooms apart.
            let called = format!("room-{}", &nearby::code(&key)[..4]);
            let shown = match nearby {
                true => show_nearby(port, key, &called).await,
                false => None,
            };
            let work = serve(node, print.clone());
            let done = if internet {
                with_internet(port, &own, key, print, work).await
            } else {
                work.await
            };
            if let Some(task) = shown {
                task.abort();
            }
            done
        }
        ["devices"] => {
            let [microphones, speakers] = device::names();
            println!("microphones, the usual one first:");
            microphones.iter().for_each(|name| println!("  {name}"));
            println!("speakers, the usual one first:");
            speakers.iter().for_each(|name| println!("  {name}"));
            Ok(())
        }
        _ => {
            println!("{HELP}");
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn devices_can_be_named_anywhere() {
        let args = |line: &str| line.split(' ').map(str::to_owned).collect::<Vec<_>>();
        let mut line = args("--mic usb host ann --speakers hdmi 7001");
        let devices = take_devices(&mut line).unwrap();
        assert_eq!(devices.mic.as_deref(), Some("usb"));
        assert_eq!(devices.speakers.as_deref(), Some("hdmi"));
        assert_eq!(line, ["host", "ann", "7001"]);
        assert!(!devices.raw);
        assert!(take_devices(&mut args("host ann --raw")).unwrap().raw);
        for wrong in [
            "host ann --mic",
            "host ann --mic --speakers usb",
            "host ann --mic ",
        ] {
            assert!(take_devices(&mut args(wrong)).is_err(), "{wrong}");
        }
    }

    #[test]
    fn some_options_are_only_for_a_room_of_our_own() {
        let args = |line: &str| line.split(' ').map(str::to_owned).collect::<Vec<_>>();
        let mut line = args("host ann --internet 7001");
        assert!(take_flag(&mut line, "--internet").unwrap());
        assert_eq!(line, ["host", "ann", "7001"]);
        assert!(!take_flag(&mut args("serve"), "--internet").unwrap());
        assert!(take_flag(&mut args("join a b c --internet"), "--internet").is_err());
        assert!(take_flag(&mut args("find --nearby"), "--nearby").is_err());
    }

    #[test]
    fn the_internet_invite_has_the_home_address_too() {
        let own = [1, 2, 3, 4].map(|n| SocketAddr::from(([192, 168, 0, n], 7000)));
        let public = "203.0.113.5:7000".parse().unwrap();
        let line = internet_line(&own, public, &[9; 32]);
        let word = line.split_whitespace().find(|w| invite::looks_like_one(w));
        let invite = Invite::from_text(word.unwrap()).unwrap();
        assert_eq!(invite.addrs, [own[0], own[1], own[2], public]);
    }

    #[test]
    fn a_failure_says_what_to_do() {
        let carrier = why_not(&Error::NotPublic([100, 64, 0, 1].into()), 7000);
        assert!(carrier.contains("provider") && carrier.contains("100.64.0.1"));
        assert!(why_not(&Error::NoRouter, 7000).contains("Turn on UPnP"));
        assert!(why_not(&Error::Conflict, 7000).contains("UDP 7000"));
    }
}
