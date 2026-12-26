//! `velark-probe`: measures Velark between two real devices. See the README.
#![forbid(unsafe_code)]

mod measure;
mod proto;
mod report;
mod run;
mod serve;

use std::{
    collections::HashSet,
    error::Error,
    fs,
    io::{self, ErrorKind, Write},
    net::{SocketAddr, ToSocketAddrs},
    path::Path,
    process::ExitCode,
};
use velark_native::{Identity, PublicKey};

const USAGE: &str = "usage:
  velark-probe key [--identity FILE]
      print this client's public key
  velark-probe serve [ADDRESS] --allow KEY [--allow KEY] [--identity FILE]
      print the server's public key and serve these clients, by default on [::]:7370
  velark-probe run ADDRESS KEY [--seconds N] [--bulk N] [--csv] [--identity FILE]
      measure for N seconds (default 30), then transfer in bulk for N seconds
      each way (default 5, 0 skips it)";

const CLIENT_KEY: &str = "velark-probe-client.key";
const SERVER_KEY: &str = "velark-probe-server.key";
const PORT: u16 = 7370;

#[derive(Debug, PartialEq)]
enum Command {
    Key {
        file: String,
    },
    Serve {
        address: Option<String>,
        allow: Vec<PublicKey>,
        file: String,
    },
    Run {
        address: String,
        key: PublicKey,
        seconds: u16,
        bulk: u16,
        csv: bool,
        file: String,
    },
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
/// Exactly 64 hex digits.
fn unhex(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}
fn key(text: &str) -> Result<PublicKey, String> {
    unhex(text).ok_or_else(|| "a key is 64 hex digits".into())
}

fn parse(args: &[String]) -> Result<Command, String> {
    let (name, rest) = args.split_first().ok_or("which command?")?;
    let (mut plain, mut allow, mut file) = (vec![], vec![], None);
    let (mut seconds, mut bulk, mut csv) = (30, 5, false);
    let mut rest = rest.iter();
    while let Some(arg) = rest.next() {
        let mut value = || rest.next().ok_or(format!("{arg} needs a value"));
        let number = |text: &String, least: u16, most: u16| match text.parse() {
            Ok(n) if (least..=most).contains(&n) => Ok(n),
            _ => Err(format!("{arg} takes {least} to {most}")),
        };
        match (name.as_str(), arg.as_str()) {
            (_, "--identity") => file = Some(value()?.clone()),
            ("serve", "--allow") => allow.push(key(value()?)?),
            ("run", "--seconds") => seconds = number(value()?, 1, proto::MAX_SECONDS)?,
            ("run", "--bulk") => {
                bulk = number(value()?, 0, (proto::MAX_BULK_MS / 1000) as u16)?;
            }
            ("run", "--csv") => csv = true,
            (_, other) if other.starts_with('-') => return Err(format!("unknown: {other}")),
            _ => plain.push(arg.clone()),
        }
    }
    let file = |usual: &str| file.unwrap_or_else(|| usual.into());
    match (name.as_str(), plain.as_slice()) {
        ("key", []) => Ok(Command::Key {
            file: file(CLIENT_KEY),
        }),
        ("serve", [] | [_]) if allow.is_empty() => {
            Err("serve needs --allow with the client's key".into())
        }
        ("serve", [] | [_]) => Ok(Command::Serve {
            address: plain.first().cloned(),
            allow,
            file: file(SERVER_KEY),
        }),
        ("run", [address, server]) => Ok(Command::Run {
            address: address.clone(),
            key: key(server)?,
            seconds,
            bulk,
            csv,
            file: file(CLIENT_KEY),
        }),
        _ => Err("wrong command or number of arguments".into()),
    }
}

/// The identity stored in `path`, made and stored if there is none yet.
fn identity(path: &Path) -> Result<Identity, Box<dyn Error>> {
    match fs::read_to_string(path) {
        Ok(text) => {
            let private = unhex(text.trim()).ok_or("the key file is damaged")?;
            Ok(Identity::from_private(private))
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let identity = Identity::generate()?;
            let mut options = fs::OpenOptions::new();
            options.write(true).create_new(true);
            // The private key is for its owner only.
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            writeln!(options.open(path)?, "{}", hex(identity.private()))?;
            Ok(identity)
        }
        Err(e) => Err(e.into()),
    }
}

fn resolve(address: &str) -> io::Result<SocketAddr> {
    let found = address.to_socket_addrs()?.next();
    found.ok_or_else(|| io::Error::new(ErrorKind::NotFound, "no such address"))
}

async fn serve(
    address: Option<String>,
    identity: Identity,
    allow: HashSet<PublicKey>,
) -> Result<(), Box<dyn Error>> {
    let public = hex(&identity.public());
    let server = match address {
        Some(a) => serve::Server::bind(resolve(&a)?, identity, allow).await?,
        None => {
            // Takes both families. A system without IPv6 gets IPv4 alone.
            let both = SocketAddr::from(([0; 8], PORT));
            match serve::Server::bind(both, identity.clone(), allow.clone()).await {
                Ok(server) => server,
                Err(_) => {
                    let v4 = SocketAddr::from(([0; 4], PORT));
                    serve::Server::bind(v4, identity, allow).await?
                }
            }
        }
    };
    let (at, echo_port) = server.addresses()?;
    println!("server key: {public}");
    println!("listening on {at}");
    println!("plain UDP echo on port {echo_port}");
    Ok(server.run().await?)
}

async fn execute(command: Command) -> Result<bool, Box<dyn Error>> {
    match command {
        Command::Key { file } => println!("{}", hex(&identity(file.as_ref())?.public())),
        Command::Serve {
            address,
            allow,
            file,
        } => {
            let identity = identity(file.as_ref())?;
            serve(address, identity, allow.into_iter().collect()).await?;
        }
        Command::Run {
            address,
            key,
            seconds,
            bulk,
            csv,
            file,
        } => {
            let identity = identity(file.as_ref())?;
            eprintln!("client key: {}", hex(&identity.public()));
            let options = run::Options {
                server: resolve(&address)?,
                key,
                identity,
                seconds,
                bulk_seconds: bulk,
            };
            let results = run::run(options).await.map_err(|e| {
                format!(
                    "cannot connect: {e}. Check the address, the server's key, that the \
                     server allows the client key above, and that UDP gets through."
                )
            })?;
            if csv {
                print!("{}", results.csv());
                eprintln!("{}", results.notes_text());
            } else {
                print!("{}", results.text());
            }
            return Ok(results.failed.is_none());
        }
    }
    Ok(true)
}

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let command = match parse(&args) {
        Ok(command) => command,
        Err(why) => {
            eprintln!("{why}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let done = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(Box::from)
        .and_then(|runtime| runtime.block_on(execute(command)));
    match done {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(line: &str) -> Result<Command, String> {
        let args: Vec<_> = line.split_whitespace().map(String::from).collect();
        parse(&args)
    }

    #[test]
    fn arguments() {
        let k = "0f".repeat(32);
        let run = parsed(&format!("run host:1 {k} --seconds 5 --csv --bulk 0"));
        assert_eq!(
            run,
            Ok(Command::Run {
                address: "host:1".into(),
                key: [15; 32],
                seconds: 5,
                bulk: 0,
                csv: true,
                file: CLIENT_KEY.into(),
            })
        );
        assert!(parsed(&format!("serve --allow {k}")).is_ok());
        for wrong in [
            "",
            "serve",
            "serve --allow",
            "serve --allow 12",
            "run host:1",
            &format!("run host:1 {k} --seconds 0"),
            &format!("run host:1 {k} --seconds 601"),
            &format!("run host:1 {k} --bulk 31"),
            &format!("run host:1 {k} --unknown"),
            "key extra",
        ] {
            assert!(parsed(wrong).is_err(), "{wrong}");
        }
        assert_eq!(unhex(&"+f".repeat(32)), None);
        assert_eq!(unhex(&"é".repeat(32)), None);
    }
}
