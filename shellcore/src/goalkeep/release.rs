//! The state-word release, out of [`super::added`] (#1684's round-102
//! review): a negation that only says how a folder is ("notes/q3 isn't
//! sorted yet") keeps nothing off when the whole line is one the release
//! lets through ([`freed`]). [`super::added`]'s module doc says what the
//! release reads; it is decided here and read there.

use alloc::string::String;
use alloc::vec::Vec;

use super::added::{
    COPULAS, Clause, LIST_WORDS, TOPIC_FILLER, Word, filler, folder_subject, is_negation,
    keeps_off_word, ordered,
};

/// The negations #1650 added that only say how a folder is when a state word
/// follows: "notes/q3 isn't sorted yet". Main's own ("not") are left as main
/// reads them.
const COPULAR_NEGATIONS: &[&str] = &["isnt", "isn't", "arent", "aren't", "wasnt", "wasn't"];

/// Words that say how a folder is, not what is done to it: after one of
/// [`COPULAR_NEGATIONS`], or after "neither ... is", the negation keeps
/// nothing off. A word that could name the goal's own change ("touched",
/// "moved", "renamed", "archived") is not one.
const STATES: &[&str] = &[
    "sorted",
    "done",
    "finished",
    "ready",
    "complete",
    "completed",
    "empty",
    "tidy",
    "tidied",
    "organized",
    "organised",
    "clean",
    "full",
    "backed",
    "synced",
    "tagged",
    "labelled",
    "labeled",
];

/// Words that may stand between such a negation and its state word:
/// "isn't yet sorted".
const STATE_FILLER: &[&str] = &["yet", "quite", "fully", "all", "really", "properly"];

/// Verbs that open an order a [`freed`] line may go on with: "...,
/// sort it by topic". A clause that opens any other way may keep the folder
/// off, so the line is refused.
const ORDER_VERBS: &[&str] = &[
    "sort", "trash", "move", "rename", "tidy", "organize", "organise", "file", "tag", "group",
    "list", "read", "copy", "clean", "archive", "label", "merge",
];

/// Words that, in an order after a [`freed`] clause, may hold something
/// back ("..., copy nothing", "..., sort it later"), or select by difference
/// and so leave the described folder out ("..., sort the rest of notes/",
/// "everything else", "the others", "what's left", "minus it", "instead",
/// #1684's review).
const HOLDS_BACK: &[&str] = &[
    "nothing",
    "no",
    "none",
    "nobody",
    "noone",
    "alone",
    "off",
    "out",
    "away",
    "limits",
    "without",
    "later",
    "wait",
    "only",
    "untouched",
    "unchanged",
    "as",
    "rest",
    "remaining",
    "remainder",
    "remains",
    "else",
    "others",
    "other",
    "left",
    "leftover",
    "leftovers",
    "minus",
    "bar",
    "sans",
    "instead",
    "less",
    "besides",
    "outside",
    "beyond",
    "siblings",
    "sibling",
    "around",
    "neighbours",
    "neighbors",
    "next",
    "near",
    "beside",
];

/// Whether the negation at `at` only says how a folder is: one of
/// [`COPULAR_NEGATIONS`], or "neither" and its "is", "are" or "was", then a
/// [`STATES`] word ("notes/q3 isn't sorted yet", "neither notes/q3 nor
/// notes/q4 is sorted").
pub(super) fn describes(words: &[Word], at: usize) -> bool {
    let word = words[at].text.as_str();
    let from = match word {
        _ if COPULAR_NEGATIONS.contains(&word) => at + 1,
        "neither" => match words[at + 1..]
            .iter()
            .position(|w| matches!(w.text.as_str(), "is" | "are" | "was"))
        {
            Some(copula) => at + 2 + copula,
            None => return false,
        },
        _ => return false,
    };
    // The state word ends the clause, but for filler: "isn't ready to be
    // touched" is no state (#1683's review).
    let mut rest = words[from.min(words.len())..]
        .iter()
        .filter(|w| !STATE_FILLER.contains(&w.text.as_str()));
    rest.next()
        .is_some_and(|w| STATES.contains(&w.text.as_str()))
        && rest.all(|w| w.text == "up")
}

