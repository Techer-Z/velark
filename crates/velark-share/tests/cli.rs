//! The program itself: a host and a friend as two processes, on loopback, with a service
//! here in the test.
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream, UdpSocket},
    path::Path,
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::Duration,
};

/// A running program, its lines as they come, and its keyboard.
struct Program {
    child: Child,
    keyboard: ChildStdin,
    lines: Receiver<String>,
}
impl Program {
    fn start(args: &[&str]) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_velark-share"))
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let (sender, lines) = mpsc::channel();
        let out: [Box<dyn Read + Send>; 2] = [
            Box::new(child.stdout.take().unwrap()),
            Box::new(child.stderr.take().unwrap()),
        ];
        for out in out {
            let sender = sender.clone();
            thread::spawn(move || {
                for line in BufReader::new(out).lines() {
                    let _ = sender.send(line.unwrap());
                }
            });
        }
        let keyboard = child.stdin.take().unwrap();
        Self {
            child,
            keyboard,
            lines,
        }
    }
    /// The next line that has this in it.
    fn line(&self, with: &str) -> String {
        loop {
            let line = self.lines.recv_timeout(Duration::from_secs(20));
            let line = line.unwrap_or_else(|_| panic!("no line with {with:?}"));
            if line.contains(with) {
                return line;
            }
        }
    }
    fn say(&mut self, what: &str) {
        writeln!(self.keyboard, "{what}").unwrap();
    }
    /// Wait for the end and whether it was a good one.
    fn end(&mut self) -> bool {
        for _ in 0..2000 {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status.success();
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("it did not end");
    }
}
impl Drop for Program {
    fn drop(&mut self) {
        // Only if a test failed.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn host(folder: &Path, service: u16, more: &[&str]) -> Program {
    let service = service.to_string();
    let folder = folder.to_str().unwrap();
    let mut args = vec![
        "host", "--tcp", &service, "--udp", &service, "--folder", folder,
    ];
    args.extend(more);
    Program::start(&args)
}

fn invite_of(host: &Program, name: &str) -> String {
    host.line(&format!("invite for {name}:"));
    host.line("vshare")
}

/// The friend's program and where its TCP and UDP listen.
fn join(invite: &str) -> (Program, String, String) {
    let guest = Program::start(&["join", invite, "--port", "0"]);
    let at = |line: String| line.rsplit(' ').next().unwrap().to_owned();
    let tcp = at(guest.line("TCP:"));
    let udp = at(guest.line("UDP:"));
    (guest, tcp, udp)
}

fn traffic(tcp: &str, udp: &str) {
    let mut stream = TcpStream::connect(tcp).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    let data: Vec<u8> = (0..200_000).map(|i| (i % 251) as u8).collect();
    stream.write_all(&data).unwrap();
    let mut back = vec![0; data.len()];
    stream.read_exact(&mut back).unwrap();
    assert!(back == data);
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    socket.send_to(b"ping", udp).unwrap();
    let mut back = [0; 16];
    assert_eq!(socket.recv(&mut back).unwrap(), 4);
}

/// One port that echoes, for both kinds.
fn service() -> u16 {
    let (listener, socket) = loop {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        if let Ok(socket) = UdpSocket::bind(listener.local_addr().unwrap()) {
            break (listener, socket);
        }
    };
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            thread::spawn(move || {
                let mut reader = stream.try_clone().unwrap();
                let _ = std::io::copy(&mut reader, &mut stream);
            });
        }
    });
    thread::spawn(move || {
        let mut buffer = [0; 2048];
        loop {
            if let Ok((n, from)) = socket.recv_from(&mut buffer) {
                let _ = socket.send_to(&buffer[..n], from);
            }
        }
    });
    port
}

#[test]
fn a_host_and_a_friend_and_the_same_invite_after_a_restart() {
    let folder = std::env::temp_dir().join(format!("velark-share-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    let service = service();
    let loopback = ["--listen", "127.0.0.1"];

    let mut shared = host(
        &folder,
        service,
        &[&loopback[..], &["--guest", "ann"]].concat(),
    );
    let invite = invite_of(&shared, "ann");
    let (mut ann, tcp, udp) = join(&invite);
    shared.line("ann joined");
    traffic(&tcp, &udp);
    shared.say("guests");
    shared.line("ann: connected, round trip");
    ann.say("leave");
    assert!(ann.end());
    shared.line("ann left");
    shared.say("stop");
    assert!(shared.end());

    // The port and the key come from the folder, so the invite of then still leads there.
    let mut shared = host(&folder, service, &loopback);
    assert_eq!(invite_of(&shared, "ann"), invite);
    let (mut ann, tcp, udp) = join(&invite);
    traffic(&tcp, &udp);

    shared.say("remove ann");
    shared.line("ann is removed");
    ann.line("the host removed you");
    assert!(!ann.end());
    shared.say("stop");
    assert!(shared.end());
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn errors_are_said_plainly() {
    for (args, said) in [
        (&["host"][..], "name a port to share"),
        (&["host", "--tcp", "x"], "needs a port number"),
        (&["host", "--game", "chess"], "no game"),
        (&["join", "vshareabc"], "not complete or was mistyped"),
    ] {
        let mut program = Program::start(args);
        program.line(said);
        assert!(!program.end(), "{args:?}");
    }
}
