//! Someone talks while a reply is read aloud: is it the user who interrupts? The system takes the
//! reply's own sound out of the microphone's (`Recorder::beside_voice`). What is left is judged
//! here by its words, so that a rest of the reply or a "yes" in between ends nothing.

/// Said by someone who listens, not by someone who wants to talk.
const NODS: [&str; 24] = [
    "yeah", "yes", "yep", "ok", "okay", "right", "sure", "hm", "hmm", "mm", "mhm",
    "aha", // English
    "ja", "oké", "goed", "precies", "genau", "gut", // Dutch, German
    "oui", "sí", "si", "vale", "sì", "sim", // French, Spanish, Italian, Portuguese
];

/// Said on their own these need no answer.
const STOP: [&str; 34] = [
    "stop", "wait", "quiet", "enough", "pause", "silence", // English
    "stil", "wacht", "genoeg", "ho", // Dutch
    "halt", "stopp", "warte", "ruhe", "genug", // German
    "arrête", "arrêtez", "attends", "assez", // French
    "para", "espera", "basta", "alto", "silencio", // Spanish
    "aspetta", "fermati", "ferma", "zitto", // Italian
    "pare", "espere", "chega", // Portuguese
    "dur", "стоп", "czekaj", // Turkish, Russian, Polish
];

/// A reply that is being read aloud, as words.
#[derive(Debug, Clone, Default)]
pub struct Echo(Vec<String>);

impl Echo {
    /// `reply` is the Markdown given to `Speech::start`.
    pub fn of(reply: &str) -> Self {
        Self(words(&crate::text::spoken(reply)))
    }

    /// Whether the user talks through the reply, going by what was heard.
    pub fn interrupted_by(&self, heard: &str) -> bool {
        let heard = words(heard);
        let own = self.own(&heard);
        let mut strangers = heard.iter().zip(own).filter(|(_, own)| !own);
        strangers.any(|(word, _)| !NODS.contains(&word.as_str()))
    }

    /// For each heard word whether it is one of the reply, found by laying what was heard along
    /// the stretch of the reply that fits it best.
    fn own(&self, heard: &[String]) -> Vec<bool> {
        const SKIP: i32 = -1;
        let (rows, cols) = (heard.len() + 1, self.0.len() + 1);
        let fits = |r: usize, c: usize| match alike(&heard[r - 1], &self.0[c - 1]) {
            true => 2,
            false => -1,
        };
        let mut score = vec![0; rows * cols];
        for r in 1..rows {
            score[r * cols] = r as i32 * SKIP;
            for c in 1..cols {
                score[r * cols + c] = (score[(r - 1) * cols + c - 1] + fits(r, c))
                    .max(score[(r - 1) * cols + c] + SKIP)
                    .max(score[r * cols + c - 1] + SKIP);
            }
        }
        let mut own = vec![false; heard.len()];
        let mut r = rows - 1;
        let mut c = (0..cols).max_by_key(|c| score[r * cols + c]).unwrap_or(0);
        while r > 0 && c > 0 {
            let here = score[r * cols + c];
            if here == score[(r - 1) * cols + c - 1] + fits(r, c) {
                own[r - 1] = fits(r, c) > 0;
                (r, c) = (r - 1, c - 1);
            } else if here == score[(r - 1) * cols + c] + SKIP {
                r -= 1;
            } else {
                c -= 1;
            }
        }
        own
    }
}

/// "Stop", "wait, stop": there is nothing in it to answer.
pub fn only_stops(said: &str) -> bool {
    let said = words(said);
    !said.is_empty() && said.iter().all(|w| is_stop(w))
}

fn is_stop(word: &str) -> bool {
    STOP.contains(&word)
}

/// The words of a text in lower case. Each sign is a word in scripts that have no spaces.
fn words(text: &str) -> Vec<String> {
    let mut words = vec![String::new()];
    for c in text.chars() {
        let alone = ('\u{2E80}'..'\u{AC00}').contains(&c);
        if alone || !(c.is_alphanumeric() || matches!(c, '\'' | '’')) {
            words.push(String::new());
        }
        if c.is_alphanumeric() {
            if let Some(word) = words.last_mut() {
                word.extend(c.to_lowercase());
            }
        }
        if alone {
            words.push(String::new());
        }
    }
    words.retain(|w| !w.is_empty());
    words
}

/// The same word, or one that is easily misheard for it.
fn alike(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let longest = a.len().max(b.len());
    longest >= 4 && distance(&a, &b) <= longest / 3
}

/// How many letters differ.
fn distance(a: &[char], b: &[char]) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut corner = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let change = corner + usize::from(x != y);
            corner = row[j + 1];
            row[j + 1] = change.min(corner + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPLY: &str =
        "I opened the **settings** page and switched the dark theme on. The change \
        is saved, so you will see it the next time you start the program.";

    #[test]
    fn the_reply_itself_is_no_interruption() {
        let echo = Echo::of(REPLY);
        for heard in [
            "",
            "The change is saved, so you",
            // One misheard and one missed.
            "page and switch the dark theme on. change is saved",
            "Yeah.",
            "Hmm, okay. The change is saved",
        ] {
            assert!(!echo.interrupted_by(heard), "{heard}");
        }
    }

    #[test]
    fn someone_else_is() {
        let echo = Echo::of(REPLY);
        for heard in [
            "Can you make it light instead?",
            "The change is no wait I meant the font",
            "Stop.",
            "Wacht!",
            "not the dark one",
        ] {
            assert!(echo.interrupted_by(heard), "{heard}");
        }
        assert!(Echo::of("好的，文件已经保存。").interrupted_by("请等一下"));
        assert!(!Echo::of("好的，文件已经保存。").interrupted_by("文件已经保存"));
        assert!(!Echo::of("Press stop to end it.").interrupted_by("press stop to"));
    }

    #[test]
    fn a_bare_stop_needs_no_answer() {
        assert!(only_stops("Stop. Wait, stop!") && only_stops("Genoeg."));
        assert!(!only_stops("") && !only_stops("Stop the server"));
    }
}
