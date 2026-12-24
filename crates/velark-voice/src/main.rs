//! Talk to each other from two or more computers, over velark-kit.
#![forbid(unsafe_code)]

mod chat;
mod conceal;
mod device;
mod drift;
mod echo;
mod fft;
mod level;
mod process;
#[cfg(test)]
mod simulation;
mod sound;
mod suppress;

use chat::{Failure, Say, Visit, Voices, good_name, join, listen, serve};
use std::{
    future::Future,
    net::{IpAddr, SocketAddr, UdpSocket},
    path::Path,
    pin::pin,
    sync::Arc,
    time::Duration,
};
use tokio::sync::mpsc;
use velark_kit::{Node, PublicKey, key_from_text, key_to_text, stored_identity};
use velark_portmap::{Error, Event, Mapping};

const HELP: &str = "\
Talk to each other. Echo cancelling and noise suppression are new: if in doubt, wear
headphones.

  velark-voice host <name> [port]        start a room and talk in it. Prints what the
                                         others have to type
  velark-voice join <addr> <key> <name>  enter somebody's room
  velark-voice serve [addr] [key-file]   only the room, by default on 0.0.0.0:7000
  velark-voice devices                   list microphones and speakers

It uses the usual devices of your computer. To choose others, add a part of their name:
--mic headset --speakers \"line out\"
--raw sends the microphone as it is: no echo cancelling, no noise suppression, and silence
is sent too.

With --internet, host and serve ask your router to forward the port, print a second line
for friends elsewhere, and remove the forward when you leave.

In the room, a line is chat. /mute turns your microphone off and on, /who lists who is
there, /quit leaves.

The key of the room is kept in the file velark-voice.key of the folder you start it in, so
the others can use the same line again. Whoever has that file can pose as your room.
Whoever knows the address and the key may enter. The computer with the room can hear
everything. Over the internet, its router has to forward the UDP port to it, by --internet
or by hand.";

const KEY_FILE: &str = "velark-voice.key";
/// How long the router keeps the port if we crash. Renewed while we run.
const LEASE: Duration = Duration::from_secs(20 * 60);

fn internet_line(at: SocketAddr, key: &PublicKey) -> String {
    format!(
        "Friends elsewhere type:\n\n  velark-voice join {at} {} <name>\n",
        key_to_text(key)
    )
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
    say(internet_line(mapping.external(), &key));
    say("Whoever has that line can enter. /quit or Ctrl+C closes the port again.".into());
    let mut work = pin!(work);
    let done = loop {
        tokio::select! {
            done = &mut work => break done,
            _ = &mut stop => break Ok(()),
            Some(event) = mapping.next_event() => match event {
                Event::Changed(at) | Event::Recovered(at) => say(internet_line(at, &key)),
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

/// Takes `--internet` out of the arguments. It only goes with a room of our own.
fn take_internet(args: &mut Vec<String>) -> Result<bool, Failure> {
    let before = args.len();
    args.retain(|a| a != "--internet");
    let wanted = args.len() < before;
    if wanted && !matches!(args.first().map(String::as_str), Some("host" | "serve")) {
        return Err("--internet goes with host or serve".into());
    }
    Ok(wanted)
}

/// The address of this computer in its own network. Sends nothing.
fn own_address() -> Option<IpAddr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    // An address for documentation, only to see which way packets would leave.
    socket.connect("192.0.2.1:9").ok()?;
    let ip = socket.local_addr().ok()?.ip();
    (!ip.is_unspecified()).then_some(ip)
}

async fn open_room(addr: SocketAddr, key_file: &str) -> Result<(Node, PublicKey), Failure> {
    let identity = stored_identity(Path::new(key_file)).map_err(|e| format!("{key_file}: {e}"))?;
    let key = identity.public();
    let node = listen(addr, identity).await?;
    let port = node.local_addr().port();
    let ip = match addr.ip() {
        ip if ip.is_unspecified() => own_address(),
        ip => Some(ip),
    };
    let place = ip.map_or(format!("<address>:{port}"), |ip| {
        SocketAddr::new(ip, port).to_string()
    });
    println!("The others in your network type:\n");
    println!("  velark-voice join {place} {} <name>\n", key_to_text(&key));
    Ok((node, key))
}

/// Parts of the names of the devices to use, or nothing for the usual ones.
struct Devices {
    mic: Option<String>,
    speakers: Option<String>,
    raw: bool,
}

/// Join with the devices of this computer. Works without either of them.
async fn talk(visit: Visit<'_>, wanted: &Devices, say: Say) -> Result<(), Failure> {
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
async fn main() -> Result<(), Failure> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let devices = take_devices(&mut args)?;
    let internet = take_internet(&mut args)?;
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let print: Say = Arc::new(|line| println!("{line}"));
    match args[..] {
        ["host", name] | ["host", name, _] => {
            let name = named(name)?;
            let port: u16 = args.get(2).map_or(Ok(7000), |p| p.parse())?;
            let (node, key) = open_room(([0, 0, 0, 0], port).into(), KEY_FILE).await?;
            let port = node.local_addr().port();
            let addr = ([127, 0, 0, 1], port).into();
            // The client says who comes and goes.
            let room = tokio::spawn(serve(node, Arc::new(|_| {})));
            let visit = Visit {
                addr,
                key,
                name,
                raw: devices.raw,
            };
            let work = talk(visit, &devices, print.clone());
            let done = if internet {
                with_internet(port, key, print, work).await
            } else {
                work.await
            };
            room.abort();
            done
        }
        ["join", addr, key, name] => {
            let key = key_from_text(key).ok_or("a key is 64 hex digits")?;
            let (addr, name) = (addr.parse()?, named(name)?);
            let visit = Visit {
                addr,
                key,
                name,
                raw: devices.raw,
            };
            talk(visit, &devices, print).await
        }
        ["serve"] | ["serve", _] | ["serve", _, _] => {
            let addr: SocketAddr = args.get(1).copied().unwrap_or("0.0.0.0:7000").parse()?;
            let file = args.get(2).copied().unwrap_or(KEY_FILE);
            if internet && addr.ip().is_loopback() {
                return Err("--internet needs an address that others can reach".into());
            }
            let (node, key) = open_room(addr, file).await?;
            let port = node.local_addr().port();
            let work = serve(node, print.clone());
            if internet {
                with_internet(port, key, print, work).await
            } else {
                work.await
            }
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
    fn the_internet_is_only_for_a_room_of_our_own() {
        let args = |line: &str| line.split(' ').map(str::to_owned).collect::<Vec<_>>();
        let mut line = args("host ann --internet 7001");
        assert!(take_internet(&mut line).unwrap());
        assert_eq!(line, ["host", "ann", "7001"]);
        assert!(!take_internet(&mut args("serve")).unwrap());
        assert!(take_internet(&mut args("join a b c --internet")).is_err());
    }

    #[test]
    fn a_failure_says_what_to_do() {
        let carrier = why_not(&Error::NotPublic([100, 64, 0, 1].into()), 7000);
        assert!(carrier.contains("provider") && carrier.contains("100.64.0.1"));
        assert!(why_not(&Error::NoRouter, 7000).contains("Turn on UPnP"));
        assert!(why_not(&Error::Conflict, 7000).contains("UDP 7000"));
    }
}
