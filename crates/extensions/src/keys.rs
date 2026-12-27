//! Shortcuts an extension suggests for its commands. Only the form is checked here; whether
//! a shortcut is free is up to the app when the extension is loaded.

const MODIFIERS: &[&str] = &["ctrl", "alt", "shift", "secondary"];
const NAMED: &[&str] = &[
    "up", "down", "left", "right", "home", "end", "pageup", "pagedown", "insert", "delete",
    "space", "enter",
];
const SYMBOLS: &str = ",./;'[]\\=-`";

/// Checks a shortcut such as `secondary-shift-h` or `ctrl-k ctrl-h` and returns it with the
/// modifiers of each step in a fixed order.
pub(crate) fn check(keys: &str) -> Result<String, String> {
    if keys.len() > 60 {
        return Err("is too long".into());
    }
    let steps: Vec<&str> = keys.split(' ').collect();
    if steps.len() > 2 {
        return Err("may have at most two steps".into());
    }
    let steps: Result<Vec<String>, String> = steps.into_iter().map(check_step).collect();
    Ok(steps?.join(" "))
}

fn check_step(step: &str) -> Result<String, String> {
    let mut mods: Vec<&str> = Vec::new();
    let mut key = step;
    while let Some((m, rest)) = key.split_once('-') {
        if !MODIFIERS.contains(&m) || rest.is_empty() {
            break;
        }
        if mods.contains(&m) {
            return Err(format!("names {m} twice"));
        }
        mods.push(m);
        key = rest;
    }
    let function = key
        .strip_prefix('f')
        .and_then(|n| n.parse::<u8>().ok().filter(|v| v.to_string() == n))
        .is_some_and(|n| (1..=24).contains(&n));
    let mut chars = key.chars();
    let printable = matches!((chars.next(), chars.next()), (Some(c), None)
        if c.is_ascii_lowercase() || c.is_ascii_digit() || SYMBOLS.contains(c));
    if !function && !printable && !NAMED.contains(&key) {
        return Err(format!(
            "“{step}” is not a key (write it like secondary-shift-h, in lowercase)"
        ));
    }
    let main = mods.contains(&"ctrl") || mods.contains(&"secondary");
    if mods.contains(&"ctrl") && mods.contains(&"secondary") {
        return Err("uses both ctrl and secondary, which are the same key on most systems".into());
    }
    // Alt with a letter types a character on macOS and in some keyboard layouts.
    if !(main || function || (mods.contains(&"alt") && !printable)) {
        return Err("needs ctrl or secondary (or an F-key)".into());
    }
    mods.sort_unstable();
    mods.push(key);
    Ok(mods.join("-"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn well_formed_shortcuts() {
        for ok in [
            "secondary-shift-h",
            "ctrl-alt-9",
            "f5",
            "shift-f12",
            "alt-up",
            "ctrl-k ctrl-h",
            "ctrl--",
            "ctrl-/",
            "secondary-space",
        ] {
            assert!(check(ok).is_ok(), "{ok}: {:?}", check(ok));
        }
        assert_eq!(check("shift-ctrl-h"), check("ctrl-shift-h"));
        assert_eq!(check("ctrl--").unwrap(), "ctrl--");
    }

    #[test]
    fn everything_else_is_refused() {
        for bad in [
            "",
            " ",
            "h",
            "shift-h",
            "alt-h",
            "enter",
            "ctrl",
            "ctrl-",
            "ctrl-H",
            "Ctrl-h",
            "ctrl-ctrl-h",
            "ctrl-secondary-h",
            "cmd-h",
            "ctrl-hh",
            "ctrl-é",
            "ctrl-escape",
            "ctrl-tab",
            "f0",
            "f25",
            "f05",
            "ctrl-k  ctrl-h",
            "ctrl-k h",
            "ctrl-a ctrl-b ctrl-c",
            "ctrl-h>x",
            "ctrl-\n",
        ] {
            assert!(check(bad).is_err(), "{bad:?}");
        }
        assert!(check(&"ctrl-".repeat(20)).is_err());
    }
}
