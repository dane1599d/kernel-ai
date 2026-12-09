use kaifind::{Error, Finder, MAX_MATCHES, MAX_QUERY, Match, Pos};

fn p(run: usize, utf8: usize, utf16: usize) -> Pos {
    Pos { run, utf8, utf16 }
}

fn find(runs: &[&str], q: &str) -> Vec<Match> {
    let mut f = Finder::new();
    f.find(runs, q).unwrap();
    f.matches().to_vec()
}

fn starts(runs: &[&str], q: &str) -> Vec<(usize, usize)> {
    find(runs, q)
        .iter()
        .map(|m| (m.start.run, m.start.utf8))
        .collect()
}

#[test]
fn case_is_folded_and_positions_are_utf8_and_utf16() {
    let m = find(&["Hello World, hello"], "HELLO");
    assert_eq!(m.len(), 2);
    assert_eq!((m[0].start, m[0].end), (p(0, 0, 0), p(0, 5, 5)));
    assert_eq!((m[1].start, m[1].end), (p(0, 13, 13), p(0, 18, 18)));
    // Multi-byte characters: é is 2 bytes and 1 unit, 😀 is 4 bytes and 2 units.
    let t = "é😀 xé";
    let m = find(&[t], "xÉ");
    assert_eq!(m.len(), 1);
    assert_eq!((m[0].start, m[0].end), (p(0, 7, 4), p(0, 10, 6)));
    assert_eq!(&t[m[0].start.utf8..m[0].end.utf8], "xé");
    // Greek and Cyrillic fold too.
    assert_eq!(find(&["ΑΒΓ абв"], "αβγ АБВ").len(), 1);
}

#[test]
fn a_match_may_span_runs_and_runs_of_no_length_are_nothing() {
    let runs = ["foo", "bar", "baz"];
    let m = find(&runs, "OBAR");
    assert_eq!((m[0].start, m[0].end), (p(0, 2, 2), p(1, 3, 3)));
    let m = find(&runs, "rba");
    assert_eq!((m[0].start, m[0].end), (p(1, 2, 2), p(2, 2, 2)));
    let runs = ["", "a", "", "", "b", ""];
    let m = find(&runs, "ab");
    assert_eq!((m[0].start, m[0].end), (p(1, 0, 0), p(4, 1, 1)));
    assert_eq!(find(&["", "", ""], "a"), []);
    assert_eq!(find(&[], "a"), []);
    // A match that ends at a run's end ends there, not at the next run's start.
    assert_eq!(find(&["ab", "cd"], "b")[0].end, p(0, 2, 2));
}

#[test]
fn matches_do_not_overlap_and_go_left_to_right() {
    assert_eq!(starts(&["aaaa"], "aa"), [(0, 0), (0, 2)]);
    assert_eq!(starts(&["aaaaa"], "aa"), [(0, 0), (0, 2)]);
    assert_eq!(starts(&["ababa"], "aba"), [(0, 0)]);
    assert_eq!(starts(&["abab", "ab"], "ab"), [(0, 0), (0, 2), (1, 0)]);
    assert_eq!(starts(&["aaa", "aa"], "aa"), [(0, 0), (0, 2)]);
}

#[test]
fn whole_word_looks_at_both_edges() {
    let mut f = Finder::new();
    f.set_whole_word(true);
    f.find(&["cat concat cat. cats _cat cat_ cat"], "cat")
        .unwrap();
    let s: Vec<usize> = f.matches().iter().map(|m| m.start.utf8).collect();
    assert_eq!(s, [0, 11, 31]);
    // Across runs: the word goes on into the next run.
    f.find(&["ca", "t ", "cat", "s"], "cat").unwrap();
    assert_eq!(f.matches().len(), 1);
    assert_eq!(f.matches()[0].start, p(0, 0, 0));
    // Punctuation in the query: the edge is only checked at a word character.
    f.find(&["c++ is, c++x, c++"], "c++").unwrap();
    assert_eq!(f.matches().len(), 3);
    f.find(&["xc++ is"], "c++").unwrap();
    assert!(f.matches().is_empty());
    // Digits and non-Latin letters are word characters.
    f.find(&["日本語 日本"], "日本").unwrap();
    assert_eq!(f.matches().len(), 1);
    // Off again: back to all.
    f.set_whole_word(false);
    f.find(&["cat concat cat"], "cat").unwrap();
    assert_eq!(f.matches().len(), 3);
}

