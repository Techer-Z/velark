//! The recap of what was said while the user was away: a thread that has it made, and the
//! card that shows it. All of it stays in memory, and goes with the room or a press.
use crate::{
    app::{CARD, GREEN, QUIET, RED, main_button},
    engine::Wake,
};
use eframe::egui::{Align2, Button, Frame, RichText, ScrollArea, Ui, Window, vec2};
use std::{
    collections::HashMap,
    fmt::Write,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::Duration,
};
use velark_recap::{
    Gap, Limits, MODELS, Model, ModelSpec, Point, Recap, Speech, Transcript, Why, fetch, recap,
};
use velark_voice::{
    away::{Heard, Recorder},
    files::size_text,
};

/// Frames that may wait while the model is read from the disk: a minute of two people.
const MOST_WAITING: usize = 6000;

/// What the thread has to say.
pub enum News {
    /// We are back, and the last of it is being written down.
    Preparing,
    Made(Box<Made>),
    /// This person does not want to be in what was made.
    Forget(String),
    Failed(String),
}

pub struct Made {
    pub recap: Recap,
    pub transcript: Transcript,
    /// How long it covers, and when nobody was heard as the connection was gone.
    pub length: Duration,
    pub offline: Vec<(Duration, Duration)>,
}
impl Made {
    /// Take somebody out who said no afterwards.
    fn forget(&mut self, me: &str, name: &str) {
        self.transcript.lines.retain(|l| l.speaker != name);
        self.transcript.gaps.retain(|g| g.speaker != name);
        self.recap = recap(&self.transcript, me);
    }

    /// As text, to keep it.
    pub fn text(&self) -> String {
        let mut text = format!("While you were away ({})\n", clock(self.length));
        for (title, points) in self.sections() {
            let _ = write!(text, "\n{title}\n");
            for point in points {
                let _ = writeln!(text, "- {}", self.point(&point));
            }
        }
        text.push_str("\nEverything that was said\n");
        for line in &self.transcript.lines {
            let _ = writeln!(text, "{}  {}: {}", clock(line.at), line.speaker, line.text);
        }
        for gap in self.missing() {
            let _ = writeln!(text, "{gap}");
        }
        text
    }

    fn sections(&self) -> Vec<(&'static str, Vec<Point>)> {
        let recap = &self.recap;
        let to_do = recap.to_do.iter().map(|task| {
            let mut what = task.what.clone();
            if let Some(who) = &task.who {
                what.text = format!("For {who}. {}", what.text);
            }
            what
        });
        let all = [
            ("Said to or about you", recap.mentions.clone()),
            ("Decided", recap.decisions.clone()),
            ("To do", to_do.collect()),
            ("Questions", recap.questions.clone()),
            ("Main points", recap.main_points.clone()),
        ];
        all.into_iter().filter(|(_, p)| !p.is_empty()).collect()
    }
    /// With when it was said. Who said it is in the text.
    fn point(&self, point: &Point) -> String {
        let line = point
            .lines
            .first()
            .and_then(|n| self.transcript.lines.get(*n));
        match line {
            Some(line) => format!("{} ({})", point.text, clock(line.at)),
            None => point.text.clone(),
        }
    }
    fn missing(&self) -> Vec<String> {
        let mut all: Vec<_> = self
            .offline
            .iter()
            .map(|(from, to)| {
                let (from, to) = (clock(*from), clock(*to));
                format!("{from} to {to}: you had no connection, so nothing is known.")
            })
            .collect();
        all.extend(self.transcript.gaps.iter().map(|gap| {
            let Gap {
                speaker,
                from,
                to,
                why,
                ..
            } = gap;
            let why = match why {
                Why::TooSlow => "this computer could not keep up",
                Why::Failed => "it could not be written down",
                Why::TooMuch => "it was too much",
            };
            format!(
                "{} to {}: {speaker} is missing, {why}.",
                clock(*from),
                clock(*to)
            )
        }));
        all
    }
}
fn clock(at: Duration) -> String {
    format!("{}:{:02}", at.as_secs() / 60, at.as_secs() % 60)
}

/// The model that recaps are made with.
pub fn model() -> &'static ModelSpec {
    &MODELS[0]
}
pub fn model_size() -> u64 {
    model().files.iter().map(|file| file.bytes).sum()
}
/// Whether it seems to be there. Reading all of it would take a moment, and is done before
/// it is used.
pub fn has_model(folder: &Path) -> bool {
    model().files.iter().all(|file| {
        let there = folder.join(file.name).metadata();
        there.is_ok_and(|there| there.len() == file.bytes)
    })
}

