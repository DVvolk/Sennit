//! The parts of a reply: what the agent said between its steps, and the answer after them.
use crate::reply_links::linkify;

/// The reply split at its tool calls: text before the first tool, between tools, and after
/// the last one (as many parts as tools plus one). Offsets are clamped to `buf`.
pub fn split_at_tools<'a>(buf: &'a str, ats: &[usize]) -> Vec<&'a str> {
    let mut parts = Vec::with_capacity(ats.len() + 1);
    let mut prev = 0;
    for &a in ats {
        let mut a = a.clamp(prev, buf.len());
        while !buf.is_char_boundary(a) {
            a -= 1;
        }
        parts.push(&buf[prev..a]);
        prev = a;
    }
    parts.push(&buf[prev..]);
    parts
}

/// Where the answer starts: the text after the last step, or before it if nothing came after.
/// 0 when the reply is all answer.
pub fn answer_at(buf: &str, ats: &[usize]) -> usize {
    let parts = split_at_tools(buf, ats);
    let mut said = parts.iter().enumerate().rev();
    let Some((last, _)) = said.find(|(_, p)| !p.trim().is_empty()) else {
        return 0;
    };
    let at: usize = parts[..last].iter().map(|p| p.len()).sum();
    if buf[..at].trim().is_empty() {
        0
    } else {
        at
    }
}

/// `markdown` as a quote, which is drawn muted and with a line beside it.
pub fn quoted(markdown: &str) -> String {
    let lines: Vec<String> = markdown.lines().map(|l| format!("> {l}")).collect();
    lines.join("\n")
}

/// The markdown to show for a stored reply: what was said while working as a quote, then the
/// answer from `at` on.
pub fn answer_apart(content: &str, at: usize) -> String {
    match content.split_at_checked(at) {
        Some((updates, answer)) if !updates.trim().is_empty() => format!(
            "{}\n\n{}",
            quoted(&linkify(updates.trim())),
            linkify(answer.trim_start_matches(['\n', '\r']))
        ),
        _ => linkify(content),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_the_reply_at_its_tool_calls() {
        assert_eq!(split_at_tools("ab", &[]), ["ab"]);
        assert_eq!(split_at_tools("one\n\ntwo", &[3]), ["one", "\n\ntwo"]);
        assert_eq!(split_at_tools("x", &[0, 0, 5]), ["", "", "x", ""]);
        assert_eq!(split_at_tools("é", &[1]), ["", "é"]);
    }

    #[test]
    fn the_answer_is_what_comes_after_the_last_step() {
        let buf = "Looking.\n\nFound it.\n\nDone.";
        assert_eq!(&buf[answer_at(buf, &[8, 19])..], "\n\nDone.");
        // Steps after the last text, and before any.
        assert_eq!(
            &buf[answer_at(buf, &[0, 8, buf.len()])..],
            "\n\nFound it.\n\nDone."
        );
        assert_eq!(answer_at("Done.", &[0, 0]), 0);
        assert_eq!(answer_at("Done.", &[5]), 0);
        assert_eq!(answer_at("Done.", &[]), 0);
        assert_eq!(answer_at("", &[0]), 0);
    }

    #[test]
    fn updates_are_quoted_and_the_answer_is_not() {
        let buf = "One.\n\n```sh\nls\n```\n\nDone.\n\n- a";
        let at = buf.find("\n\nDone").unwrap();
        assert_eq!(
            answer_apart(buf, at),
            "> One.\n> \n> ```sh\n> ls\n> ```\n\nDone.\n\n- a"
        );
        assert_eq!(answer_apart(buf, 0), buf);
        // Not a place in the text: shown as it is.
        assert_eq!(answer_apart("é", 1), "é");
        assert_eq!(answer_apart("é", 9), "é");
    }
}
