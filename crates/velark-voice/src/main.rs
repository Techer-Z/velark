//! Talk to each other from two or more computers, over velark-kit.
#![forbid(unsafe_code)]

mod chat;
mod device;
mod drift;
mod echo;
mod fft;
mod process;
#[cfg(test)]
mod simulation;
mod sound;
mod suppress;

use chat::{Failure, Say, Visit, Voices, good_name, join, listen, serve};
use std::{
    net::{IpAddr, SocketAddr, UdpSocket},
    path::Path,
    sync::Arc,
};
use tokio::sync::mpsc;
use velark_kit::{Node, PublicKey, key_from_text, key_to_text, stored_identity};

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

In the room, a line is chat. /mute turns your microphone off and on, /who lists who is
there, /quit leaves.

The key of the room is kept in the file velark-voice.key of the folder you start it in, so
the others can use the same line again. Whoever has that file can pose as your room.
Whoever knows the address and the key may enter. The computer with the room can hear
everything. Over the internet, its router has to forward the UDP port to it.";

const KEY_FILE: &str = "velark-voice.key";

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
    let visit = Visit {
        raw: wanted.raw,
        ..visit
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
        if at + 1 == args.len() {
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
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let print: Say = Arc::new(|line| println!("{line}"));
    match args[..] {
        ["host", name] | ["host", name, _] => {
            let name = named(name)?;
            let port: u16 = args.get(2).map_or(Ok(7000), |p| p.parse())?;
            let (node, key) = open_room(([0, 0, 0, 0], port).into(), KEY_FILE).await?;
            let addr = ([127, 0, 0, 1], node.local_addr().port()).into();
            // The client says who comes and goes.
            let room = tokio::spawn(serve(node, Arc::new(|_| {})));
            let raw = false;
            let visit = Visit {
                addr,
                key,
                name,
                raw,
            };
            let done = talk(visit, &devices, print).await;
            room.abort();
            done
        }
        ["join", addr, key, name] => {
            let key = key_from_text(key).ok_or("a key is 64 hex digits")?;
            let (addr, name) = (addr.parse()?, named(name)?);
            let raw = false;
            let visit = Visit {
                addr,
                key,
                name,
                raw,
            };
            talk(visit, &devices, print).await
        }
        ["serve"] | ["serve", _] | ["serve", _, _] => {
            let addr = args.get(1).copied().unwrap_or("0.0.0.0:7000").parse()?;
            let file = args.get(2).copied().unwrap_or(KEY_FILE);
            let (node, _) = open_room(addr, file).await?;
            serve(node, print).await
        }
        ["devices"] => {
            let [microphones, speakers] = device::names()?;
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
        assert!(take_devices(&mut args("host ann --mic")).is_err());
    }
}
