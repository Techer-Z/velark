//! Reads what the two ends wrote and makes tables of it.
use crate::{
    Error,
    load::{Kind, Program, SETUP_EVERY, TIMED},
};
use std::{fs, path::Path, time::Duration};

/// The start of a run does not count: every transport first has to learn the line.
const WARM_UP: Duration = Duration::from_secs(2);
const SENDER_LATE: u64 = 10_000;
const DRIFT: i64 = 200;
const LOST: u64 = u64::MAX;

/// One run. Times are in microseconds.
#[derive(Default)]
struct Run {
    /// Position of the line in the tables.
    order: u32,
    line: String,
    program: String,
    transport: String,
    /// The client reached its end.
    finished: bool,
    /// Ages of all messages of each kind, in ascending order.
    ages: [Vec<u64>; 3],
    /// Age of the newest position that the server has, looked at every millisecond.
    newest: Vec<u64>,
    /// Mbit/s of the file.
    file: f64,
    /// Seconds of processor time for a gigabyte: both programs, and the whole machine.
    cpu: f64,
    machine: f64,
    /// Megabytes of the file that arrived in all.
    moved: f64,
    late: u64,
    drift: i64,
}

/// `run` holds the line's place and name, the program, the transport and the seconds.
fn read(dir: &Path) -> Result<Run, Error> {
    let text = fs::read_to_string(dir.join("run"))?;
    let [order, line, program, transport, seconds] = text.trim().split(';').collect::<Vec<_>>()[..]
    else {
        return Err(format!("{}: not a run", dir.display()).into());
    };
    let mut run = Run {
        order: order.parse()?,
        line: line.into(),
        program: program.into(),
        transport: transport.into(),
        ..Run::default()
    };
    let program = Program::parse(program)?;
    let length = Duration::from_secs(seconds.parse()?);
    let client = fs::read_to_string(dir.join("client")).unwrap_or_default();
    let server = fs::read_to_string(dir.join("server")).unwrap_or_default();
    let field = |text: &str, name: &str, n: usize| -> Option<i64> {
        let line = text.lines().find(|l| l.split(' ').next() == Some(name))?;
        line.split(' ').nth(n)?.parse().ok()
    };
    run.finished = !client.is_empty() && !server.is_empty();
    run.late = field(&client, "late", 1).unwrap_or(0) as u64;
    run.drift = field(&client, "drift", 1).unwrap_or(0);
    let (every, from, kinds): (fn(Kind) -> Duration, _, &[Kind]) = match program {
        Program::Setup => (|_| SETUP_EVERY, Duration::ZERO, &[Kind::Event]),
        _ => (Kind::every, WARM_UP, program.timed()),
    };
    for &kind in kinds {
        let first = from.as_nanos().div_ceil(every(kind).as_nanos()) as usize;
        let end = length.as_nanos().div_ceil(every(kind).as_nanos()) as usize;
        run.ages[kind as usize - 1] = vec![LOST; end - first];
        for line in server.lines() {
            let mut parts = line.split(' ');
            if parts.next() != Some("m") || parts.next() != Some(&(kind as u8).to_string()) {
                continue;
            }
            let mut number = || parts.next().and_then(|n| n.parse::<u64>().ok());
            let (n, age) = number().zip(number()).ok_or("a broken line")?;
            if let Some(slot) = (n as usize)
                .checked_sub(first)
                .and_then(|n| run.ages[kind as usize - 1].get_mut(n))
            {
                // The first copy counts.
                *slot = (*slot).min(age);
            }
        }
    }
    if program.timed().contains(&Kind::Position) {
        run.newest = newest(&server, length);
    }
    run.ages.iter_mut().for_each(|a| a.sort_unstable());
    // Whole tenths of a second inside the run.
    let start = field(&client, "start", 1).unwrap_or(0) as u64 / 100_000_000;
    let counted =
        start + WARM_UP.as_millis() as u64 / 100 + 1..start + length.as_millis() as u64 / 100;
    let (mut inside, mut all) = (0, 0);
    for line in server.lines().filter_map(|l| l.strip_prefix("f ")) {
        let (slot, bytes) = line.split_once(' ').ok_or("a broken line")?;
        let bytes: u64 = bytes.parse()?;
        all += bytes;
        if counted.contains(&slot.parse()?) {
            inside += bytes;
        }
    }
    let tenths = (counted.end - counted.start) as f64;
    run.file = inside as f64 * 8e-6 / (tenths / 10.0);
    run.moved = all as f64 / 1e6;
    if all > 0 {
        // Ticks of 10 ms.
        let own = field(&client, "cpu", 1).unwrap_or(0) + field(&server, "cpu", 1).unwrap_or(0);
        run.cpu = own as f64 / 100.0 / (all as f64 / 1e9);
        run.machine = field(&client, "machine", 1).unwrap_or(0) as f64 / 100.0 / (all as f64 / 1e9);
    }
    Ok(run)
}