/// The model on this computer, or on its way here.
pub struct Store {
    pub folder: PathBuf,
    coming: Option<Receiver<Result<(), String>>>,
    trouble: Option<String>,
}
impl Store {
    pub fn new(folder: PathBuf) -> Self {
        Self {
            folder,
            coming: None,
            trouble: None,
        }
    }
    /// A button to get it from its makers, unless it is there. Nothing is fetched without
    /// a press.
    pub fn offer(&mut self, ui: &mut Ui, wake: &Wake) {
        if let Some(done) = self.coming.as_ref().and_then(|c| c.try_recv().ok()) {
            self.coming = None;
            self.trouble = done.err();
        }
        if self.coming.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Getting the speech model");
            });
            return;
        }
        if has_model(&self.folder) {
            return;
        }
        if let Some(trouble) = &self.trouble {
            ui.colored_label(RED, trouble);
        }
        let size = size_text(model_size());
        let button = ui
            .add(Button::new(format!("Get recaps ({size})")).wrap())
            .on_hover_text(format!(
                "With a speech model, this computer writes down what is said while you are \
                 away. It comes from huggingface.co. {}. No sound ever leaves your computer.",
                model().licence
            ));
        if button.clicked() {
            let (done, result) = mpsc::channel();
            let (folder, wake) = (self.folder.clone(), wake.clone());
            thread::spawn(move || {
                let _ = done.send(fetch(model(), &folder).map_err(|e| e.to_string()));
                wake();
            });
            (self.coming, self.trouble) = (Some(result), None);
        }
    }
}

/// A recorder for the call, and where its news comes from.
pub fn start(folder: PathBuf, me: String, wake: Wake) -> (Recorder, Receiver<News>) {
    start_with(
        move || Model::open(&folder).map_err(|e| e.to_string()),
        me,
        wake,
    )
}
fn start_with<S: Speech + 'static>(
    open: impl FnMut() -> Result<S, String> + Send + 'static,
    me: String,
    wake: Wake,
) -> (Recorder, Receiver<News>) {
    let (send, heard) = mpsc::channel();
    let (tell, news) = mpsc::channel();
    let waiting = Arc::new(AtomicUsize::new(0));
    let left = waiting.clone();
    thread::spawn(move || {
        let maker = Maker {
            open,
            me,
            tell,
            wake,
            names: HashMap::new(),
            now: None,
        };
        maker.run(&heard, &left);
    });
    let recorder = Recorder(Arc::new(move |heard| {
        // What people want is never dropped, only sound that there is no room for.
        if matches!(heard, Heard::Voice { .. }) {
            if waiting.load(Ordering::Relaxed) >= MOST_WAITING {
                return;
            }
            waiting.fetch_add(1, Ordering::Relaxed);
        }
        let _ = send.send(heard);
    }));
    (recorder, news)
}

struct Maker<O> {
    open: O,
    me: String,
    tell: Sender<News>,
    wake: Wake,
    /// The recorder knows people by number.
    names: HashMap<String, u64>,
    now: Option<(velark_recap::Recorder, Vec<(Duration, Duration)>)>,
}
impl<S: Speech + 'static, O: FnMut() -> Result<S, String>> Maker<O> {
    fn tell(&self, news: News) {
        let _ = self.tell.send(news);
        (self.wake)();
    }
    fn number(&mut self, name: String) -> u64 {
        let next = self.names.len() as u64;
        *self.names.entry(name).or_insert(next)
    }
    fn run(mut self, heard: &Receiver<Heard>, waiting: &AtomicUsize) {
        for heard in heard {
            match heard {
                Heard::Began => {
                    self.now = None;
                    match (self.open)() {
                        Ok(speech) => {
                            let recorder = velark_recap::Recorder::new(Limits::default(), speech);
                            self.now = Some((recorder, vec![]));
                        }
                        Err(why) => self.tell(News::Failed(why)),
                    }
                }
                Heard::Voice { name, at, sound } => {
                    waiting.fetch_sub(1, Ordering::Relaxed);
                    let number = self.number(name.clone());
                    if let Some((recorder, _)) = &mut self.now {
                        recorder.push(number, &name, at, &sound[..]);
                    }
                }
                Heard::Forget(name) => {
                    let number = self.number(name.clone());
                    if let Some((recorder, _)) = &mut self.now {
                        recorder.forget(number);
                    } else {
                        self.tell(News::Forget(name));
                    }
                }
                Heard::Gap { from, to } => {
                    if let Some((_, offline)) = &mut self.now {
                        offline.push((from, to));
                    }
                }
                Heard::Over { at } => {
                    let Some((recorder, offline)) = self.now.take() else {
                        continue;
                    };
                    self.tell(News::Preparing);
                    let transcript = recorder.finish();
                    let made = Made {
                        recap: recap(&transcript, &self.me),
                        transcript,
                        length: at,
                        offline,
                    };
                    self.tell(News::Made(Box::new(made)));
                }
            }
        }
    }
}
/// What there is to see of it.
#[derive(Default)]
pub enum Shown {
    #[default]
    Nothing,
    Preparing,
    Made(Box<Made>),
    Failed(String),
}
impl Shown {
    /// `me` is the name of the user.
    pub fn news(&mut self, news: News, me: &str) {
        match news {
            News::Preparing => *self = Self::Preparing,
            News::Made(made) => *self = Self::Made(made),
            News::Failed(why) => *self = Self::Failed(why),
            News::Forget(name) => {
                if let Self::Made(made) = self {
                    made.forget(me, &name);
                }
            }
        }
    }

