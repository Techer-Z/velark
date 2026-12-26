//! Keeps out of the transcript what a model writes but nobody said.

/// What Whisper writes on silence and noise, learnt from subtitles of videos. Without the
/// marks, in small letters.
const NEVER: &[&str] = &[
    "thank you for watching",
    "thanks for watching",
    "thank you so much for watching",
    "thank you very much for watching",
    "please subscribe",
    "please subscribe to my channel",
    "like and subscribe",
    "dont forget to like and subscribe",
    "see you in the next video",
    "ill see you in the next video",
    "see you next time",
    "subtitles by the amara org community",
    "transcription by castingwords",
];
/// The same, but people also say these. Dropped only if the model doubts them.
const IF_DOUBTFUL: &[&str] = &[
    "you",
    "thank you",
    "thanks",
    "bye",
    "bye bye",
    "okay",
    "so",
    "i",
    "the",
];
/// A model that has lost its way says the same over and over.
const MOST_REPEATS: usize = 3;

pub fn plain(text: &str) -> String {
    let kept: String = text
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace() || *c == '.')
        .map(|c| if c == '.' { ' ' } else { c })
        .flat_map(char::to_lowercase)
        .collect();
    kept.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Without notes such as [BLANK_AUDIO] or (music).
fn without_notes(text: &str) -> String {
    let mut depth = 0u32;
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '[' | '(' => depth += 1,
            ']' | ')' => depth = depth.saturating_sub(1),
            '♪' | '♫' | '*' => {}
            c if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Drops a sentence that is the same as the one before it, or the beginning of it cut off.
fn without_echoes(text: &str) -> String {
    let mut kept: Vec<&str> = Vec::new();
    let mut before = String::new();
    for sentence in text.split_inclusive(['.', '?', '!']).map(str::trim) {
        let said = plain(sentence);
        let cut_off = !sentence.ends_with(['.', '?', '!'])
            && said.split(' ').count() > 2
            && before.starts_with(&said);
        // Short ones people do say twice: "No. No."
        let again = said.split(' ').count() > 3 && said == before;
        if !again && !cut_off {
            kept.push(sentence);
            before = said;
        }
    }
    kept.join(" ")
}

/// Cuts a run of the same few words down to one.
fn without_loops(text: &str) -> String {
    let mut words: Vec<&str> = text.split(' ').collect();
    for size in 1..=8 {
        let mut i = 0;
        while i + size <= words.len() {
            let mut times = 1;
            while words
                .get(i + times * size..i + (times + 1) * size)
                .is_some_and(|next| {
                    next.iter()
                        .zip(&words[i..i + size])
                        .all(|(a, b)| plain(a) == plain(b))
                })
            {
                times += 1;
            }
            if times > MOST_REPEATS {
                words.drain(i + size..i + times * size);
            }
            i += 1;
        }
    }
    words.join(" ")
}

pub fn clean(text: &str, doubtful: bool) -> Option<String> {
    let text = without_echoes(&without_loops(&without_notes(text)));
    let said = plain(&text);
    let made_up = said.is_empty()
        || NEVER.contains(&said.as_str())
        || (doubtful && IF_DOUBTFUL.contains(&said.as_str()));
    (!made_up).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_nobody_said_stays_out() {
        for made_up in [
            "Thank you for watching!",
            " Thanks for watching. ",
            "[BLANK_AUDIO]",
            "(upbeat music)",
            "♪♪",
            "...",
        ] {
            assert_eq!(clean(made_up, false), None, "{made_up}");
        }
        assert_eq!(clean("you", true), None);
        assert_eq!(clean("Thank you.", false).as_deref(), Some("Thank you."));
        assert_eq!(
            clean("We go, we go, we go, we go, we go, now.", false).as_deref(),
            Some("We go, now.")
        );
        assert_eq!(
            clean(
                "We ship it on Friday. We ship it on Friday. We ship it",
                false
            )
            .as_deref(),
            Some("We ship it on Friday.")
        );
        assert_eq!(
            clean("Very, very good. [noise]", false).as_deref(),
            Some("Very, very good.")
        );
    }
}
