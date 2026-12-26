//! Picks from a transcript what who was away should read first. No language model: every
//! entry is a sentence that was said, so nothing is made up, but things said in other words
//! than the ones looked for are missed. English; of other languages only the main points.
use crate::{Line, Transcript, clean::plain};
use std::{
    collections::{HashMap, HashSet},
    fmt,
};

/// A sentence that was said.
#[derive(Clone)]
pub struct Point {
    pub text: String,
    /// The lines of the transcript it is from.
    pub lines: Vec<usize>,
}

#[derive(Clone)]
pub struct Task {
    pub what: Point,
    /// Who is to do it, if the words say so.
    pub who: Option<String>,
}

#[derive(Clone, Default)]
pub struct Recap {
    pub decisions: Vec<Point>,
    pub to_do: Vec<Task>,
    pub questions: Vec<Point>,
    pub mentions: Vec<Point>,
    pub main_points: Vec<Point>,
    /// Most of it was not English, so only main points were looked for.
    pub other_language: bool,
}

// By hand, so that what was said cannot get into a log.
impl fmt::Debug for Point {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Point of lines {:?}", self.lines)
    }
}
impl fmt::Debug for Task {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Task of lines {:?}", self.what.lines)
    }
}
impl fmt::Debug for Recap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (d, t, q) = (self.decisions.len(), self.to_do.len(), self.questions.len());
        write!(f, "Recap of {d} decisions, {t} tasks, {q} questions")
    }
}

/// Entries of each kind, the newest.
const MOST: usize = 30;
const MOST_MAIN: usize = 7;

const DECIDED: &[&str] = &[
    "we decided",
    "weve decided",
    "we have decided",
    "it is decided",
    "its decided",
    "the decision is",
    "lets go with",
    "were going with",
    "we are going with",
    "well go with",
    "we will go with",
    "were going to go with",
    "we agreed",
    "we are agreed",
    "so its agreed",
    "lets do that",
    "lets stick with",
    "we will stick with",
    "well stick with",
    "the plan is",
    "we are not going to",
    "were not going to",
];
const NOT_DECIDED: &[&str] = &[
    "not decided",
    "havent decided",
    "undecided",
    "before we decided",
    "if we",
    "should we",
    "not agreed",
    "havent agreed",
];
/// Who says these takes a task upon themselves.
const I_WILL: &[&str] = &[
    "ill",
    "i will",
    "i can take",
    "im going to",
    "i am going to",
    "im gonna",
    "let me",
    "i can do",
    "i can send",
    "i can write",
];
/// And these are no task.
const NO_TASK: &[&str] = &[
    "ill be back",
    "ill be right",
    "ill see you",
    "ill be honest",
    "ill be there",
    "i will be back",
    "let me know",
    "let me think",
    "let me see",
    "ill say",
    "i dont think",
    "im going to be",
    "i will be",
    "ill be",
    "can you hear",
    "can you see",
    "could you repeat",
    "can you repeat",
];
const SOMEBODY_MUST: &[&str] = &[
    "we need to",
    "we have to",
    "needs to be",
    "has to be",
    "action item",
    "someone needs to",
    "somebody needs to",
    "we should",
    "dont forget to",
    "can you",
    "could you",
    "would you",
];
/// After a name these give them a task.
const AFTER_NAME: &[&str] = &[
    "will",
    "can you",
    "could you",
    "would you",
    "please",
    "is going to",
    "needs to",
    "you will",
    "youll",
    "should",
    "has to",
];
const FILLERS: &[&str] = &[
    "um", "uh", "er", "erm", "hmm", "mm", "mhm", "yeah", "yep", "yes", "no", "okay", "ok", "so",
    "well", "and", "but", "right", "alright", "like", "oh", "ah",
];
const COMMON: &[&str] = &[
    "the", "a", "an", "and", "or", "but", "if", "then", "so", "to", "of", "in", "on", "at", "for",
    "with", "from", "by", "as", "is", "are", "was", "were", "be", "been", "am", "it", "its",
    "this", "that", "these", "those", "there", "here", "i", "you", "we", "they", "he", "she", "me",
    "us", "them", "my", "your", "our", "their", "do", "does", "did", "have", "has", "had", "will",
    "would", "can", "could", "should", "not", "no", "yes", "just", "like", "really", "think",
    "know", "going", "get", "got", "some", "one", "thing", "things", "yeah", "okay", "what",
    "when", "how", "why", "who", "which", "about", "up", "out", "all", "also", "very", "well",
    "im", "ill", "dont", "thats", "lets", "were", "weve", "good", "see", "want", "now", "more",
    "than", "into", "over", "because", "maybe", "much", "too", "thank", "thanks",
];

struct Sentence<'a> {
    line: usize,
    speaker: &'a str,
    text: &'a str,
    /// Small letters, no marks.
    said: String,
    question: bool,
    english: bool,
}