    pub fn show(&mut self, ui: &mut Ui) {
        let mut close = false;
        if matches!(self, Self::Nothing) {
            return;
        }
        Window::new("While you were away")
            .collapsible(true)
            .resizable(true)
            .default_size(vec2(480.0, 420.0))
            .anchor(Align2::CENTER_CENTER, vec2(100.0, 20.0))
            .show(ui.ctx(), |ui| match self {
                Self::Nothing => {}
                Self::Preparing => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Preparing the recap");
                    });
                }
                Self::Failed(why) => {
                    ui.colored_label(RED, format!("There is no recap: {why}"));
                    close = ui.button("Close").clicked();
                }
                Self::Made(made) => {
                    ui.horizontal(|ui| {
                        if main_button(ui, true, "Copy it all") {
                            ui.ctx().copy_text(made.text());
                        }
                        close = ui.button("Delete the recap").clicked();
                    });
                    ui.label(
                        RichText::new(
                            "Made on this computer and kept nowhere. It can mishear, so ask \
                             before you rely on it.",
                        )
                        .color(QUIET),
                    );
                    ScrollArea::vertical().show(ui, |ui| show_made(ui, made));
                }
            });
        if close {
            *self = Self::Nothing;
        }
    }
}
fn show_made(ui: &mut Ui, made: &Made) {
    let sections = made.sections();
    if made.transcript.lines.is_empty() {
        ui.label("Nobody who may be in it said anything.");
    } else if sections.is_empty() {
        ui.label("Nothing stood out. Everything that was said is below.");
    }
    for (title, points) in sections {
        ui.add_space(8.0);
        ui.label(RichText::new(title).strong().color(GREEN));
        for point in points {
            let shown = ui.label(format!("• {}", made.point(&point)));
            // What was said around it tells more than the sentence alone.
            shown.on_hover_ui(|ui| {
                let around = point.lines.first().copied().unwrap_or(0).saturating_sub(2);
                for line in made.transcript.lines.iter().skip(around).take(5) {
                    ui.label(format!("{}: {}", line.speaker, line.text));
                }
            });
        }
    }
    ui.add_space(8.0);
    for gap in made.missing() {
        ui.label(RichText::new(gap).color(QUIET));
    }
    if !made.transcript.lines.is_empty() {
        ui.collapsing("Everything that was said", |ui| {
            Frame::new().fill(CARD).inner_margin(8).show(ui, |ui| {
                for line in &made.transcript.lines {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(clock(line.at)).monospace().color(QUIET));
                        ui.label(RichText::new(&line.speaker).strong());
                        ui.label(&line.text);
                    });
                }
            });
        });
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use velark_voice::sound::{FRAME, RATE};

    /// Writes down the same whatever it hears.
    struct Fake(&'static str);
    impl Speech for Fake {
        fn transcribe(&mut self, _: &[f32]) -> Result<velark_recap::Heard, velark_recap::Error> {
            Ok(velark_recap::Heard {
                text: self.0.into(),
                doubtful: false,
                english: true,
            })
        }
    }
    pub fn fake(text: &'static str, me: &str) -> (Recorder, Receiver<News>) {
        start_with(move || Ok(Fake(text)), me.into(), Arc::new(|| {}))
    }
    /// A second of voice and a second of silence.
    fn talk(recorder: &Recorder, name: &str, from: u64) {
        for n in 0..100 {
            let loud = if n < 50 { 8000.0 } else { 0.0 };
            let tone = |i| ((((n * FRAME + i) as f32) * 0.05).sin() * loud) as i16;
            (recorder.0)(Heard::Voice {
                name: name.into(),
                at: Duration::from_millis(from + 20 * n as u64),
                sound: Box::new(std::array::from_fn(tone)),
            });
        }
    }
    fn made(news: &Receiver<News>) -> Made {
        loop {
            match news.recv_timeout(Duration::from_secs(20)).unwrap() {
                News::Preparing => {}
                News::Made(made) => return *made,
                News::Failed(why) => panic!("{why}"),
                News::Forget(name) => panic!("{name}"),
            }
        }
    }

    #[test]
    fn what_was_said_comes_back_and_who_says_no_goes_out_again() {
        let (recorder, news) = fake("We decided to meet on Friday, ann.", "ann");
        (recorder.0)(Heard::Began);
        talk(&recorder, "ben", 0);
        talk(&recorder, "eve", 3000);
        let gap = (Duration::from_secs(60), Duration::from_secs(75));
        let (from, to) = gap;
        (recorder.0)(Heard::Gap { from, to });
        let at = Duration::from_secs(90);
        (recorder.0)(Heard::Over { at });
        let mut shown = Shown::Nothing;
        shown.news(News::Made(Box::new(made(&news))), "ann");
        let text_of = |shown: &Shown| match shown {
            Shown::Made(made) => made.text(),
            _ => String::new(),
        };
        let text = text_of(&shown);
        assert!(text.contains("Decided"), "{text}");
        assert!(text.contains("ben") && text.contains("eve"), "{text}");
        assert!(
            text.contains("Friday") && text.contains("1:00 to 1:15"),
            "{text}"
        );
        // Afterwards as well.
        (recorder.0)(Heard::Forget("ben".into()));
        let forget = news.recv_timeout(Duration::from_secs(20)).unwrap();
        shown.news(forget, "ann");
        let text = text_of(&shown);
        assert!(!text.contains("ben") && text.contains("eve"), "{text}");
        // The next absence begins with nothing.
        (recorder.0)(Heard::Began);
        (recorder.0)(Heard::Over { at });
        assert!(made(&news).transcript.lines.is_empty());
    }

    /// With the real model and real sound: `VELARK_SPEECH` is the folder of the model, and
    /// `VELARK_WAV` a recording with the `RATE` of a call, 24 kHz, with 16 bits and one channel.
    #[test]
    #[ignore = "needs a model and a recording"]
    fn real_speech_makes_a_recap() {
        let folder = |name| PathBuf::from(std::env::var_os(name).unwrap());
        assert!(has_model(&folder("VELARK_SPEECH")));
        let wav = std::fs::read(folder("VELARK_WAV")).unwrap();
        let rate = u32::from_le_bytes(wav[24..28].try_into().unwrap());
        assert_eq!(rate, RATE, "another rate would sound too high or too low");
        let sound: Vec<_> = wav[44..]
            .chunks_exact(2)
            .map(|s| i16::from_le_bytes([s[0], s[1]]))
            .collect();
        let me = "Priya".to_owned();
        let (recorder, news) = start(folder("VELARK_SPEECH"), me, Arc::new(|| {}));
        (recorder.0)(Heard::Began);
        let mut at = Duration::ZERO;
        for frame in sound.chunks_exact(FRAME) {
            (recorder.0)(Heard::Voice {
                name: "Alex".into(),
                at,
                sound: Box::new(std::array::from_fn(|i| frame[i])),
            });
            at += Duration::from_millis(20);
            // Five times as fast as somebody speaks.
            thread::sleep(Duration::from_millis(4));
        }
        (recorder.0)(Heard::Over { at });
        let made = made(&news);
        println!("{}", made.text());
        assert!(made.transcript.lines.len() > 3);
    }

    #[test]
    fn a_model_that_cannot_be_read_is_said_and_costs_no_memory() {
        let none = || Err::<Fake, _>("no model".to_owned());
        let (recorder, news) = start_with(none, "ann".into(), Arc::new(|| {}));
        (recorder.0)(Heard::Began);
        for from in 0..200 {
            talk(&recorder, "ben", from * 2000);
        }
        assert!(matches!(news.recv(), Ok(News::Failed(why)) if why == "no model"));
        (recorder.0)(Heard::Over { at: Duration::ZERO });
    }
}