/// Of positions only the newest matters. This is how old it is at every millisecond of the run.
fn newest(server: &str, length: Duration) -> Vec<u64> {
    let every = Kind::Position.every().as_nanos() as u64 / 1000;
    let mut arrivals: Vec<(u64, u64)> = server
        .lines()
        .filter_map(|l| l.strip_prefix("m 1 ")?.split_once(' '))
        .filter_map(|(n, age)| Some((n.parse::<u64>().ok()? * every, age.parse::<u64>().ok()?)))
        .map(|(due, age)| (due + age, due))
        .collect();
    arrivals.sort_unstable();
    let mut arrivals = arrivals.into_iter().peekable();
    let mut held = None;
    let mut ages = Vec::new();
    for ms in WARM_UP.as_millis() as u64..length.as_millis() as u64 {
        while let Some((_, due)) = arrivals.next_if(|a| a.0 <= ms * 1000) {
            held = held.max(Some(due));
        }
        ages.push(held.map_or(LOST, |due| ms * 1000 - due));
    }
    ages.sort_unstable();
    ages
}

/// Whether the machine held up the sender or its clock ran away. Never judged by the result.
pub fn check(dir: &Path) -> Result<(), Error> {
    let run = read(dir)?;
    if run.finished && (run.late > SENDER_LATE || run.drift.abs() > DRIFT) {
        let (late, drift) = (run.late, run.drift);
        return Err(format!("disturbed: sender {late} us late, clocks {drift} us apart").into());
    }
    Ok(())
}

fn percentile(sorted: &[u64], p: f64) -> u64 {
    sorted
        .get(((sorted.len().max(1) - 1) as f64 * p) as usize)
        .copied()
        .unwrap_or(LOST)
}
fn missed(sorted: &[u64], limit: Duration) -> f64 {
    let late = sorted.len() - sorted.partition_point(|a| *a <= limit.as_micros() as u64);
    100.0 * late as f64 / sorted.len().max(1) as f64
}
fn ms(age: f64) -> String {
    if age >= LOST as f64 {
        "lost".into()
    } else if age < 99_500.0 {
        format!("{:.1}", age / 1e3)
    } else {
        format!("{:.0}", age / 1e3)
    }
}
/// The middle of all runs, and the best and worst of them.
fn spread(runs: &[&Run], figure: impl Fn(&Run) -> f64) -> (f64, f64, f64) {
    let mut all: Vec<f64> = runs.iter().map(|r| figure(r)).collect();
    all.sort_by(f64::total_cmp);
    (all[all.len() / 2], all[0], all[all.len() - 1])
}
fn range((middle, low, high): (f64, f64, f64), show: impl Fn(f64) -> String) -> String {
    if show(low) == show(high) {
        return show(middle);
    }
    format!("{} ({}–{})", show(middle), show(low), show(high))
}
/// The middle of the runs for the 50th and 99th percentile, and the 99.9th of all runs
/// together, since one run has too few messages for it.
fn ages(runs: &[&Run], of: impl Fn(&Run) -> &[u64]) -> String {
    let middle = |p| ms(spread(runs, |r| percentile(of(r), p) as f64).0);
    let mut all: Vec<u64> = runs.iter().flat_map(|r| of(r).iter().copied()).collect();
    all.sort_unstable();
    let last = ms(percentile(&all, 0.999) as f64);
    format!("{} / {} / {last}", middle(0.5), middle(0.99))
}
/// Processor time comes in ticks of 10 ms, and a machine does other things too. Too few megabytes
/// would show only that.
fn cost(runs: &[&Run], megabytes: f64, figure: impl Fn(&Run) -> f64) -> String {
    if runs.iter().any(|r| r.moved < megabytes) {
        return "–".into();
    }
    range(spread(runs, figure), digits(2))
}
fn digits(n: usize) -> impl Fn(f64) -> String {
    move |v| format!("{v:.n$}")
}

type Cell<'a> = (String, Box<dyn Fn(&[&Run]) -> String + 'a>);

