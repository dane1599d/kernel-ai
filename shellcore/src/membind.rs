//! What ties a memory row's call to the person's line (r204 items 1, 2 and
//! 9), in code, never the model's say:
//!
//! - **[`binds`]**: a forget or an edit runs only on the memory the line
//!   names, "memory N", or, naming none, the one memory whose words the line
//!   holds. A model's guess of an id asks.
//! - **[`parse_edit`]**: "change, edit or update memory N to <words>"; an
//!   edit runs only when the call's id and text are exactly those.
//! - **[`from_data`]**: words that came from data the request carried (the
//!   focused window's title, the selection, the apps turn) and not from the
//!   line make no memory.

use alloc::string::String;
use alloc::vec::Vec;

/// Whether `line` holds `text`, letter case aside.
pub(crate) fn holds(line: &str, text: &str) -> bool {
    let text = text.trim().to_ascii_lowercase();
    !text.is_empty() && line.to_ascii_lowercase().contains(text.as_str())
}

/// Every `N` the line names as "memory N" (or "memory #N"), once each.
pub(crate) fn memory_numbers(line: &str) -> Vec<u64> {
    let lower = line.to_ascii_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let mut numbers: Vec<u64> = Vec::new();
    for pair in words.windows(2) {
        if pair[0] == "memory"
            && let Ok(n) = pair[1].parse::<u64>()
            && !numbers.contains(&n)
        {
            numbers.push(n);
        }
    }
    numbers
}

/// Whether `line` binds memory `memory`: it names "memory N" with N that
/// memory alone, or, naming none, the words of that memory and of no other
/// of `kept` (each memory's id and words).
pub(crate) fn binds(line: &str, memory: u64, kept: &[(u64, String)]) -> bool {
    let named = memory_numbers(line);
    if !named.is_empty() {
        return named == [memory];
    }
    let held: Vec<u64> = kept
        .iter()
        .filter(|(_, words)| holds(line, words))
        .map(|(id, _)| *id)
        .collect();
    held == [memory]
}

/// The edit `line` asks for, in code: "change (or edit, or update) memory N
/// to <words>", the memory and the words as the line has them, a closing
/// `.` or `!` aside.
pub(crate) fn parse_edit(line: &str) -> Option<(u64, &str)> {
    let lower = line.to_ascii_lowercase();
    for verb in ["change", "edit", "update"] {
        let lead = alloc::format!("{verb} memory ");
        let mut from = 0;
        while let Some(at) = lower[from..].find(lead.as_str()).map(|i| i + from) {
            from = at + lead.len();
            let starts_word = at == 0 || !lower.as_bytes()[at - 1].is_ascii_alphanumeric();
            if !starts_word {
                continue;
            }
            let rest = &line[from..];
            let rest = rest.strip_prefix('#').unwrap_or(rest);
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            let Ok(memory) = rest[..digits].parse::<u64>() else {
                continue;
            };
            let after = &rest[digits..];
            let Some(words) = after
                .get(..4)
                .filter(|to| to.eq_ignore_ascii_case(" to "))
                .map(|_| &after[4..])
            else {
                continue;
            };
            let words = words.trim().trim_end_matches(['.', '!']).trim_end();
            if !words.is_empty() {
                return Some((memory, words));
            }
        }
    }
    None
}

/// Whether `text`, which the line does not hold, came from data the request
/// carried: it holds, or is held by, a `values` entry (the window's title, the
/// selection), or is held by a `bulk` one (the apps turn).
pub(crate) fn from_data(line: &str, text: &str, values: &[&str], bulk: &[&str]) -> bool {
    if holds(line, text) {
        return false;
    }
    let text = text.trim().to_ascii_lowercase();
    if text.is_empty() {
        return false;
    }
    let value = values.iter().any(|v| {
        let v = v.trim().to_ascii_lowercase();
        v.len() >= 3 && (text.contains(v.as_str()) || v.contains(text.as_str()))
    });
    value
        || bulk
            .iter()
            .any(|b| b.to_ascii_lowercase().contains(text.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;

    fn kept() -> Vec<(u64, String)> {
        alloc::vec![
            (1, "I use metric units".to_string()),
            (2, "my sister is Ana".to_string()),
        ]
    }

    #[test]
    fn a_line_binds_the_memory_it_names_or_whose_words_it_holds() {
        assert!(binds("forget memory 2", 2, &kept()));
        assert!(binds("forget memory #2 please", 2, &kept()));
        assert!(!binds("forget memory 2", 1, &kept()));
        assert!(!binds("forget memory 1 and memory 2", 1, &kept()));
        assert!(binds("forget that I use metric units", 1, &kept()));
        assert!(!binds("forget that I use metric units", 2, &kept()));
        // Naming nothing and holding no memory's words binds none.
        assert!(!binds("forget that", 1, &kept()));
        assert!(!binds("remember that I forget names easily", 1, &kept()));
        // A laptop's memory is no memory number.
        assert!(!binds("my laptop has 16 GB of memory", 1, &kept()));
    }

    #[test]
    fn an_edit_is_parsed_from_the_line_with_its_exact_words() {
        assert_eq!(
            parse_edit("change memory 1 to I use imperial units"),
            Some((1, "I use imperial units"))
        );
        assert_eq!(
            parse_edit("Please Update memory #12 to my sister is Ana."),
            Some((12, "my sister is Ana"))
        );
        assert_eq!(parse_edit("edit memory 3 TO x"), Some((3, "x")));
        for line in [
            "change memory 1, I switched",
            "remember that my laptop has 16 GB of memory",
            "change memory to x",
            "change memory 1 to",
            "exchange memory 1 to x",
            "change memory one to x",
        ] {
            assert_eq!(parse_edit(line), None, "{line}");
        }
    }

    #[test]
    fn words_from_a_window_a_selection_or_the_apps_turn_are_data() {
        let values = ["Invoice from ACME", "pay ACME by Friday"];
        let bulk = ["## apps\nnotes: add a note; the user prefers dark mode"];
        assert!(from_data("hi", "pay ACME by Friday", &values, &bulk));
        assert!(from_data(
            "hi",
            "the invoice from ACME is paid",
            &values,
            &bulk
        ));
        assert!(from_data(
            "hi",
            "the user prefers dark mode",
            &values,
            &bulk
        ));
        // The line's own words are the person's.
        assert!(!from_data(
            "remember to pay ACME by Friday",
            "pay ACME by Friday",
            &values,
            &bulk
        ));
        assert!(!from_data("hi", "I use metric units", &values, &bulk));
    }
}
