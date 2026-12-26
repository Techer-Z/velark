//! `velark-report explain <file>` and `velark-report replay <file> [seconds]`.
use std::{fs::File, io::Read, process::ExitCode};
use velark_report::{
    MAX_TEXT, Report, explain,
    replay::{self, DEADLINE, Error, SECONDS, Scenario},
};

fn read(path: &str) -> Result<Report, Error> {
    let mut text = String::new();
    // One byte more than is allowed, so that a longer file is refused and not cut.
    File::open(path)?
        .take(MAX_TEXT as u64 + 1)
        .read_to_string(&mut text)?;
    // Windows editors like to put a mark in front.
    Ok(Report::from_text(text.trim_start_matches('\u{feff}'))?)
}

fn print(report: &Report) {
    for (i, f) in explain(report).iter().enumerate() {
        println!("{}. {}\n   {}", i + 1, f.headline, f.evidence);
    }
}

fn play(report: &Report, seconds: u32) -> Result<(), Error> {
    let scenario = Scenario::from_report(report, seconds);
    let (from, to) = (scenario.from_s, scenario.to_s);
    println!(
        "Replaying {} s of the worst stretch, {from} s to {to} s of the report, on this \
         computer only...",
        scenario.length().as_secs()
    );
    let o = replay::run(&scenario)?;
    let said = replay::totals(report, from, to);
    let seen = replay::totals(&o.report, 0, u32::MAX);
    println!("\n| | report | replay |\n|---|--:|--:|");
    println!(
        "| round trip, ms | {:.0} | {:.0} |",
        said.rtt_ms, seen.rtt_ms
    );
    println!("| lost, % | {:.1} | {:.1} |", said.loss, seen.loss);
    println!("| stopped, ms | {} | {} |", said.stall_ms, seen.stall_ms);
    println!("| given up | {} | {} |", said.dropped, seen.dropped);
    let percent = |n: u32, of: u32| f64::from(n) * 100.0 / f64::from(of.max(1));
    println!(
        "\nVoice: {:.1} % arrived within {} ms ({:.1} % at all), 99th percentile {} ms.",
        percent(o.voice_in_time, o.voice_sent),
        DEADLINE.as_millis(),
        percent(o.voice_arrived, o.voice_sent),
        o.voice_age(0.99).as_millis(),
    );
    println!(
        "Events: {} of {} arrived, half within {} ms, 99th percentile {} ms.",
        o.events_arrived,
        o.events_sent,
        o.event_age(0.5).as_millis(),
        o.event_age(0.99).as_millis(),
    );
    println!("Bulk: {} KB arrived.", o.bulk_bytes / 1000);
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = match args[..] {
        ["explain", path] => read(path).map(|r| print(&r)),
        ["replay", path] => read(path).and_then(|r| play(&r, SECONDS)),
        ["replay", path, seconds] => match seconds.parse() {
            Ok(seconds) => read(path).and_then(|r| play(&r, seconds)),
            Err(e) => Err(e.into()),
        },
        _ => Err("usage: velark-report explain <file> | replay <file> [seconds]".into()),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