pub fn print(root: &Path) -> Result<(), Error> {
    let mut runs = Vec::new();
    let mut open = vec![root.to_owned()];
    while let Some(dir) = open.pop() {
        if dir.join("run").exists() {
            runs.push(read(&dir)?);
            continue;
        }
        for entry in fs::read_dir(&dir)? {
            let path = entry?.path();
            if path.is_dir() {
                open.push(path);
            }
        }
    }
    if let Some(r) = runs.iter().find(|r| !ORDER.contains(&&r.transport[..])) {
        return Err(format!("no column for {}", r.transport).into());
    }
    let name = |k: Kind| match k {
        Kind::Position => "Positions",
        Kind::Voice => "Voice",
        _ => "Button presses",
    };
    let late = |k: Kind| -> Cell {
        let limit = k.deadline();
        let title = format!("{}: % later than {} ms or lost", name(k), limit.as_millis());
        let cell = move |runs: &[&Run]| {
            range(
                spread(runs, |r| missed(&r.ages[k as usize - 1], limit)),
                digits(1),
            )
        };
        (title, Box::new(cell))
    };
    let age = |k: Kind| -> Cell {
        let title = format!("{}: age in ms, p50 / p99 / p99.9", name(k));
        let cell = move |runs: &[&Run]| ages(runs, |r| &r.ages[k as usize - 1]);
        (title, Box::new(cell))
    };
    let mbit = || -> Cell {
        let cell = |runs: &[&Run]| range(spread(runs, |r| r.file), digits(1));
        ("File: Mbit/s".into(), Box::new(cell))
    };
    for (program, title) in [
        ("game", "A game alone"),
        ("both", "A game beside a file"),
        ("bulk", "A file alone"),
        ("setup", "A new connection and its first message"),
    ] {
        let of: Vec<&Run> = runs.iter().filter(|r| r.program == program).collect();
        let mut lines: Vec<(u32, &str)> = of.iter().map(|r| (r.order, &r.line[..])).collect();
        lines.sort_unstable();
        lines.dedup();
        let known = |t: &&str| of.iter().any(|r| r.transport == *t);
        let transports: Vec<&str> = ORDER.into_iter().filter(known).collect();
        if of.is_empty() {
            continue;
        }
        println!("## {title}\n");
        let cells: Vec<Cell> = match program {
            "bulk" => vec![
                mbit(),
                (
                    "Processor seconds per gigabyte, client and server".into(),
                    Box::new(|runs| cost(runs, 100.0, |r| r.cpu)),
                ),
                (
                    "Processor seconds per gigabyte, whole machine".into(),
                    Box::new(|runs| cost(runs, 1000.0, |r| r.machine)),
                ),
            ],
            "setup" => vec![age(Kind::Event)],
            _ => {
                let mut cells: Vec<Cell> = TIMED.iter().flat_map(|&k| [late(k), age(k)]).collect();
                let held = |runs: &[&Run]| ages(runs, |r| &r.newest);
                let title = "Newest position there: age in ms, p50 / p99 / p99.9";
                cells.insert(2, (title.into(), Box::new(held)));
                if program == "both" {
                    cells.push(mbit());
                }
                cells
            }
        };
        for (title, cell) in cells {
            println!("**{title}**\n");
            println!("| Line | {} |", transports.join(" | "));
            println!("|---|{}", "--:|".repeat(transports.len()));
            for (_, line) in &lines {
                print!("| {line} |");
                for t in &transports {
                    let runs: Vec<&Run> = of
                        .iter()
                        .copied()
                        .filter(|r| r.line == *line && r.transport == *t)
                        .collect();
                    let failed = runs.iter().filter(|r| !r.finished).count();
                    let good: Vec<&Run> = runs.into_iter().filter(|r| r.finished).collect();
                    let text = match (good.is_empty(), failed) {
                        (true, 0) => String::new(),
                        (true, _) => "failed".into(),
                        (false, 0) => cell(&good),
                        (false, n) => format!("{}, {n} failed", cell(&good)),
                    };
                    print!(" {text} |");
                }
                println!();
            }
            println!();
        }
    }
    let count = runs.len();
    let late = runs.iter().map(|r| r.late).max().unwrap_or(0);
    let disturbed = runs.iter().filter(|r| r.late > SENDER_LATE).count();
    println!(
        "{count} runs. The 99th percentile of the sender's lateness was at most {late} us, and \
         above 10 ms in {disturbed} runs even after repeating them."
    );
    Ok(())
}
const ORDER: [&str; 19] = [
    "velark",
    "velark-early",
    "tcp-one",
    "tcp-one-bbr",
    "tcp-each",
    "tcp-each-bbr",
    "tcp-early",
    "quinn",
    "quinn-bbr",
    "quinn-datagrams",
    "quinn-early",
    "enet",
    "enet-reliable",
    "kcp",
    "kcp-told",
    "gns",
    "gns-told",
    "gns-reliable",
    "udp",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loss_lateness_and_rate_come_out_as_arranged() {
        let dir = std::env::temp_dir().join(format!("velark-report-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("run"), "3;a line;both;velark;12\n").unwrap();
        fs::write(
            dir.join("client"),
            "start 1000000000000\nlate 100 900\ncpu 150\nmachine 400\ndrift -3\n",
        )
        .unwrap();
        let mut server = String::new();
        // Presses take 30 ms, every tenth 250, and every fifth is lost. A copy comes later.
        for n in (0..240).filter(|n| n % 5 != 4) {
            let age = if n % 10 == 0 { 250_000 } else { 30_000 };
            server += &format!("m 3 {n} {age}\nm 3 {n} 900000\n");
        }
        for slot in 0..120 {
            server += &format!("f {} 125000\n", 10_000 + slot);
        }
        fs::write(dir.join("server"), server + "cpu 50\n").unwrap();
        let run = read(&dir).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert!(run.finished);
        let presses = &run.ages[2];
        assert_eq!(presses.len(), 200);
        assert_eq!(percentile(presses, 0.5), 30_000);
        assert_eq!(missed(presses, Kind::Event.deadline()), 30.0);
        assert_eq!(missed(&run.ages[0], Kind::Position.deadline()), 100.0);
        assert_eq!(run.newest[0], LOST);
        assert!((run.file - 10.0).abs() < 1e-9);
        assert!((run.cpu - 2.0 / 0.015).abs() < 1e-6);
        assert!((run.machine - 4.0 / 0.015).abs() < 1e-6);
    }
}