#[test]
fn next_and_previous_wrap_and_the_count_reads_three_of_twelve() {
    let text = "x ".repeat(12);
    let mut f = Finder::new();
    f.find(&[&text], "x").unwrap();
    assert_eq!(f.label(), "1 of 12");
    for _ in 0..2 {
        f.next_match();
    }
    assert_eq!(f.label(), "3 of 12");
    assert_eq!(f.current().unwrap().start.utf8, 4);
    f.prev_match();
    f.prev_match();
    f.prev_match();
    assert_eq!(f.label(), "12 of 12");
    assert_eq!(f.current().unwrap().start.utf8, 22);
    f.next_match();
    assert_eq!(f.label(), "1 of 12");
    f.jump_to(0, 9);
    assert_eq!(f.current().unwrap().start.utf8, 10);
    f.jump_to(0, 1000);
    assert_eq!(f.label(), "1 of 12");
    // Nothing found: nothing to move.
    f.find(&[&text], "q").unwrap();
    assert_eq!(f.label(), "0 of 0");
    assert!(f.next_match().is_none() && f.prev_match().is_none() && f.jump_to(0, 0).is_none());
    assert_eq!(f.count().current, 0);
}

#[test]
fn a_longer_query_is_worked_out_from_the_last_and_keeps_the_place() {
    let runs = ["the other thing, then the", " theory of them"];
    let mut f = Finder::new();
    let mut seen = Vec::new();
    for q in ["t", "th", "the", "then", "ther", "theo"] {
        f.find(&runs, q).unwrap();
        seen.push((q, f.matches().len()));
        // The same as a find from nothing.
        assert_eq!(f.matches(), find(&runs, q).as_slice(), "{q}");
    }
    assert_eq!(
        seen,
        [
            ("t", 7),
            ("th", 7),
            ("the", 6),
            ("then", 1),
            ("ther", 1),
            ("theo", 1)
        ]
    );
    // The current match does not jump back as the query grows.
    let mut f = Finder::new();
    f.find(&runs, "t").unwrap();
    f.jump_to(0, 30);
    let at = f.current().unwrap().start;
    f.find(&runs, "th").unwrap();
    assert!(
        (
            f.current().unwrap().start.run,
            f.current().unwrap().start.utf8
        ) >= (at.run, at.utf8)
    );
}

#[test]
fn changing_the_text_or_the_options_reads_it_again() {
    let mut f = Finder::new();
    f.find(&["the cat"], "t").unwrap();
    assert_eq!(f.matches().len(), 2);
    // Other text of another size, without telling: noticed.
    f.find(&["the cat sat"], "th").unwrap();
    assert_eq!(f.matches().len(), 1);
    f.find(&["x"], "thx").unwrap();
    assert_eq!(f.matches().len(), 0);
    // Whole-word changes what an extension finds.
    let mut f = Finder::new();
    f.find(&["cat cats"], "ca").unwrap();
    f.set_whole_word(true);
    f.find(&["cat cats"], "cat").unwrap();
    assert_eq!(f.matches().len(), 1);
    // A query that is not an extension starts over; invalidate does too.
    f.set_whole_word(false);
    f.find(&["cat cats"], "cat").unwrap();
    f.find(&["cat cats"], "cats").unwrap();
    assert_eq!(f.matches().len(), 1);
    f.invalidate();
    f.find(&["cat cats"], "cats ").unwrap();
    assert_eq!(f.matches().len(), 0);
}

#[test]
fn the_query_is_capped_not_the_text() {
    let mut f = Finder::new();
    assert_eq!(
        f.find(&["a"], &"a".repeat(MAX_QUERY + 1)),
        Err(Error::QueryTooLong)
    );
    assert_eq!(
        f.find(&["a"], &"é".repeat(MAX_QUERY + 1)),
        Err(Error::QueryTooLong)
    );
    assert!(f.find(&["a"], &"a".repeat(MAX_QUERY)).is_ok());
    let q = "ab".repeat(MAX_QUERY / 2);
    f.find(&[&"ab".repeat(1000)], &q).unwrap();
    assert_eq!(f.matches().len(), 1000 / (MAX_QUERY / 2));
}

#[test]
fn more_than_the_cap_says_a_thousand_plus() {
    let mut f = Finder::new();
    f.find(&[&"a".repeat(5000)], "a").unwrap();
    assert_eq!(f.matches().len(), MAX_MATCHES);
    assert_eq!(f.label(), "1 of 1000+");
    // At exactly the cap, not capped.
    f.find(&[&"a".repeat(MAX_MATCHES)], "a").unwrap();
    assert_eq!(f.label(), "1 of 1000");
    f.find(&[&"a".repeat(MAX_MATCHES + 1)], "a").unwrap();
    assert_eq!(f.label(), "1 of 1000+");
    // A longer query after a capped one reads the text again, and is right.
    f.find(&[&"a".repeat(MAX_MATCHES + 1)], "aa").unwrap();
    assert_eq!(f.matches().len(), 500);
    assert_eq!(f.label(), "1 of 500");
}
