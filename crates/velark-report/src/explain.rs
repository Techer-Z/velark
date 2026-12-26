//! What the numbers mean, in words for somebody who does not know networks.
use crate::{Report, Route, Window};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Stalls,
    UploadFull,
    QueueOnTheWay,
    LossBursts,
    LossSteady,
    LossIncoming,
    Jitter,
    Far,
    PathChanged,
    Nothing,
    TooShort,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub kind: Kind,
    pub headline: &'static str,
    pub evidence: String,
}

/// The most that is said. More would not be read.
const MOST: usize = 5;
/// Shorter than this, a call tells nothing.
const SHORTEST: u64 = 5;

fn clock(s: u32) -> String {
    format!("{}:{:02}", s / 60, s % 60)
}

/// The round trip of the empty path at each window. It starts anew with a new path.
pub(crate) fn floors(windows: &[Window]) -> Vec<u32> {
    let mut floors = Vec::with_capacity(windows.len());
    let mut start = 0;
    for i in 0..=windows.len() {
        let new_path = windows
            .get(i)
            .is_none_or(|w| w.paths > 0 || w.route != windows[start].route);
        if i > start && new_path {
            let seen = |w: &Window| if w.floor_ms > 0 { w.floor_ms } else { w.rtt_ms };
            let lowest = windows[start..i].iter().map(seen).filter(|&n| n > 0).min();
            floors.resize(i, lowest.unwrap_or(0));
            start = i;
        }
    }
    floors
}

/// How long what waits here takes to leave.
fn wait_ms(w: &Window) -> u64 {
    (u64::from(w.queue_kb) * 1000)
        .checked_div(w.rate_kbs.into())
        .unwrap_or(0)
}

/// Round trips far above those of the empty path.
fn queued(w: &Window, floor: u32) -> bool {
    // On a shaky line the lowest round trip ever seen lies far below the usual one.
    let over = w.rtt_ms.saturating_sub(floor);
    over > (floor / 2).max(60) && over / 2 >= w.jitter_ms
}

/// How much the line shakes around each window. One calm second on a shaky line must not
/// pass for a calm line.
pub(crate) fn shakes(windows: &[Window]) -> Vec<u32> {
    (0..windows.len())
        .map(|i| {
            let near = &windows[i.saturating_sub(5)..(i + 6).min(windows.len())];
            let sum: u64 = near.iter().map(|w| u64::from(w.jitter_ms)).sum();
            u32::try_from(sum / near.len() as u64).unwrap_or(u32::MAX)
        })
        .collect()
}

/// Data waits here, and the round trip stands above the empty path by more than it shakes:
/// the line itself is the limit.
pub(crate) fn line_full(w: &Window, floor: u32, shake: u32) -> bool {
    let over = w.rtt_ms.saturating_sub(floor);
    wait_ms(w) >= 100 && over >= 20 && (shake < 20 || over / 3 >= shake)
}

/// A long wait here alone is a file being sent. It is too much once round trips rise or
/// messages are given up.
pub(crate) fn upload_full(w: &Window, floor: u32, shake: u32) -> bool {
    wait_ms(w) >= 100 && (queued(w, floor) || w.dropped > 0)
        || wait_ms(w) >= 300 && line_full(w, floor, shake)
}

/// The windows that something holds for.
struct Spell {
    secs: u64,
    worst: Window,
}
fn spell<'a>(
    windows: impl Iterator<Item = &'a Window>,
    badness: impl Fn(&Window) -> u64,
) -> Option<Spell> {
    let mut found: Option<Spell> = None;
    for w in windows {
        let s = found.get_or_insert(Spell { secs: 0, worst: *w });
        s.secs += u64::from(w.secs);
        if badness(w) > badness(&s.worst) {
            s.worst = *w;
        }
    }
    found
}

