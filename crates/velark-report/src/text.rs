//! The report as text: one line of numbers for each window, which a person can read
//! through before sending. Whatever is pasted in here is treated as hostile.
use crate::{COARSE, FINE, Report, Route, Window};
use std::fmt::{self, Write};

const HEADER: &str = "velark-report 1";
/// A full report is far below this.
pub const MAX_TEXT: usize = 128 * 1024;
const MAX_LINE: usize = 300;
const NOTE: &str = "\
# How a connection went. Only numbers: no names, addresses, keys, files or times of day.
# from = seconds since the call began, secs = length of the line, route = here, lan, net or
# relay, rtt = round trip in ms, loss, sent, lost = packets we sent, stall = nothing arrived.
# from secs route samples rtt rtt_max floor jitter sent lost burst_lost bursts worst_loss received repair_kb dropped rebuilt queue_kb rate_kbs stalls stall_ms longest_stall_ms paths
";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseError {
    TooLong,
    /// Not a report, or one of a newer version.
    Version,
    /// The line with this number is not as it should be.
    Line(usize),
}
impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLong => write!(f, "too long for a report"),
            Self::Version => write!(f, "not a report of version 1"),
            Self::Line(n) => write!(f, "line {n} is damaged"),
        }
    }
}
impl std::error::Error for ParseError {}

const ROUTES: [(Route, &str); 4] = [
    (Route::SameComputer, "here"),
    (Route::Lan, "lan"),
    (Route::Direct, "net"),
    (Route::Relayed, "relay"),
];

impl Report {
    pub fn to_text(&self) -> String {
        let mut text = format!("{HEADER}\n{NOTE}");
        for w in &self.windows {
            let route = ROUTES
                .iter()
                .find(|r| r.0 == w.route)
                .map_or("net", |r| r.1);
            let _ = write!(text, "{} {} {route}", w.from_s, w.secs);
            let mut w = *w;
            for n in numbers(&mut w) {
                let _ = write!(text, " {n}");
            }
            text.push('\n');
        }
        text
    }

    pub fn from_text(text: &str) -> Result<Self, ParseError> {
        if text.len() > MAX_TEXT {
            return Err(ParseError::TooLong);
        }
        let mut lines = text.lines();
        if lines.next().map(str::trim_end) != Some(HEADER) {
            return Err(ParseError::Version);
        }
        let mut windows: Vec<Window> = Vec::new();
        let mut end = 0;
        for (i, line) in lines.enumerate() {
            let bad = ParseError::Line(i + 2);
            let line = line.trim();
            if line.len() > MAX_LINE {
                return Err(bad);
            }
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if windows.len() == COARSE + FINE {
                return Err(ParseError::TooLong);
            }
            let w = window(line).ok_or(bad)?;
            // In order and without overlap, so that times can be added up safely.
            if w.from_s < end || w.secs == 0 {
                return Err(bad);
            }
            end = w.from_s.checked_add(w.secs).ok_or(bad)?;
            windows.push(w);
        }
        Ok(Self { windows })
    }
}

/// The figures after the route, in the order of the text.
fn numbers(w: &mut Window) -> [&mut u32; 20] {
    [
        &mut w.samples,
        &mut w.rtt_ms,
        &mut w.rtt_max_ms,
        &mut w.floor_ms,
        &mut w.jitter_ms,
        &mut w.sent,
        &mut w.lost,
        &mut w.burst_lost,
        &mut w.bursts,
        &mut w.worst_loss,
        &mut w.received,
        &mut w.repair_kb,
        &mut w.dropped,
        &mut w.rebuilt,
        &mut w.queue_kb,
        &mut w.rate_kbs,
        &mut w.stalls,
        &mut w.stall_ms,
        &mut w.longest_stall_ms,
        &mut w.paths,
    ]
}

/// Digits only: no sign, no space.
fn number(word: &str) -> Option<u32> {
    word.bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| word.parse().ok())?
}

