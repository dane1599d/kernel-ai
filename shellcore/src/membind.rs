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

/// `text`'s words: its runs of letters and digits, lower-cased. Case,
/// punctuation and spacing aside, two texts with the same words say the same.
fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Whether `hay` holds `needle`'s words, in order and side by side, on word
/// edges: "the banana list" does not hold "Ana", "short emails" not "Mail".
pub(crate) fn holds(hay: &str, needle: &str) -> bool {
    let needle = words(needle);
    !needle.is_empty()
        && words(hay)
            .windows(needle.len())
            .any(|w| w == needle.as_slice())
}

/// Every `N` the line names as "memory N" (or "memory #N"), once each.
pub(crate) fn memory_numbers(line: &str) -> Vec<u64> {
    let mut numbers: Vec<u64> = Vec::new();
    for pair in words(line).windows(2) {
        if pair[0] == "memory"
            && let Ok(n) = pair[1].parse::<u64>()
            && !numbers.contains(&n)
        {
            numbers.push(n);
        }
    }
    numbers
}

/// The memory a direct forget names, in code: "forget (or delete, or
/// remove) memory N".
pub(crate) fn parse_forget(line: &str) -> Option<u64> {
    words(line).windows(3).find_map(|w| {
        let verb = matches!(w[0].as_str(), "forget" | "delete" | "remove");
        (verb && w[1] == "memory").then(|| w[2].parse().ok())?
    })
}

/// Whether `line` binds memory `memory`: a direct "forget memory N" with N
/// that memory, and no other memory named; or, naming none, the words of
/// that memory and of no other of `kept` (each memory's id and words). A line
/// that names a number any other way ("everything except memory 2") binds
/// none.
pub(crate) fn binds(line: &str, memory: u64, kept: &[(u64, String)]) -> bool {
    let named = memory_numbers(line);
    if !named.is_empty() {
        return named == [memory] && parse_forget(line) == Some(memory);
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
/// carried, words compared (case and punctuation aside, on word edges), both
/// ways: it holds, or is held by, a `values` entry (the window's title and
/// the selection as the model saw them), or the apps turn `bulk` holds it, or
/// it holds a line of that turn of two words or more.
pub(crate) fn from_data(line: &str, text: &str, values: &[&str], bulk: &[&str]) -> bool {
    if words(text).is_empty() || holds(line, text) {
        return false;
    }
    let value = values
        .iter()
        .any(|v| v.trim().len() >= 3 && (holds(text, v) || holds(v, text)));
    let apps = bulk
        .iter()
        .any(|b| holds(b, text) || b.lines().any(|l| words(l).len() >= 2 && holds(text, l)));
    value || apps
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
        assert!(binds("please delete memory #2.", 2, &kept()));
        assert!(binds("remove memory 2", 2, &kept()));
        assert!(!binds("forget memory 2", 1, &kept()));
        assert!(!binds("forget memory 1 and memory 2", 1, &kept()));
        // A number named any other way binds nothing.
        assert!(!binds("forget everything except memory 2", 2, &kept()));
        assert!(!binds("is memory 2 right? forget it", 2, &kept()));
        assert!(binds("forget that I use metric units", 1, &kept()));
        assert!(binds("Forget: I use METRIC units!", 1, &kept()));
        assert!(!binds("forget that I use metric units", 2, &kept()));
        // Naming nothing and holding no memory's words binds none.
        assert!(!binds("forget that", 1, &kept()));
        assert!(!binds("remember that I forget names easily", 1, &kept()));
        // A laptop's memory is no memory number.
        assert!(!binds("my laptop has 16 GB of memory", 1, &kept()));
    }

    #[test]
    fn words_match_on_their_edges() {
        let ana = alloc::vec![(3, "Ana".to_string())];
        assert!(!binds("forget the banana list", 3, &ana));
        assert!(binds("forget Ana", 3, &ana));
        assert!(!holds("short emails", "Mail"));
        assert!(holds("check my mail.", "Mail"));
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
        assert!(from_data("hi", "Pay acme by Friday.", &values, &bulk));
        assert!(from_data(
            "hi",
            "the invoice from ACME is paid",
            &values,
            &bulk
        ));
        assert!(from_data(
            "hi",
            "the user prefers dark mode.",
            &values,
            &bulk
        ));
        assert!(from_data("hi", "Add a note", &values, &bulk));
        // Both ways for the apps turn: a text holding one of its lines.
        assert!(from_data(
            "hi",
            "keep in mind notes: add a note; the user prefers dark mode always",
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
        // A short value counts only on word edges.
        assert!(!from_data("hi", "I like short emails", &["Mail"], &[]));
        assert!(from_data("hi", "check my mail daily", &["Mail"], &[]));
    }
}
