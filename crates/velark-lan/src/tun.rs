//! Network adapters of the system, with the address of the network on them.
//!
//! Making one needs the rights of an administrator. Only the /24 of the network goes to it:
//! no default route, and nothing else of the computer is changed.
use crate::{MTU, device::Device};
use std::{io, net::Ipv4Addr};

/// Run a program of the system to set up the adapter.
#[cfg(any(windows, target_os = "linux"))]
fn run(program: &std::path::Path, arguments: &[&str]) -> io::Result<()> {
    let mut command = std::process::Command::new(program);
    command.args(arguments);
    // Else a program with a window shows a terminal for a moment.
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000);
    let done = command.output()?;
    if done.status.success() {
        return Ok(());
    }
    let said = [done.stdout, done.stderr].concat();
    Err(io::Error::other(format!(
        "{} {}: {}",
        program.display(),
        arguments.join(" "),
        String::from_utf8_lossy(&said).trim()
    )))
}

#[cfg(target_os = "linux")]
mod system {
    use super::*;
    use crate::device::{BATCH, Packets};
    use std::{
        fs::File,
        io::{Read, Write},
        path::Path,
        time::Duration,
    };
    use velark_sys::tun;

    pub struct Adapter(File);

    pub fn open(address: Ipv4Addr, _: bool) -> io::Result<Adapter> {
        // The system puts in a number that is free.
        let (file, name) = tun::open("velark%d")?;
        let ip = Path::new("ip");
        let address = format!("{address}/24");
        run(
            ip,
            &["addr", "add", &address, "broadcast", "+", "dev", &name],
        )?;
        let mtu = MTU.to_string();
        run(ip, &["link", "set", "dev", &name, "mtu", &mtu, "up"])?;
        Ok(Adapter(file))
    }

    impl Device for Adapter {
        fn read(&self, into: &mut Packets) -> io::Result<()> {
            tun::wait_readable(&self.0, Duration::from_millis(100))?;
            // Longer than the MTU, so that a too long packet is seen as one and dropped.
            let mut packet = [0; 2048];
            while into.len() < BATCH {
                match (&self.0).read(&mut packet) {
                    Ok(0) => return Err(io::ErrorKind::BrokenPipe.into()),
                    Ok(n) => into.push(&packet[..n]),
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) => return Err(e),
                }
            }
            Ok(())
        }
        fn write(&self, packets: &Packets) {
            for packet in packets.iter() {
                let _ = (&self.0).write(packet);
            }
        }
    }
}

#[cfg(windows)]
mod system {
    use super::*;
    use crate::device::{BATCH, Packets};
    use std::{path::PathBuf, time::Duration};
    use velark_sys::wintun;

    pub struct Adapter(wintun::Adapter);

    pub fn open(address: Ipv4Addr, lan_games: bool) -> io::Result<Adapter> {
        // No two networks have the same /24, so no two adapters the same name.
        let [a, b, c, _] = address.octets();
        let name = format!("Velark-{a}.{b}.{c}");
        let program = std::env::current_exe()?;
        let library = program.with_file_name("wintun.dll");
        let adapter = wintun::Adapter::create(&library, &name)?;
        let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        let netsh = PathBuf::from(windows).join("System32\\netsh.exe");
        let address = address.to_string();
        let name = format!("name={name}");
        let ip = ["interface", "ipv4", "set"];
        run(
            &netsh,
            &[
                &ip[..],
                &["address", &name, "static", &address, "255.255.255.0"],
            ]
            .concat(),
        )?;
        let mtu = format!("mtu={MTU}");
        let interface = name.replacen("name", "interface", 1);
        run(
            &netsh,
            &[&ip[..], &["subinterface", &interface, &mtu, "store=active"]].concat(),
        )?;
        // Games find each other by broadcast, and Windows sends one out by the adapter
        // with the lowest metric only.
        if lan_games {
            run(
                &netsh,
                &[&ip[..], &["interface", &interface, "metric=1"]].concat(),
            )?;
        }
        Ok(Adapter(adapter))
    }

    impl Device for Adapter {
        fn read(&self, into: &mut Packets) -> io::Result<()> {
            let mut waited = false;
            while into.len() < BATCH {
                if !self.0.receive(|packet| into.push(packet))? {
                    if waited || !into.is_empty() {
                        break;
                    }
                    self.0.wait(Duration::from_millis(100));
                    waited = true;
                }
            }
            Ok(())
        }
        fn write(&self, packets: &Packets) {
            for packet in packets.iter() {
                let _ = self.0.send(packet);
            }
        }
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod system {
    use super::*;
    use crate::device::Packets;

    pub struct Adapter(std::convert::Infallible);

    pub fn open(_: Ipv4Addr, _: bool) -> io::Result<Adapter> {
        let _ = MTU;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "there are no adapters for this system yet, only for Linux and Windows",
        ))
    }
    impl Device for Adapter {
        fn read(&self, _: &mut Packets) -> io::Result<()> {
            match self.0 {}
        }
        fn write(&self, _: &Packets) {
            match self.0 {}
        }
    }
}

pub use system::Adapter;

/// Make an adapter for one network and give it `address`.
///
/// `lan_games`, "LAN games find each other", matters on Windows only: broadcasts of
/// programs that do not choose an adapter then go into the network, and no longer to the
/// physical LAN. See [`crate::lan_games`] for what the user chose.
pub fn open(address: Ipv4Addr, lan_games: bool) -> io::Result<Adapter> {
    system::open(address, lan_games)
}
