//! Turns what a run saw into a summary for people, or CSV.
use crate::{
    measure::{STALL, Summary},
    run::{PHASES, Seen, Trips},
};
use std::{fmt::Write, net::SocketAddr, time::Duration};

/// Stalls and changes listed one by one.
const LISTED: usize = 20;

pub struct Results {
    pub server: SocketAddr,
    pub connected: Duration,
    /// Whether bulk transfers were asked for.
    pub bulk: bool,
    /// Why the run stopped early.
    pub failed: Option<String>,
    pub seen: Seen,
}

/// One line of the summary: a subject and named values.
type Line = (String, Vec<(&'static str, String)>);

fn line(subject: impl Into<String>, values: Vec<(&'static str, String)>) -> Line {
    (subject.into(), values)
}
fn ms(value: f64) -> String {
    format!("{value:.2}")
}

fn trips(out: &mut Vec<Line>, name: &str, t: &Trips) {
    for (phase, label) in PHASES.iter().enumerate() {
        let sent = t.sent_in(phase);
        if sent == 0 {
            continue;
        }
        let s = Summary::of(&t.times[phase]);
        let mut values = vec![
            ("sent", sent.to_string()),
            ("lost", sent.saturating_sub(s.count).to_string()),
        ];
        // No answers, no times: zeros would look like a very good link.
        if s.count > 0 {
            values.extend([
                ("median_ms", ms(s.median)),
                ("p95_ms", ms(s.p95)),
                ("p99_ms", ms(s.p99)),
                ("worst_ms", ms(s.worst)),
            ]);
        }
        out.push(line(format!("{name} {label}"), values));
    }
}

fn voice(sent: u32, received: u32, late: u32, jitter_us: u32) -> Vec<(&'static str, String)> {
    vec![
        ("sent", sent.to_string()),
        ("missing", sent.saturating_sub(received).to_string()),
        ("late", late.to_string()),
        ("jitter_ms", ms(f64::from(jitter_us) / 1000.0)),
    ]
}

fn bulk(out: &mut Vec<Line>, name: &str, result: Option<(u64, u64)>) {
    let values = match result {
        Some((bytes, micros)) if micros > 0 => vec![
            ("bytes", bytes.to_string()),
            ("seconds", format!("{:.2}", micros as f64 / 1e6)),
            // Bits per microsecond are megabits per second.
            (
                "mbit_per_s",
                format!("{:.2}", bytes as f64 * 8.0 / micros as f64),
            ),
        ],
        _ => vec![("result", "not measured".into())],
    };
    out.push(line(name, values));
}

impl Results {
    fn lines(&self) -> Vec<Line> {
        let s = &self.seen;
        let family = match self.server.ip().to_canonical().is_ipv4() {
            true => "IPv4",
            false => "IPv6",
        };
        let size = |n: usize| match n {
            0 => "not reported".to_string(),
            n => n.to_string(),
        };
        let mut out = vec![line(
            "path",
            vec![
                ("family", family.into()),
                ("connect_ms", ms(self.connected.as_secs_f64() * 1000.0)),
                ("datagram_up_bytes", size(s.datagram_up)),
                ("datagram_down_bytes", size(s.datagram_down)),
            ],
        )];
        trips(&mut out, "velark ping", &s.pings);
        trips(&mut out, "plain udp ping", &s.plain);
        trips(&mut out, "reliable event", &s.events);
        if let Some((_, values)) = out.iter_mut().find(|l| l.0 == "reliable event idle") {
            values.push(("out_of_order", s.events.disorder.to_string()));
        }
        match s.report {
            Some(r) => {
                out.push(line(
                    "voice up",
                    voice(s.voice_sent, r.received, r.late, r.jitter_us),
                ));
                let down = s.voice.jitter().as_micros() as u32;
                out.push(line(
                    "voice down",
                    voice(r.sent, s.voice.received, s.voice.late, down),
                ));
            }
            None => out.push(line("voice", vec![("result", "no report".into())])),
        }
        if self.bulk {
            bulk(&mut out, "bulk up", s.uploaded);
            let down = s.download_done.then(|| s.download.result());
            bulk(&mut out, "bulk down", down);
        }
        self.network(&mut out);
        out
    }
    fn network(&self, out: &mut Vec<Line>) {
        let s = &self.seen;
        let mut values = vec![
            ("migrations", s.migrations.to_string()),
            ("stalls", s.gaps.stalls.to_string()),
            ("longest_gap_ms", s.gaps.longest.as_millis().to_string()),
        ];
        if let Some(r) = s.report {
            values.push(("longest_voice_gap_up_ms", r.longest_gap_ms.to_string()));
        }
        out.push(line("network", values));
        for (at, what) in s.changes.iter().take(LISTED) {
            let values = vec![("at_s", format!("{at:.1}")), ("what", what.clone())];
            out.push(line("event", values));
        }
    }

    /// Things that need saying in words.
    fn notes(&self) -> Vec<String> {
        let s = &self.seen;
        let mut notes = vec![];
        if let Some(why) = &self.failed {
            notes.push(format!("The run stopped early: {why}"));
        }
        let asked = (0..PHASES.len()).map(|p| s.plain.sent_in(p)).sum::<usize>();
        if asked > 0 && s.plain.times.iter().all(Vec::is_empty) {
            notes.push(
                "No plain UDP echo came back. Is the server's echo port open? Some mobile \
                 networks give two flows different addresses, which the server refuses."
                    .into(),
            );
        }
        notes
    }

    pub fn text(&self) -> String {
        let mut out = String::new();
        for (subject, values) in self.lines() {
            let values: Vec<_> = values.iter().map(|(k, v)| format!("{k} {v}")).collect();
            let _ = writeln!(out, "{subject:32} {}", values.join(", "));
        }
        let stall = STALL.as_millis();
        let _ = writeln!(
            out,
            "\nA stall is {stall} ms or more with nothing from the server."
        );
        for note in self.notes() {
            let _ = writeln!(out, "{note}");
        }
        out
    }

    /// `subject,metric,value`, one value per row. No value holds a comma.
    pub fn csv(&self) -> String {
        let mut out = String::from("subject,metric,value\n");
        for (subject, values) in self.lines() {
            for (metric, value) in values {
                let _ = writeln!(out, "{subject},{metric},{value}");
            }
        }
        out
    }
    pub fn notes_text(&self) -> String {
        self.notes().join("\n")
    }
}