fn window(line: &str) -> Option<Window> {
    let mut words = line.split(' ');
    let mut w = Window {
        from_s: number(words.next()?)?,
        secs: number(words.next()?)?,
        ..Window::default()
    };
    let route = words.next()?;
    w.route = ROUTES.iter().find(|r| r.1 == route)?.0;
    for n in numbers(&mut w) {
        *n = number(words.next()?)?;
    }
    words.next().is_none().then_some(w)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::explain;

    fn sample() -> Report {
        let windows = (0..FINE as u32 + COARSE as u32)
            .map(|i| {
                let mut w = Window {
                    from_s: i,
                    secs: 1,
                    route: ROUTES[i as usize % 4].0,
                    ..Window::default()
                };
                for (j, n) in numbers(&mut w).into_iter().enumerate() {
                    *n = i * 31 + j as u32;
                }
                w
            })
            .collect();
        Report { windows }
    }

    #[test]
    fn comes_back_as_it_was_and_holds_nothing_but_numbers() {
        let report = sample();
        let text = report.to_text();
        assert_eq!(Report::from_text(&text).unwrap(), report);
        for line in text.lines().skip(1).filter(|l| !l.starts_with('#')) {
            for word in line.split(' ') {
                assert!(
                    number(word).is_some() || ROUTES.iter().any(|r| r.1 == word),
                    "{word}"
                );
            }
        }
        // The largest numbers still fit.
        let mut big = report.clone();
        for w in &mut big.windows {
            numbers(w).into_iter().for_each(|n| *n = u32::MAX);
        }
        assert!(big.to_text().len() <= MAX_TEXT, "{}", big.to_text().len());
    }

    #[test]
    fn refuses_what_is_not_a_report() {
        let parse = |t: &str| Report::from_text(t);
        assert_eq!(parse(""), Err(ParseError::Version));
        assert_eq!(parse("velark-report 2\n"), Err(ParseError::Version));
        assert_eq!(parse(&"x".repeat(MAX_TEXT + 1)), Err(ParseError::TooLong));
        let line = |from: u32| format!("{from} 1 net{}\n", " 0".repeat(20));
        let with = |body: &str| parse(&format!("{HEADER}\n{body}"));
        assert!(with(&line(0)).is_ok());
        assert_eq!(with(&(line(5) + &line(5))), Err(ParseError::Line(3)));
        assert_eq!(with(&line(u32::MAX)), Err(ParseError::Line(2)));
        for bad in [
            "0 1 net".to_owned(),
            line(0).replace("net", "10.0.0.1"),
            line(0).replace(" 0\n", " +1\n"),
            line(0).replace(" 0\n", " 4294967296\n"),
            line(0).replace(" 0\n", " 0 0\n"),
            line(0).replace("0 1", "0 0"),
            format!("#{}", "x".repeat(MAX_LINE)),
        ] {
            assert_eq!(with(&bad), Err(ParseError::Line(2)), "{bad}");
        }
        let many: String = (0..).map(line).take(COARSE + FINE + 1).collect();
        assert_eq!(with(&many), Err(ParseError::TooLong));
    }

    /// Whatever comes, the answer is a report or an error, and what parses can be used.
    #[test]
    fn damaged_text_never_panics() {
        let mut seed = 0x2545_F491u64;
        let mut random = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        let good = Report {
            windows: sample().windows[..20].to_vec(),
        }
        .to_text()
        .into_bytes();
        let pieces: [&[u8]; 8] = [
            b"4294967295",
            b" ",
            b"\n",
            b"#",
            b"0",
            b"-",
            "é".as_bytes(),
            b"velark-report 1\n",
        ];
        let mut parsed = 0;
        for _ in 0..20_000 {
            let mut text = good.clone();
            for _ in 0..1 + random(8) {
                let at = random(text.len());
                let piece = pieces[random(pieces.len())];
                match random(4) {
                    0 => text.truncate(at + 1),
                    1 => text[at] = random(256) as u8,
                    2 => drop(text.splice(at..at, piece.iter().copied())),
                    _ => drop(text.drain(at..(at + random(40)).min(text.len()))),
                }
                if text.is_empty() {
                    text.push(b'x');
                }
            }
            if let Ok(report) = Report::from_text(&String::from_utf8_lossy(&text)) {
                parsed += 1;
                explain(&report);
                crate::replay::Scenario::from_report(&report, 30);
            }
        }
        assert!(parsed > 100, "too few reached the rest: {parsed}");
    }
}