/// Whether `said` has `words` as whole words.
fn has(said: &str, words: &str) -> bool {
    format!(" {said} ").contains(&format!(" {words} "))
}
fn any(said: &str, of: &[&str]) -> bool {
    of.iter().any(|w| has(said, w))
}

/// Cut after `.`, `?` and `!`, but not inside 2.5 or velark.org.
fn sentences(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let end = rest
            .char_indices()
            .find(|&(i, c)| {
                matches!(c, '.' | '?' | '!' | '。' | '？')
                    && rest[i + c.len_utf8()..]
                        .chars()
                        .next()
                        .is_none_or(char::is_whitespace)
            })
            .map_or(rest.len(), |(i, c)| i + c.len_utf8());
        let (one, more) = rest.split_at(end);
        rest = more.trim_start();
        Some(one.trim())
    })
}

/// Without the words people start with.
fn trimmed(text: &str) -> &str {
    let mut text = text.trim();
    while let Some((first, rest)) = text.split_once(' ') {
        if !FILLERS.contains(&plain(first).as_str()) || rest.split_whitespace().count() < 3 {
            break;
        }
        text = rest.trim_start();
    }
    text
}

fn point(s: &Sentence) -> Point {
    let mut text = trimmed(s.text).to_string();
    if let Some(first) = text.chars().next() {
        text.replace_range(..first.len_utf8(), &first.to_uppercase().to_string());
    }
    Point {
        text: format!("{}: {text}", s.speaker),
        lines: vec![s.line],
    }
}

/// Words that carry meaning.
fn content(said: &str) -> HashSet<&str> {
    said.split(' ')
        .filter(|w| w.chars().count() > 2 && !COMMON.contains(w) && !FILLERS.contains(w))
        .collect()
}

/// Keeps the newest, and not the same twice.
fn add<T>(list: &mut Vec<T>, seen: &mut HashSet<String>, said: &str, entry: T) {
    if seen.insert(said.to_string()) {
        list.push(entry);
        if list.len() > MOST {
            list.remove(0);
        }
    }
}

/// Who is to do what `s` says, if it is a task.
fn task(s: &Sentence, names: &[(String, &str)]) -> Option<Option<String>> {
    let said = &s.said;
    if any(said, NO_TASK) {
        return None;
    }
    for (name, full) in names {
        let given = AFTER_NAME.iter().any(|w| has(said, &format!("{name} {w}")))
            || has(said, &format!("can {name}"))
            || has(said, &format!("could {name}"));
        if given {
            return Some(Some((*full).to_string()));
        }
    }
    if any(said, I_WILL) && !s.question {
        return Some(Some(s.speaker.to_string()));
    }
    any(said, SOMEBODY_MUST).then_some(None)
}

