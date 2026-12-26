//! The real binary, server and client, over loopback.
use std::{
    collections::HashMap,
    fs,
    io::{BufRead, BufReader},
    path::PathBuf,
    process::{Child, Command, Output, Stdio},
};

const PROBE: &str = env!("CARGO_BIN_EXE_velark-probe");

/// Stops the server and removes the key files, whether the test passes or not.
struct Setup {
    dir: PathBuf,
    server: Option<Child>,
}
impl Drop for Setup {
    fn drop(&mut self) {
        if let Some(server) = &mut self.server {
            let _ = server.kill();
            let _ = server.wait();
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn probe(setup: &Setup, args: &[&str]) -> Output {
    Command::new(PROBE)
        .args(args)
        .current_dir(&setup.dir)
        .output()
        .unwrap()
}

#[test]
fn measures_over_loopback() {
    let dir = std::env::temp_dir().join(format!("velark-probe-test-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let mut setup = Setup { dir, server: None };

    let client = probe(&setup, &["key"]);
    let client = String::from_utf8(client.stdout).unwrap();
    let client = client.trim();
    assert_eq!(client.len(), 64);

    let server = Command::new(PROBE)
        .args(["serve", "127.0.0.1:0", "--allow", client])
        .current_dir(&setup.dir)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(setup.server.insert(server).stdout.take().unwrap()).lines();
    let mut line = || lines.next().unwrap().unwrap();
    let key = line().strip_prefix("server key: ").unwrap().to_string();
    let address = line().strip_prefix("listening on ").unwrap().to_string();

    let run = probe(
        &setup,
        &[
            "run",
            &address,
            &key,
            "--seconds",
            "2",
            "--bulk",
            "1",
            "--csv",
        ],
    );
    let text = String::from_utf8(run.stdout).unwrap();
    let errors = String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success(), "{text}{errors}");
    let values: HashMap<(&str, &str), &str> = text
        .lines()
        .skip(1)
        .filter_map(|row| {
            let (subject, rest) = row.split_once(',')?;
            let (metric, value) = rest.split_once(',')?;
            Some(((subject, metric), value))
        })
        .collect();
    let number = |subject, metric| -> f64 {
        let value = values.get(&(subject, metric));
        let value = value.unwrap_or_else(|| panic!("no {subject} {metric} in\n{text}{errors}"));
        value.parse().unwrap()
    };
    // Counts only: how fast a busy machine is says nothing.
    assert_eq!(values[&("path", "family")], "IPv4");
    for ping in ["velark ping", "plain udp ping"] {
        for phase in ["idle", "during_upload", "during_download"] {
            let subject = format!("{ping} {phase}");
            let sent: f64 = values[&(subject.as_str(), "sent")].parse().unwrap();
            let lost: f64 = values[&(subject.as_str(), "lost")].parse().unwrap();
            assert!(sent > 0.0 && lost < sent, "{subject}\n{text}");
        }
    }
    assert!(number("reliable event idle", "sent") > 0.0);
    assert_eq!(number("reliable event idle", "lost"), 0.0);
    assert_eq!(number("reliable event idle", "out_of_order"), 0.0);
    for way in ["voice up", "voice down"] {
        let sent = number(way, "sent");
        assert!(sent > 0.0 && number(way, "missing") < sent, "{way}\n{text}");
    }
    assert!(number("bulk up", "bytes") > 0.0);
    assert!(number("bulk down", "bytes") > 0.0);
    assert!(number("path", "datagram_up_bytes") >= 1200.0);
    assert!(number("path", "datagram_down_bytes") >= 1200.0);
    assert_eq!(number("network", "migrations"), 0.0);

    // A key that the server does not know gets nowhere.
    let stranger = probe(
        &setup,
        &["run", &address, &key, "--identity", "stranger.key"],
    );
    assert!(!stranger.status.success());
    assert!(String::from_utf8_lossy(&stranger.stderr).contains("cannot connect"));
}
