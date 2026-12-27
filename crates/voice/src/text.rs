//! Tidying what the speech model heard.

/// What the model heard, without its notes on sounds such as `[BLANK_AUDIO]` or `(music)`.
pub fn heard(text: &str) -> String {
    let mut out = String::new();
    let mut inside = None;
    for c in text.chars() {
        match (inside, c) {
            (None, '[') => inside = Some(']'),
            (None, '(') => inside = Some(')'),
            (None, c) => out.push(c),
            (Some(end), c) if c == end => inside = None,
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_on_sounds_are_dropped() {
        assert_eq!(heard(" [BLANK_AUDIO]"), "");
        assert_eq!(heard(" Open it (music)  now. "), "Open it now.");
        assert_eq!(heard(" Zet de modus aan."), "Zet de modus aan.");
    }
}