/// Whether `clauses` are a line the release lets through: a clause whose
/// negation only says how a folder is ([`describes`]) holds nothing before
/// that negation but what it is said of, and every other clause is filler or
/// a plain order on the described folders (it opens with a row's cue or one
/// of [`ORDER_VERBS`], points back to them or names them all, names no other
/// path, and has no negation, exclusion or [`HOLDS_BACK`] word): "notes/q3
/// isn't sorted yet, sort it by topic". Any other line ("..., hands off", "..., nobody
/// touches it", "..., so wait", "nobody touches notes/q3 as it isn't
/// sorted") is read as #1650 read it, and refused as it refused it, naming
/// the same folder (#1684's review).
pub(super) fn freed(clauses: &[Clause], starts_order: impl Fn(&str) -> bool) -> bool {
    let Some(at) = clauses.iter().position(|c| {
        (0..c.words.len()).any(|i| is_negation(&c.words[i].text) && describes(&c.words, i))
    }) else {
        return false;
    };
    let words = &clauses[at].words;
    let Some(i) = (0..words.len()).find(|&i| is_negation(&words[i].text) && describes(words, i))
    else {
        return false;
    };
    // Before the negation, only what it is said of: "notes/q3 and notes/q4",
    // "neither notes/q3 nor notes/q4 is".
    let only_its_subject = words[..i].iter().all(|w| {
        w.path
            || LIST_WORDS.contains(&w.text.as_str())
            || COPULAS.contains(&w.text.as_str())
            || TOPIC_FILLER.contains(&w.text.as_str())
    });
    // Every other clause is filler, or an order on the described folders
    // themselves: it points back to them ("sort it", "sort both") or names
    // them, names no other path ("sort notes/q4" would leave notes/q3 a
    // folder the goal was only told about), and has no word that may hold
    // something back or select by difference ("copy nothing", "sort it
    // later", "sort the rest of notes/", #1684's review).
    let described: Vec<&str> = words
        .iter()
        .filter(|w| w.path)
        .map(|w| w.text.as_str())
        .collect();
    let order = |c: &Clause| {
        // To every described folder: with two or more, a plural pointer or
        // each by name ("sort notes/q4" or "sort it" after "notes/q3 and
        // notes/q4 aren't sorted" picks one, by difference).
        let plural = c
            .words
            .iter()
            .any(|w| matches!(w.text.as_str(), "them" | "both" | "these" | "those" | "all"));
        let singular = c
            .words
            .iter()
            .any(|w| matches!(w.text.as_str(), "it" | "this" | "that" | "there"));
        let all_named = described
            .iter()
            .all(|d| c.words.iter().any(|w| w.text == *d));
        let refers_back = all_named || plural || (singular && described.len() == 1);
        let no_other_path = c
            .words
            .iter()
            .all(|w| !w.path || described.contains(&w.text.as_str()));
        ordered(&c.words, |w: &str| {
            starts_order(w) || ORDER_VERBS.contains(&w)
        }) && refers_back
            && no_other_path
            && !c
                .words
                .iter()
                .any(|w| HOLDS_BACK.contains(&w.text.as_str()) || keeps_off_word(&w.text))
    };
    only_its_subject
        && clauses
            .iter()
            .enumerate()
            .all(|(j, c)| j == at || c.words.iter().all(filler) || order(c))
}

/// The folder of the first clause whose negation only says how a folder is
/// ([`describes`]): the first path after the negation, else its subject,
/// the last path before it, else a child folder by its bare name.
pub(super) fn described(clauses: &[Clause]) -> Option<String> {
    clauses.iter().find_map(|c| {
        let words = &c.words;
        let i = (0..words.len()).find(|&i| is_negation(&words[i].text) && describes(words, i))?;
        words[i + 1..]
            .iter()
            .find(|w| w.path)
            .or_else(|| words[..i].iter().rev().find(|w| w.path))
            .map(|w| w.text.clone())
            .or_else(|| folder_subject(&words[..i]))
    })
}