/// The most important first.
pub fn explain(report: &Report) -> Vec<Finding> {
    let windows = &report.windows;
    let floors = floors(windows);
    let shakes = shakes(windows);
    let total: u64 = windows.iter().map(|w| u64::from(w.secs)).sum();
    let sent: u64 = windows.iter().map(|w| u64::from(w.sent)).sum();
    let mut found: Vec<(u64, Finding)> = Vec::new();
    if total < SHORTEST || sent == 0 {
        return vec![Finding {
            kind: Kind::TooShort,
            headline: "Too little was recorded to say anything",
            evidence: format!("{total} s with {sent} packets sent."),
        }];
    }
    // Some seconds, or a fair part of a short call.
    let lasting = |secs: u64| secs >= 3 && (secs >= 5 || secs * 20 >= total);
    // Order by how much it hurts, then by how much of the call it hurt.
    let mut say = |weight: u64, secs: u64, kind, headline, evidence| {
        let rank = weight * 100 + (secs * 100 / total.max(1)).min(100);
        found.push((
            rank,
            Finding {
                kind,
                headline,
                evidence,
            },
        ));
    };
    let with_floor = || windows.iter().zip(floors.iter().copied());

    let stalls: u64 = windows.iter().map(|w| u64::from(w.stalls)).sum();
    if let Some(s) = spell(windows.iter().filter(|w| w.stalls > 0), |w| {
        w.longest_stall_ms.into()
    }) {
        let longest = f64::from(s.worst.longest_stall_ms) / 1000.0;
        let at = clock(s.worst.from_s);
        say(
            9,
            s.secs,
            Kind::Stalls,
            "The connection stopped completely for a moment",
            format!(
                "{stalls} time(s) nothing arrived at all; the longest lasted {longest:.1} s, \
                 around {at}. Wi-Fi searching for networks, a weak signal or a router that \
                 hangs can do this."
            ),
        );
    }

    // What piles up and is given up while nothing gets through is the stop's doing.
    let near_stall = |i: usize| {
        windows[i.saturating_sub(2)..(i + 3).min(windows.len())]
            .iter()
            .any(|w| w.stalls > 0)
    };
    let full = with_floor()
        .enumerate()
        .filter(|&(i, (w, f))| !near_stall(i) && upload_full(w, f, shakes[i]))
        .map(|(_, p)| p.0);
    if let Some(s) = spell(full, wait_ms)
        && lasting(s.secs)
    {
        let w = s.worst;
        let dropped: u64 = windows.iter().map(|w| u64::from(w.dropped)).sum();
        say(
            8,
            s.secs,
            Kind::UploadFull,
            "Your upload is full: you send more than the connection lets through",
            format!(
                "For {} s data waited on this computer, worst at {}: {} KB waiting at about \
                 {} KB/s, round trip {} ms. {dropped} messages were given up. Pause uploads \
                 and backups, or share the screen at a lower quality.",
                s.secs,
                clock(w.from_s),
                w.queue_kb,
                w.rate_kbs,
                w.rtt_ms
            ),
        );
    }
    let elsewhere = with_floor()
        .enumerate()
        .filter(|&(i, (w, f))| queued(w, f) && !upload_full(w, f, shakes[i]))
        .map(|(_, p)| p.0);
    if let Some(s) = spell(elsewhere, |w| w.rtt_ms.into())
        && lasting(s.secs)
    {
        let w = s.worst;
        let calm = floors.iter().copied().filter(|&f| f > 0).min().unwrap_or(0);
        say(
            7,
            s.secs,
            Kind::QueueOnTheWay,
            "Something else is filling the line, so everything waits in a queue",
            format!(
                "For {} s the round trip rose from {calm} ms to as much as {} ms (at {}), \
                 although little waited on this computer. A download, a video stream or \
                 another device on the same network usually does this.",
                s.secs,
                w.rtt_ms,
                clock(w.from_s)
            ),
        );
    }

    // Loss that a full line or a stop explains is not told twice.
    let unexplained = || {
        with_floor()
            .enumerate()
            .filter(|&(i, (w, f))| !near_stall(i) && !queued(w, f) && !upload_full(w, f, shakes[i]))
            .map(|(_, (w, _))| w)
    };
    let lossy = |w: &Window| w.sent >= 10 && u64::from(w.lost) * 50 >= u64::from(w.sent);
    let share = |w: &Window| {
        (u64::from(w.lost) * 1000)
            .checked_div(w.sent.into())
            .unwrap_or(0)
            .min(1000)
    };
    let (mut lost, mut burst, mut bursts, mut of) = (0u64, 0u64, 0u64, 0u64);
    for w in unexplained() {
        lost += u64::from(w.lost);
        burst += u64::from(w.burst_lost.min(w.lost));
        bursts += u64::from(w.bursts);
        of += u64::from(w.sent);
    }
    let wifi = |route| match route {
        Route::Lan => "Within one network this is nearly always Wi-Fi or a bad cable.",
        _ => "Weak Wi-Fi is the most common cause; a cable is the way to rule it out.",
    };
    let route = windows.last().map_or(Route::Direct, |w| w.route);
    let bad = spell(unexplained().filter(|w| lossy(w)), share);
    if let Some(s) = bad {
        let worst = format!(
            "Worst second or stretch: {:.0} % lost at {}.",
            share(&s.worst) as f64 / 10.0,
            clock(s.worst.from_s)
        );
        let percent = |n: u64| n as f64 * 100.0 / of.max(1) as f64;
        if burst >= 10 && burst * 3 >= lost && (burst * 200 >= of || lasting(s.secs)) {
            say(
                6,
                s.secs,
                Kind::LossBursts,
                "Packets get lost in bursts, which you hear as gaps",
                format!(
                    "{:.1} % of what you sent was lost many at once, {bursts} times. \
                     {worst} {}",
                    percent(burst),
                    wifi(route)
                ),
            );
        }
        let spread = lost - burst;
        if spread >= 10 && spread * 3 >= lost && (spread * 100 >= of || lasting(s.secs)) {
            say(
                5,
                s.secs,
                Kind::LossSteady,
                "Some packets get lost all the time",
                format!(
                    "{:.1} % of what you sent was lost here and there. {worst} {}",
                    percent(spread),
                    wifi(route)
                ),
            );
        }
    }

    let incoming: u64 = windows.iter().map(|w| u64::from(w.rebuilt)).sum();
    let received: u64 = windows.iter().map(|w| u64::from(w.received)).sum();
    if incoming >= 10 && incoming * 50 >= received {
        say(
            4,
            0,
            Kind::LossIncoming,
            "Packets coming to you get lost as well",
            format!(
                "{incoming} of them had to be rebuilt, out of about {received} received. The \
                 other side's report shows more."
            ),
        );
    }

    let shaky = with_floor()
        .filter(|&(w, f)| w.jitter_ms >= 30 && w.stalls == 0 && !queued(w, f))
        .map(|p| p.0);
    if let Some(s) = spell(shaky, |w| w.jitter_ms.into())
        && lasting(s.secs)
    {
        say(
            3,
            s.secs,
            Kind::Jitter,
            "The delay jumps around, so sound arrives unevenly",
            format!(
                "For {} s the round trip varied by up to {} ms (at {}), around {} ms.",
                s.secs,
                s.worst.jitter_ms,
                clock(s.worst.from_s),
                s.worst.rtt_ms
            ),
        );
    }

    let far = with_floor().filter(|p| p.1 >= 150).map(|p| p.0);
    if let Some(s) = spell(far, |w| w.floor_ms.into())
        && s.secs * 2 >= total
    {
        let why = match s.worst.route {
            Route::Relayed => "The call goes through a relay, which makes the way longer.",
            _ => "The other side is far away, or the way there is a detour.",
        };
        say(
            2,
            s.secs,
            Kind::Far,
            "Answers take long even when the line is quiet",
            format!("At best a round trip took {} ms. {why}", s.worst.floor_ms),
        );
    }

    let changed: Vec<_> = windows.iter().filter(|w| w.paths > 0).collect();
    if !changed.is_empty() {
        let times: Vec<_> = changed.iter().take(4).map(|w| clock(w.from_s)).collect();
        say(
            1,
            0,
            Kind::PathChanged,
            "The path between you changed",
            format!(
                "It changed at {}{}. A switch between Wi-Fi, cable and mobile data does \
                 this, and so does reconnecting.",
                times.join(", "),
                if changed.len() > 4 { " and later" } else { "" },
            ),
        );
    }

    found.sort_by_key(|f| std::cmp::Reverse(f.0));
    found.truncate(MOST);
    if found.is_empty() {
        let lost: u64 = windows.iter().map(|w| u64::from(w.lost)).sum();
        let mut rtt: Vec<_> = windows.iter().map(|w| w.rtt_ms).collect();
        rtt.sort_unstable();
        return vec![Finding {
            kind: Kind::Nothing,
            headline: "Nothing is wrong with the network",
            evidence: format!(
                "Over {} the usual round trip was {} ms and {:.1} % of packets were lost. If \
                 something still stuttered, look at the computers: load, microphone, screen \
                 capture.",
                clock(u32::try_from(total).unwrap_or(u32::MAX)),
                rtt.get(rtt.len() / 2).copied().unwrap_or(0),
                lost as f64 * 100.0 / sent as f64
            ),
        }];
    }
    found.into_iter().map(|f| f.1).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Recorder;
    use std::time::Duration;
    use velark_native::Stats;

    /// One sample of a made-up line.
    #[derive(Clone, Copy)]
    struct Now {
        rtt: u64,
        jitter: u64,
        lost: u64,
        queue: usize,
        dropped: u64,
        silent: bool,
        moved: bool,
        rebuilt: u64,
    }
    const HEALTHY: Now = Now {
        rtt: 40,
        jitter: 3,
        lost: 0,
        queue: 0,
        dropped: 0,
        silent: false,
        moved: false,
        rebuilt: 0,
    };

    /// A minute of 25 packets each way every quarter second, over a 40 ms path.
    fn run(at: impl Fn(u64) -> Now) -> Vec<Kind> {
        let mut recorder = Recorder::new();
        let mut s = Stats::default();
        for i in 0..240 {
            let now = at(i);
            s.packets_sent += 25;
            s.packets_lost += now.lost;
            s.packets_received += if now.silent { 0 } else { 25 };
            s.packets_rebuilt += now.rebuilt;
            s.messages_dropped += now.dropped;
            s.migrations += u64::from(now.moved);
            s.smoothed_rtt = Some(Duration::from_millis(now.rtt));
            s.min_rtt = Some(Duration::from_millis(40.min(now.rtt)));
            s.rtt_variation = Duration::from_millis(now.jitter);
            s.send_rate = 200_000;
            s.queued_bytes = now.queue;
            recorder.sample(Duration::from_millis(i * 250), &s, Route::Direct);
        }
        // Through the text and back, as the reader of a report does it.
        let report = Report::from_text(&recorder.report().to_text()).unwrap();
        explain(&report).iter().map(|f| f.kind).collect()
    }
    fn during(i: u64, bad: Now) -> Now {
        if (80..120).contains(&i) { bad } else { HEALTHY }
    }
    const FULL: Now = Now {
        rtt: 400,
        queue: 100_000,
        dropped: 3,
        lost: 1,
        ..HEALTHY
    };

    #[test]
    fn a_healthy_line_has_no_complaint() {
        assert_eq!(run(|_| HEALTHY), [Kind::Nothing]);
        // What happens on the best of lines: a lost packet now and then, one late round
        // trip, and a file waiting to be sent.
        assert_eq!(
            run(|i| Now {
                lost: u64::from(i % 40 == 0),
                rtt: if i == 100 { 300 } else { 40 },
                queue: 200_000,
                ..HEALTHY
            }),
            [Kind::Nothing]
        );
    }

    #[test]
    fn each_kind_of_trouble_is_named() {
        assert_eq!(run(|i| during(i, FULL)), [Kind::UploadFull]);
        let queue = Now {
            rtt: 400,
            ..HEALTHY
        };
        assert_eq!(run(|i| during(i, queue)), [Kind::QueueOnTheWay]);
        let bursts = |i: u64| Now {
            lost: if i % 8 == 0 { 9 } else { 0 },
            ..HEALTHY
        };
        assert_eq!(run(bursts), [Kind::LossBursts]);
        let steady = |_| Now { lost: 2, ..HEALTHY };
        assert_eq!(run(steady), [Kind::LossSteady]);
        let shaky = Now {
            jitter: 60,
            ..HEALTHY
        };
        assert_eq!(run(|i| during(i, shaky)), [Kind::Jitter]);
        let stop = |i| Now {
            silent: (100..108).contains(&i),
            lost: if i == 108 { 20 } else { 0 },
            ..HEALTHY
        };
        assert_eq!(run(stop), [Kind::Stalls]);
        // The made-up line cannot have a floor above 40 ms, so this is written by hand.
        let mut report = Report::default();
        report.windows.push(Window {
            secs: 60,
            samples: 1,
            rtt_ms: 260,
            floor_ms: 250,
            sent: 1000,
            ..Window::default()
        });
        assert_eq!(explain(&report)[0].kind, Kind::Far);
        let moved = |i| Now {
            moved: i == 100,
            ..HEALTHY
        };
        assert_eq!(run(moved), [Kind::PathChanged]);
        let incoming = |_| Now {
            rebuilt: 1,
            ..HEALTHY
        };
        assert_eq!(run(incoming), [Kind::LossIncoming]);
    }

    #[test]
    fn a_line_that_is_the_limit_is_named_before_anything_is_given_up() {
        let slow = Now {
            rtt: 70,
            queue: 100_000,
            ..HEALTHY
        };
        assert_eq!(run(|_| slow), [Kind::UploadFull]);
        // The same rise on a shaky line is not the queue's.
        let shaky = Now { jitter: 40, ..slow };
        assert_eq!(run(|_| shaky), [Kind::Jitter]);
    }

    #[test]
    fn several_troubles_are_all_told_the_worst_first() {
        let both = |i: u64| {
            let mut now = during(i, FULL);
            now.silent = (200..210).contains(&i);
            now.moved = i == 210;
            if (130..190).contains(&i) && i % 8 == 0 {
                now.lost = 9;
            }
            now
        };
        assert_eq!(
            run(both),
            [
                Kind::Stalls,
                Kind::UploadFull,
                Kind::LossBursts,
                Kind::PathChanged
            ]
        );
    }

    #[test]
    fn nothing_recorded_says_so() {
        assert_eq!(explain(&Report::default())[0].kind, Kind::TooShort);
    }
}