/// A recap for `my_name` of what is in `transcript`.
pub fn recap(transcript: &Transcript, my_name: &str) -> Recap {
    let lines: &[Line] = &transcript.lines;
    let all: Vec<Sentence> = lines
        .iter()
        .enumerate()
        .flat_map(|(line, l)| {
            sentences(&l.text).map(move |text| Sentence {
                line,
                speaker: &l.speaker,
                text,
                said: plain(&text.replace(['\'', '’'], "")),
                question: text.ends_with('?') || text.ends_with('？'),
                english: l.english,
            })
        })
        .collect();

    // Names to know a task by: who spoke and who is away, whole and first.
    let mut names: Vec<(String, &str)> = Vec::new();
    for full in lines.iter().map(|l| l.speaker.as_str()).chain([my_name]) {
        let whole = plain(full);
        for name in [whole.split(' ').next().unwrap_or_default(), &whole] {
            if name.chars().count() > 1
                && !COMMON.contains(&name)
                && !names.iter().any(|n| n.0 == name)
            {
                names.push((name.to_string(), full));
            }
        }
    }
    let mine = plain(my_name);
    let my_first = mine.split(' ').next().unwrap_or_default();

    let english = lines.iter().filter(|l| l.english).count();
    let other_language = english * 2 < lines.len();
    let mut recap = Recap {
        other_language,
        ..Recap::default()
    };
    let mut seen: [HashSet<String>; 4] = Default::default();
    let mut used = HashSet::new();
    for (i, s) in all.iter().enumerate() {
        let words = s.said.split(' ').filter(|w| !FILLERS.contains(w)).count();
        if !s.english || words < 2 {
            continue;
        }
        if !my_first.is_empty() && has(&s.said, my_first) {
            add(&mut recap.mentions, &mut seen[0], &s.said, point(s));
        }
        if words < 3 {
            continue;
        }
        if s.question {
            add(&mut recap.questions, &mut seen[1], &s.said, point(s));
        }
        if !s.question && any(&s.said, DECIDED) && !any(&s.said, NOT_DECIDED) {
            let mut decision = point(s);
            // "Let's do that" says nothing without what was said before.
            if content(&s.said).len() < 2
                && let Some(before) = i.checked_sub(1).map(|b| &all[b])
            {
                decision.text = format!("{} / {}", point(before).text, decision.text);
                decision.lines = vec![before.line, s.line];
                decision.lines.dedup();
            }
            add(&mut recap.decisions, &mut seen[2], &s.said, decision);
            used.insert(i);
        }
        if let Some(who) = task(s, &names) {
            let what = point(s);
            add(&mut recap.to_do, &mut seen[3], &s.said, Task { what, who });
            used.insert(i);
        }
    }

    // The main points: sentences with the words that come up most.
    let mut often: HashMap<&str, f32> = HashMap::new();
    for s in &all {
        for word in content(&s.said) {
            *often.entry(word).or_default() += 1.0;
        }
    }
    let mut ranked: Vec<(f32, usize)> = all
        .iter()
        .enumerate()
        .filter(|(i, s)| !used.contains(i) && !s.question)
        .filter_map(|(i, s)| {
            let words = content(&s.said);
            // Scripts without spaces give one long word.
            let enough = if s.english {
                s.said.split(' ').count() >= 5 && words.len() >= 3
            } else {
                s.text.chars().count() >= 12
            };
            let weight: f32 = words.iter().map(|w| often[w]).sum();
            enough.then(|| (weight / (words.len().max(1) as f32).sqrt(), i))
        })
        .collect();
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut chosen: Vec<usize> = Vec::new();
    // Fewer of a short call, or it is only the transcript again.
    let most = (all.len() / 3).clamp(1, MOST_MAIN);
    for (_, i) in ranked {
        if chosen.len() >= most {
            break;
        }
        let words = content(&all[i].said);
        let alike = chosen.iter().any(|&c| {
            let other = content(&all[c].said);
            words.intersection(&other).count() * 2 > words.len().min(other.len()).max(1)
        });
        if !alike {
            chosen.push(i);
        }
    }
    chosen.sort_unstable();
    recap.main_points = chosen.into_iter().map(|i| point(&all[i])).collect();
    recap
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn transcript(said: &[(&str, &str)]) -> Transcript {
        let lines = said
            .iter()
            .enumerate()
            .map(|(i, (speaker, text))| Line {
                at: Duration::from_secs(i as u64),
                speaker_id: 0,
                speaker: speaker.to_string(),
                text: text.to_string(),
                english: true,
            })
            .collect();
        Transcript {
            lines,
            gaps: Vec::new(),
        }
    }

    #[test]
    fn a_meeting() {
        let t = transcript(&[
            (
                "Ana",
                "Okay, so the release date is the first topic of the release.",
            ),
            (
                "Ben",
                "Um, I think the release should wait for the installer.",
            ),
            ("Ana", "Agreed. We decided to move the release to Friday."),
            ("Ben", "I'll write the release notes tomorrow."),
            ("Ana", "Priya, can you send the installer to the testers?"),
            ("Ben", "Yeah."),
            ("Ben", "Does Priya still have the signing key?"),
            (
                "Ana",
                "We haven't decided about the price. Should we go with monthly?",
            ),
        ]);
        let r = recap(&t, "Priya Shah");
        assert_eq!(r.decisions.len(), 1);
        assert_eq!(
            r.decisions[0].text,
            "Ana: We decided to move the release to Friday."
        );
        assert_eq!(r.decisions[0].lines, [2]);
        let who: Vec<_> = r
            .to_do
            .iter()
            .map(|t| (t.what.lines[0], t.who.as_deref()))
            .collect();
        assert_eq!(who, [(3, Some("Ben")), (4, Some("Priya Shah"))]);
        assert_eq!(
            r.mentions.iter().map(|p| p.lines[0]).collect::<Vec<_>>(),
            [4, 6]
        );
        assert_eq!(r.questions.len(), 3);
        assert!(!r.main_points.is_empty());
        // Nothing but what was said, apart from who said it and the words trimmed off.
        for p in r.main_points.iter().chain(&r.decisions).chain(&r.questions) {
            let (_, text) = p.text.split_once(": ").unwrap();
            let line = t.lines[p.lines[0]].text.to_lowercase();
            assert!(line.contains(&text.to_lowercase()), "{text}");
        }
    }

    #[test]
    fn nothing_from_filler() {
        let t = transcript(&[("A", "Yeah."), ("B", "Um, okay."), ("A", "Thank you.")]);
        let r = recap(&t, "Sam");
        assert!(r.main_points.is_empty() && r.to_do.is_empty() && r.decisions.is_empty());
        assert!(r.questions.is_empty() && r.mentions.is_empty());
    }

    #[test]
    fn another_language_gets_main_points_only() {
        let mut t = transcript(&[
            (
                "A",
                "Wir haben entschieden, die Version am Freitag zu veröffentlichen.",
            ),
            ("B", "Ich schreibe morgen die Notizen für die Version."),
        ]);
        t.lines.iter_mut().for_each(|l| l.english = false);
        let r = recap(&t, "Sam");
        assert!(r.other_language && r.decisions.is_empty() && r.to_do.is_empty());
        assert!(!r.main_points.is_empty());
    }
}
