//! Plays a report again: a relay on 127.0.0.1 that delays, shakes, loses, limits and stops
//! packets as the report tells, and made-up voice, events and bulk data sent through it.
use crate::{
    Recorder, Report, Route, Window,
    explain::{floors, line_full, shakes},
};
use std::{
    io,
    net::{SocketAddr, UdpSocket},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use velark_native::{ChannelConfig, Config, Event, Identity, net::AsyncSocket};

pub type Error = Box<dyn std::error::Error + Send + Sync>;

/// IPv4 and UDP headers of each packet.
const HEADERS: usize = 28;
/// How long a replay of a report is unless asked for more.
pub const SECONDS: u32 = 30;
const LONGEST: u32 = 600;
/// Voice that is older than this on arrival is no use.
pub const DEADLINE: Duration = Duration::from_millis(150);
const VOICE: (u8, usize, Duration) = (1, 120, Duration::from_millis(20));
const EVENT: (u8, usize, Duration) = (2, 40, Duration::from_millis(50));
const BULK: (u8, usize) = (3, 1000);
/// Bytes of bulk data a second, when the line is not the limit.
const BULK_RATE: u64 = 100_000;
/// Bulk data that may wait, like the pictures of a shared screen.
const BULK_WAITING: usize = 64 * 1024;
const SAMPLE: Duration = Duration::from_millis(250);

/// The network for a while.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Phase {
    pub len: Duration,
    pub one_way: Duration,
    /// The delay moves up and down by this much.
    pub jitter: Duration,
    /// Share of packets lost, 0 to 1, in both directions.
    pub loss: f64,
    /// Share of that loss which comes in outages of `burst`.
    pub burst_share: f64,
    pub burst: Duration,
    /// Bytes a second that the way up carries, 0 for no limit, and what may wait for it.
    pub rate: u64,
    pub queue: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scenario {
    pub phases: Vec<Phase>,
    /// Times when nothing gets through, from the start: from and until.
    pub stops: Vec<(Duration, Duration)>,
    /// Where in the report this stretch begins and ends, in seconds.
    pub from_s: u32,
    pub to_s: u32,
}

/// How bad a window was, to pick what is worth playing.
fn badness(w: &Window, floor: u32) -> u64 {
    let lost = (u64::from(w.lost) * 1000)
        .checked_div(w.sent.into())
        .unwrap_or(0)
        .min(1000);
    let each = lost * 3
        + u64::from(w.rtt_ms.saturating_sub(floor).min(2000))
        + u64::from(w.jitter_ms.min(500))
        + u64::from(w.dropped.min(100)) * 5;
    each * u64::from(w.secs) + u64::from(w.stall_ms.min(10_000))
}

impl Scenario {
    pub fn length(&self) -> Duration {
        self.phases.iter().map(|p| p.len).sum()
    }

    /// The worst stretch of at most `seconds`.
    pub fn from_report(report: &Report, seconds: u32) -> Self {
        let seconds = seconds.clamp(1, LONGEST);
        let windows = &report.windows;
        let (floors, shakes) = (floors(windows), shakes(windows));
        // Both ends move forward only, so this takes one pass.
        let (mut best, mut start) = ((0, 0, 0, 0), 0);
        let (mut score, mut secs) = (0u64, 0u64);
        for (end, w) in windows.iter().enumerate() {
            score += badness(w, floors[end]);
            secs += u64::from(w.secs);
            while secs > seconds.into() && start < end {
                score -= badness(&windows[start], floors[start]);
                secs -= u64::from(windows[start].secs);
                start += 1;
            }
            // Of equally bad stretches the longest: a good call is worth playing whole.
            if (score, secs) > (best.0, best.1) {
                best = (score, secs, start, end + 1);
            }
        }
        let (.., first, past) = best;
        let mut scenario = Scenario::default();
        let mut at = 0u64;
        let limit = u64::from(seconds) * 1000;
        for i in first..past {
            let (w, floor) = (&windows[i], floors[i]);
            let ms = (u64::from(w.secs) * 1000).min(limit - at);
            if ms == 0 {
                break;
            }
            let mut phase = Phase {
                len: Duration::from_millis(ms),
                ..Phase::default()
            };
            let half = |ms: u32| Duration::from_micros(u64::from(ms.min(4000)) * 500);
            let near_stall = windows[i.saturating_sub(2)..(i + 3).min(windows.len())]
                .iter()
                .any(|w| w.stalls > 0);
            // A limit is made up only where the line showed one. Where the engine slowed
            // down by itself, it does so again for the same delays and losses.
            if !near_stall && line_full(w, floor, shakes[i]) && w.rate_kbs > 0 {
                // The queue forms again by itself, so only the empty path is delayed.
                phase.one_way = half(floor);
                phase.rate = u64::from(w.rate_kbs) * 1000;
                // As deep as the longest wait that was seen. Where nothing was lost, it
                // was deeper than that.
                let deep = match w.lost {
                    0 => 500,
                    _ => u64::from(w.rtt_max_ms.saturating_sub(floor).min(2000)),
                };
                phase.queue = (phase.rate * deep / 1000).clamp(8_000, 4_000_000);
            } else {
                let rtt = if w.rtt_ms > 0 { w.rtt_ms } else { floor };
                phase.one_way = half(rtt);
                phase.jitter =
                    Duration::from_millis(w.jitter_ms.min(500).into()).min(phase.one_way);
                // A stop loses packets by itself, and some are only missed after it.
                let after_stop = i > 0 && windows[i - 1].stalls > 0;
                if w.stalls == 0 && !after_stop && w.sent > 0 {
                    phase.loss = (f64::from(w.lost) / f64::from(w.sent)).min(0.9);
                    phase.burst_share =
                        (f64::from(w.burst_lost) / f64::from(w.lost.max(1))).min(1.0);
                    // As long as it takes to send what one burst took.
                    let each = f64::from(w.burst_lost) / f64::from(w.bursts.max(1));
                    let rate = f64::from(w.sent) / f64::from(w.secs.max(1));
                    phase.burst = Duration::from_secs_f64((each / rate).clamp(0.02, 0.25));
                }
            }
            scenario.phases.push(phase);
            at += ms;
            if let Some(each) = w.stall_ms.checked_div(w.stalls) {
                // The recorder sees silence only from the first sample that has it, so
                // the stop was about one sample longer.
                let each = each.saturating_add(SAMPLE.as_millis() as u32).min(10_000);
                for n in 0..w.stalls.min(5) {
                    // Spread over the window, the last one at its end.
                    let end = at.saturating_sub(ms * u64::from(n) / u64::from(w.stalls.min(5)));
                    let stop = (
                        Duration::from_millis(end.saturating_sub(each.into())),
                        Duration::from_millis(end),
                    );
                    scenario.stops.push(stop);
                }
            }
        }
        if let (Some(a), Some(b)) = (windows.get(first), windows.get(past.wrapping_sub(1))) {
            scenario.from_s = a.from_s;
            scenario.to_s = b.from_s.saturating_add(b.secs);
        }
        scenario
    }

    fn phase(&self, at: Duration) -> Phase {
        let mut end = Duration::ZERO;
        for p in &self.phases {
            end += p.len;
            if at < end {
                return *p;
            }
        }
        self.phases.last().copied().unwrap_or_default()
    }
}

/// xorshift64*, so that a replay meets the same sequence of losses every time.
struct Rng(u64);
impl Rng {
    fn unit(&mut self) -> f64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// One direction of the relay. It takes the time from its caller.
struct Direction {
    scenario: Arc<Scenario>,
    up: bool,
    rng: Rng,
    /// An outage lasts until `flips`, or one is waited for.
    losing: bool,
    flips: Duration,
    /// Where the delay stands, from -1 to 1, and since when.
    sway: f64,
    swayed: Duration,
    /// When the limited way is free again, and when the last packet leaves.
    free: Duration,
    last: Duration,
}
impl Direction {
    fn new(scenario: Arc<Scenario>, up: bool) -> Self {
        Self {
            scenario,
            up,
            rng: Rng(0x9E37_79B9_7F4A_7C15 ^ u64::from(up)),
            losing: false,
            flips: Duration::ZERO,
            sway: 0.0,
            swayed: Duration::ZERO,
            free: Duration::ZERO,
            last: Duration::ZERO,
        }
    }

    /// When a packet that arrives at `now` leaves, or `None` if it is lost.
    fn take(&mut self, now: Duration, len: usize) -> Option<Duration> {
        let p = self.scenario.phase(now);
        if self
            .scenario
            .stops
            .iter()
            .any(|&(a, b)| a <= now && now < b)
        {
            return None;
        }
        // Outages come and go with time, so a sender that falls silent does not
        // prolong one.
        let out = p.loss * p.burst_share;
        if out > 0.0 {
            if self.flips + Duration::from_secs(5) < now {
                (self.losing, self.flips) = (true, now);
            }
            while self.flips <= now {
                self.losing = !self.losing;
                let mean = if self.losing {
                    p.burst
                } else {
                    p.burst.mul_f64((1.0 - out) / out)
                };
                let wait = mean.mul_f64(-(1.0 - self.rng.unit()).ln());
                self.flips += wait.max(Duration::from_millis(1));
            }
            if self.losing {
                return None;
            }
        }
        if self.rng.unit() < p.loss * (1.0 - p.burst_share) {
            return None;
        }
        let mut leaves = now;
        if p.rate > 0 && self.up {
            let waiting = self.free.saturating_sub(now).as_secs_f64() * p.rate as f64;
            if waiting > p.queue as f64 {
                return None;
            }
            self.free = self.free.max(now)
                + Duration::from_secs_f64((len + HEADERS) as f64 / p.rate as f64);
            leaves = self.free;
        }
        if now >= self.swayed + Duration::from_millis(50) {
            self.sway = self.rng.unit() * 2.0 - 1.0;
            self.swayed = now;
        }
        let delay = p.one_way.as_secs_f64() + p.jitter.as_secs_f64() * self.sway;
        // Never earlier than the one before: a path seldom reorders.
        self.last = self
            .last
            .max(leaves + Duration::from_secs_f64(delay.max(0.0)));
        Some(self.last)
    }
}

/// A relay between one client and one server on this computer.
struct Relay {
    addr: SocketAddr,
    /// Set when the scenario begins. Until then packets are only delayed.
    began: Arc<OnceLock<Instant>>,
    stop: Arc<AtomicBool>,
}
impl Relay {
    fn start(server: SocketAddr, scenario: Arc<Scenario>) -> io::Result<Self> {
        let front = UdpSocket::bind("127.0.0.1:0")?;
        let back = UdpSocket::bind("127.0.0.1:0")?;
        back.connect(server)?;
        let relay = Relay {
            addr: front.local_addr()?,
            began: Arc::default(),
            stop: Arc::default(),
        };
        let client = Arc::new(Mutex::new(None));
        for up in [true, false] {
            let from = if up { &front } else { &back }.try_clone()?;
            let to = if up { &back } else { &front }.try_clone()?;
            from.set_read_timeout(Some(Duration::from_millis(100)))?;
            let (queue, due) = mpsc::channel::<(Instant, Vec<u8>)>();
            let (began, stop, learned) = (relay.began.clone(), relay.stop.clone(), client.clone());
            let mut direction = Direction::new(scenario.clone(), up);
            thread::spawn(move || {
                let mut buf = [0; 2048];
                while !stop.load(Relaxed) {
                    let Ok((n, addr)) = from.recv_from(&mut buf) else {
                        continue;
                    };
                    let now = Instant::now();
                    if up && let Ok(mut client) = learned.lock() {
                        *client = Some(addr);
                    }
                    let at = match began.get() {
                        Some(&began) => direction.take(now - began, n).map(|leaves| began + leaves),
                        None => Some(now + direction.scenario.phase(Duration::ZERO).one_way),
                    };
                    if let Some(at) = at
                        && queue.send((at, buf[..n].to_vec())).is_err()
                    {
                        return;
                    }
                }
            });
            let client = client.clone();
            thread::spawn(move || {
                for (at, packet) in due {
                    sleep_until(at);
                    // A closed port is the transport's concern, as on a real network.
                    let _ = if up {
                        to.send(&packet)
                    } else {
                        let client = client.lock().ok().and_then(|c| *c);
                        client.map_or(Ok(0), |c| to.send_to(&packet, c))
                    };
                }
            });
        }
        Ok(relay)
    }
}
/// In short steps, because macOS may end a sleep of 40 ms more than 60 ms late.
fn sleep_until(at: Instant) {
    while let Some(left) = at.checked_duration_since(Instant::now())
        && !left.is_zero()
    {
        thread::sleep(left.min(Duration::from_millis(1)));
    }
}
impl Drop for Relay {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

/// How the made-up traffic fared. Voice and events are judged at the server, so this is
/// the way up.
#[derive(Debug, Default)]
pub struct Outcome {
    pub voice_sent: u32,
    pub voice_in_time: u32,
    pub voice_arrived: u32,
    pub events_sent: u32,
    pub events_arrived: u32,
    /// Ages on arrival, in ascending order.
    voice_ages: Vec<Duration>,
    event_ages: Vec<Duration>,
    pub bulk_bytes: u64,
    /// What a recorder saw meanwhile.
    pub report: Report,
}
impl Outcome {
    fn age(ages: &[Duration], p: f64) -> Duration {
        let i = (ages.len().saturating_sub(1) as f64 * p) as usize;
        ages.get(i).copied().unwrap_or_default()
    }
    pub fn voice_age(&self, p: f64) -> Duration {
        Self::age(&self.voice_ages, p)
    }
    pub fn event_age(&self, p: f64) -> Duration {
        Self::age(&self.event_ages, p)
    }
}

fn channels() -> Vec<ChannelConfig> {
    vec![
        ChannelConfig::unordered(VOICE.0)
            .priority(0)
            .max_age(DEADLINE),
        ChannelConfig::reliable(EVENT.0).priority(1),
        ChannelConfig::reliable(BULK.0).priority(2),
    ]
}

/// A message of `len` bytes that tells when it was made.
fn message(len: usize, epoch: Instant) -> Vec<u8> {
    let mut m = vec![0; len];
    m[..8].copy_from_slice(&(epoch.elapsed().as_nanos() as u64).to_be_bytes());
    m
}

type Arrived = Arc<Mutex<Outcome>>;

fn runtime() -> io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
}

/// Receives and judges, and talks back so that the way down is used too.
async fn serve(
    mut socket: AsyncSocket,
    epoch: Instant,
    arrived: Arrived,
    stop: Arc<AtomicBool>,
) -> io::Result<()> {
    let mut client = None;
    let mut talk = tokio::time::interval(VOICE.2);
    while !stop.load(Relaxed) {
        let mut hear = |e: Event<'_>| match e {
            Event::Connected { conn, .. } => client = Some(conn),
            Event::Message {
                channel, payload, ..
            } => {
                let Ok(mut o) = arrived.lock() else { return };
                if channel == BULK.0 {
                    o.bulk_bytes += payload.len() as u64;
                    return;
                }
                let Some(made) = payload.first_chunk() else {
                    return;
                };
                let age = epoch
                    .elapsed()
                    .saturating_sub(Duration::from_nanos(u64::from_be_bytes(*made)));
                if channel == VOICE.0 {
                    o.voice_arrived += 1;
                    o.voice_in_time += u32::from(age <= DEADLINE);
                    o.voice_ages.push(age);
                } else {
                    o.events_arrived += 1;
                    o.event_ages.push(age);
                }
            }
            Event::Closed { .. } => client = None,
        };
        tokio::select! {
            _ = talk.tick() => {
                if let Some(id) = client {
                    // Voice that does not fit is not waited for.
                    let _ = socket.send(id, VOICE.0, &message(VOICE.1, epoch)).await;
                }
            }
            r = socket.recv(&mut hear) => r?,
        }
    }
    Ok(())
}

/// Sends for as long as the scenario is, and records what a user's app would.
async fn talk(
    scenario: &Scenario,
    mut socket: AsyncSocket,
    id: velark_native::ConnId,
    relay: &Relay,
    epoch: Instant,
    arrived: &Arrived,
) -> Result<(), Error> {
    let began = Instant::now();
    relay.began.get_or_init(|| began);
    let length = scenario.length();
    let limit = scenario.phases.iter().map(|p| p.rate).max().unwrap_or(0);
    // Twice what a limited line carries, so that it is full, as it was.
    let bulk_rate = (limit * 2).clamp(BULK_RATE, 2_000_000);
    let bulk_every = Duration::from_secs_f64(BULK.1 as f64 / bulk_rate as f64);
    let every = [VOICE.2, EVENT.2, bulk_every, SAMPLE];
    let mut due = [Duration::ZERO; 4];
    let mut recorder = Recorder::new();
    let mut closed = false;
    while !closed {
        let next = (0..4).min_by_key(|&i| due[i]).unwrap_or(0);
        if due[next] >= length {
            break;
        }
        let at = tokio::time::Instant::from_std(began + due[next]);
        tokio::select! {
            () = tokio::time::sleep_until(at) => {
                due[next] += every[next];
                // A send that does not fit is skipped: the report counts what waits.
                match next {
                    0 => {
                        arrived.lock().map_err(|_| "poisoned")?.voice_sent += 1;
                        let _ = socket.send(id, VOICE.0, &message(VOICE.1, epoch)).await;
                    }
                    1 => {
                        let m = message(EVENT.1, epoch);
                        if socket.send(id, EVENT.0, &m).await.is_ok() {
                            arrived.lock().map_err(|_| "poisoned")?.events_sent += 1;
                        }
                    }
                    2 => {
                        let queued = socket.endpoint().stats(id).map(|s| s.queued_bytes);
                        if queued.is_some_and(|n| n < BULK_WAITING) {
                            let _ = socket.send(id, BULK.0, &message(BULK.1, epoch)).await;
                        }
                    }
                    _ => {
                        if let Some(stats) = socket.endpoint().stats(id) {
                            recorder.sample(began.elapsed(), &stats, Route::SameComputer);
                        }
                    }
                }
            }
            r = socket.recv(|e| closed |= matches!(e, Event::Closed { .. })) => r?,
        }
    }
    // Time for the last repairs.
    let end = tokio::time::Instant::now() + Duration::from_secs(1);
    while let Ok(r) = tokio::time::timeout_at(end, socket.recv(|_| {})).await {
        r?;
    }
    arrived.lock().map_err(|_| "poisoned")?.report = recorder.report();
    Ok(())
}

/// Runs the traffic through the scenario, in real time.
pub fn run(scenario: &Scenario) -> Result<Outcome, Error> {
    if scenario.phases.is_empty() {
        return Err("the report has nothing to replay".into());
    }
    let epoch = Instant::now();
    let arrived = Arrived::default();
    let stop = Arc::new(AtomicBool::new(false));
    let (me, server) = (Identity::generate()?, Identity::generate()?);
    let (allowed, key) = (me.public(), server.public());
    let (tell, address) = mpsc::channel();
    let serving = {
        let (arrived, stop) = (arrived.clone(), stop.clone());
        thread::spawn(move || -> io::Result<()> {
            runtime()?.block_on(async {
                let config = Config::new(server, channels()).allow(allowed);
                let local = SocketAddr::from(([127, 0, 0, 1], 0));
                let socket = AsyncSocket::listen(local, config).await?;
                let _ = tell.send(socket.local_addr()?);
                serve(socket, epoch, arrived, stop).await
            })
        })
    };
    let relay = Relay::start(address.recv()?, Arc::new(scenario.clone()))?;
    let result = runtime()?.block_on(async {
        let local = SocketAddr::from(([127, 0, 0, 1], 0));
        let config = Config::new(me, channels());
        let (socket, id) = AsyncSocket::connect(local, relay.addr, key, config).await?;
        talk(scenario, socket, id, &relay, epoch, &arrived).await
    });
    stop.store(true, Relaxed);
    serving.join().map_err(|_| "the server panicked")??;
    result?;
    let mut outcome = std::mem::take(&mut *arrived.lock().map_err(|_| "poisoned")?);
    outcome.voice_ages.sort_unstable();
    outcome.event_ages.sort_unstable();
    Ok(outcome)
}

/// The main figures of a stretch of a report.
#[derive(Debug, Default, Clone, Copy)]
pub struct Totals {
    pub rtt_ms: f64,
    /// In a hundred.
    pub loss: f64,
    pub stall_ms: u64,
    pub dropped: u64,
}
pub fn totals(report: &Report, from_s: u32, to_s: u32) -> Totals {
    let mut t = Totals::default();
    let (mut rtt, mut samples, mut sent, mut lost) = (0u64, 0u64, 0u64, 0u64);
    for w in &report.windows {
        if w.from_s >= from_s && w.from_s < to_s {
            rtt += u64::from(w.rtt_ms) * u64::from(w.samples);
            samples += u64::from(w.samples);
            sent += u64::from(w.sent);
            lost += u64::from(w.lost);
            t.stall_ms += u64::from(w.stall_ms);
            t.dropped += u64::from(w.dropped);
        }
    }
    t.rtt_ms = rtt as f64 / samples.max(1) as f64;
    t.loss = lost as f64 * 100.0 / sent.max(1) as f64;
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    fn phase(secs: u64, one_way_ms: u64) -> Phase {
        Phase {
            len: Duration::from_secs(secs),
            one_way: Duration::from_millis(one_way_ms),
            ..Phase::default()
        }
    }

    /// Sends a packet every millisecond into the model, on a clock of its own.
    fn through(phase: Phase) -> Vec<Option<Duration>> {
        let scenario = Arc::new(Scenario {
            phases: vec![phase],
            ..Scenario::default()
        });
        let mut way = Direction::new(scenario, true);
        (0..100_000)
            .map(|i| way.take(Duration::from_millis(i), 972))
            .collect()
    }

    #[test]
    fn the_relay_loses_and_limits_as_told() {
        let lost = |got: &[Option<Duration>]| {
            got.iter().filter(|p| p.is_none()).count() as f64 / got.len() as f64
        };
        let mut p = phase(100, 20);
        p.loss = 0.1;
        assert!((0.09..0.11).contains(&lost(&through(p))));
        p.burst_share = 1.0;
        p.burst = Duration::from_millis(80);
        let got = through(p);
        assert!((0.07..0.13).contains(&lost(&got)), "{}", lost(&got));
        let runs = got
            .windows(2)
            .filter(|w| w[0].is_some() && w[1].is_none())
            .count();
        assert!((80..200).contains(&runs), "{runs} outages in 100 s");
        // 1000 bytes with headers every ms into 500 000 a second: half gets through.
        let mut p = phase(100, 20);
        (p.rate, p.queue) = (500_000, 50_000);
        let got = through(p);
        assert!((0.48..0.52).contains(&lost(&got)), "{}", lost(&got));
        let last = got.iter().rev().find_map(|&p| p).unwrap();
        // The full queue of 0.1 s and the path.
        let waited = last - Duration::from_millis(99_999);
        assert!((100..140).contains(&waited.as_millis()), "{waited:?}");
    }

    #[test]
    fn the_worst_stretch_is_picked_and_stays_short() {
        let mut report = Report::default();
        for i in 0..300 {
            report.windows.push(Window {
                from_s: i,
                secs: 1,
                samples: 4,
                rtt_ms: 40,
                floor_ms: 40,
                sent: 100,
                lost: if (200..210).contains(&i) { 30 } else { 0 },
                stalls: u32::from(i == 205),
                stall_ms: if i == 205 { 800 } else { 0 },
                ..Window::default()
            });
        }
        let mut calm = report.clone();
        calm.windows.truncate(100);
        assert_eq!(
            Scenario::from_report(&calm, 30).length(),
            Duration::from_secs(30)
        );
        let s = Scenario::from_report(&report, 30);
        assert_eq!(s.length(), Duration::from_secs(30));
        assert!(s.from_s <= 200 && s.to_s >= 210, "{}..{}", s.from_s, s.to_s);
        assert_eq!(s.stops.len(), 1);
        // A window longer than what was asked for is cut.
        report.windows = vec![Window {
            secs: u32::MAX,
            samples: 1,
            rtt_ms: u32::MAX,
            stalls: u32::MAX,
            stall_ms: u32::MAX,
            sent: 1,
            lost: u32::MAX,
            ..Window::default()
        }];
        let s = Scenario::from_report(&report, 30);
        assert_eq!(s.length(), Duration::from_secs(30));
        assert!(s.stops.len() <= 5);
    }

    /// `cargo test --release -p velark-report -- --ignored --nocapture accuracy`
    #[test]
    #[ignore = "takes minutes and prints a table"]
    fn accuracy() {
        let ms = Duration::from_millis;
        let base = phase(20, 40);
        let shaky = Phase {
            jitter: ms(30),
            ..base
        };
        let steady = Phase { loss: 0.05, ..base };
        let bursts = Phase {
            loss: 0.08,
            burst_share: 1.0,
            burst: ms(100),
            ..base
        };
        let full = Phase {
            rate: 80_000,
            queue: 40_000,
            ..base
        };
        let one = |p: Phase| Scenario {
            phases: vec![p],
            ..Scenario::default()
        };
        let stops = Scenario {
            stops: vec![(ms(5000), ms(6500)), (ms(12_000), ms(13_000))],
            ..one(base)
        };
        println!(
            "| network | run | rtt ms | lost % | stopped ms | voice in time % | voice p99 ms | events p99 ms | findings |"
        );
        let only = std::env::var("ONLY").unwrap_or_default();
        for (name, original) in [
            ("80 ms rtt", one(base)),
            ("jitter 30 ms", one(shaky)),
            ("5 % steady loss", one(steady)),
            ("8 % in 100 ms bursts", one(bursts)),
            ("upload limited to 80 KB/s", one(full)),
            ("two stops, 1.5 and 1 s", stops),
        ] {
            if !name.contains(&only) {
                continue;
            }
            let first = run(&original).unwrap();
            let report = Report::from_text(&first.report.to_text()).unwrap();
            let second = run(&Scenario::from_report(&report, SECONDS)).unwrap();
            for (which, o) in [("original", &first), ("replay", &second)] {
                let t = totals(&o.report, 0, u32::MAX);
                let kinds: Vec<_> = crate::explain(&o.report).iter().map(|f| f.kind).collect();
                println!(
                    "| {name} | {which} | {:.0} | {:.1} | {} | {:.1} | {} | {} | {kinds:?} |",
                    t.rtt_ms,
                    t.loss,
                    t.stall_ms,
                    f64::from(o.voice_in_time) * 100.0 / f64::from(o.voice_sent),
                    o.voice_age(0.99).as_millis(),
                    o.event_age(0.99).as_millis(),
                );
            }
            if std::env::var("SHOW").is_ok_and(|s| name.contains(&s)) {
                println!("{}", first.report.to_text());
                for f in crate::explain(&first.report) {
                    println!("{}: {}", f.headline, f.evidence);
                }
            }
        }
    }

    /// Records under a known network, sends the report through its text, and plays it.
    /// The bounds are wide, for a busy machine.
    #[test]
    fn a_replay_is_like_what_was_recorded() {
        let mut p = phase(8, 40);
        p.loss = 0.05;
        let original = Scenario {
            phases: vec![p],
            ..Scenario::default()
        };
        let first = run(&original).unwrap();
        let report = Report::from_text(&first.report.to_text()).unwrap();
        let again = Scenario::from_report(&report, SECONDS);
        let second = run(&again).unwrap();
        for (name, o) in [("original", &first), ("replay", &second)] {
            let t = totals(&o.report, 0, u32::MAX);
            assert!((70.0..300.0).contains(&t.rtt_ms), "{name}: {t:?}");
            assert!((1.0..12.0).contains(&t.loss), "{name}: {t:?}");
            let in_time = f64::from(o.voice_in_time) / f64::from(o.voice_sent);
            assert!(in_time > 0.5, "{name}: {in_time}");
        }
    }
}
