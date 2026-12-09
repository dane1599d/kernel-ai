use kaifind::{Finder, Match, Pos};

fn find(runs: &[&str], q: &str) -> Vec<Match> {
    let mut f = Finder::new();
    f.find(runs, q).unwrap();
    f.matches().to_vec()
}

#[test]
fn an_empty_query_and_a_query_longer_than_the_text_find_nothing() {
    let mut f = Finder::new();
    f.find(&["text"], "t").unwrap();
    assert_eq!(f.matches().len(), 2);
    f.find(&["text"], "").unwrap();
    assert!(f.matches().is_empty() && f.current().is_none());
    assert_eq!(f.label(), "0 of 0");
    assert_eq!(find(&["abc"], "abcd"), []);
    assert_eq!(find(&["abc"], "abc").len(), 1);
    assert_eq!(find(&["ab", "c"], "abcd"), []);
    assert_eq!(find(&[""], "a"), []);
    // An empty query after text, then a query again, from nothing.
    f.find(&["text"], "e").unwrap();
    assert_eq!(f.matches().len(), 1);
}

#[test]
fn combining_marks_are_not_split_from_their_base() {
    // "e" + U+0301 is é written two ways: the base alone is not a hit.
    assert_eq!(find(&["e\u{301}"], "e"), []);
    assert_eq!(find(&["e\u{301} e"], "e").len(), 1);
    assert_eq!(find(&["e\u{301}"], "e\u{301}").len(), 1);
    // A mark cannot be searched for alone; after a base it is not a start.
    assert_eq!(find(&["e\u{301}"], "\u{301}"), []);
    assert_eq!(find(&["\u{301}e"], "\u{301}").len(), 1);
    // Marks across a run boundary.
    assert_eq!(find(&["e", "\u{301}"], "e"), []);
    // The positions count the mark: 1 + 1 UTF-16 units, 1 + 2 bytes.
    let m = find(&["xe\u{301}y"], "e\u{301}");
    assert_eq!(
        (m[0].start, m[0].end),
        (
            Pos {
                run: 0,
                utf8: 1,
                utf16: 1
            },
            Pos {
                run: 0,
                utf8: 4,
                utf16: 3
            }
        )
    );
    // Precomposed is another character: no normalisation here.
    assert_eq!(find(&["\u{e9}"], "e\u{301}"), []);
}

#[test]
fn a_lone_surrogate_is_a_replacement_character_of_one_utf16_unit() {
    // A caller converting UTF-16 with a lone surrogate has U+FFFD in its string.
    let t = "a\u{FFFD}b😀c";
    let m = find(&[t], "\u{FFFD}b");
    assert_eq!(
        (m[0].start, m[0].end),
        (
            Pos {
                run: 0,
                utf8: 1,
                utf16: 1
            },
            Pos {
                run: 0,
                utf8: 5,
                utf16: 3
            }
        )
    );
    // The astral character is two units, and the next starts after both.
    let m = find(&[t], "c");
    assert_eq!(
        m[0].start,
        Pos {
            run: 0,
            utf8: 9,
            utf16: 5
        }
    );
    let m = find(&[t], "😀");
    assert_eq!((m[0].start.utf16, m[0].end.utf16), (3, 5));
    // The unit count restarts in each run.
    let m = find(&["😀😀", "x😀y"], "y");
    assert_eq!(
        m[0].start,
        Pos {
            run: 1,
            utf8: 5,
            utf16: 3
        }
    );
}

#[test]
fn sharp_s_and_dotted_capital_i_follow_the_simple_mapping() {
    // ß stays ß: no full folding to ss.
    assert_eq!(find(&["straße"], "SS"), []);
    assert_eq!(find(&["STRASSE"], "ß"), []);
    assert_eq!(find(&["straße"], "ß").len(), 1);
    // Capital sharp s (U+1E9E) lower-cases to ß, so it finds it.
    assert_eq!(find(&["\u{1E9E}"], "ß").len(), 1);
    assert_eq!(find(&["ß"], "\u{1E9E}").len(), 1);
    // İ is i by the simple mapping: it matches i, I and İ, and one character.
    for t in ["İ", "i", "I"] {
        assert_eq!(find(&[t], "İ").len(), 1, "{t}");
        assert_eq!(find(&[t], "i").len(), 1, "{t}");
    }
    let m = find(&["xİy"], "iy");
    assert_eq!((m[0].start.utf8, m[0].end.utf8), (1, 4));
    // ı (dotless i) is its own letter; final sigma is not sigma.
    assert_eq!(find(&["ı"], "i"), []);
    assert_eq!(find(&["σας"], "σασ"), []);
    assert_eq!(find(&["ΣΑΣ"], "σασ").len(), 1);
}

#[test]
fn a_million_a_are_a_thousand_plus_and_the_scan_stops() {
    let page = "a".repeat(1_000_000);
    let mut f = Finder::new();
    f.find(&[&page], "a").unwrap();
    assert_eq!((f.matches().len(), f.count().capped), (1000, true));
    assert_eq!(f.label(), "1 of 1000+");
    // Many runs of one character.
    let runs: Vec<&str> = (0..1_000_000).map(|_| "a").collect();
    f.find(&runs, "a").unwrap();
    assert_eq!(f.label(), "1 of 1000+");
    // Whole word and a page where nothing is a word edge: no match, no cap.
    f.set_whole_word(true);
    f.find(&[&page], "a").unwrap();
    assert_eq!(f.label(), "0 of 0");
}

#[test]
fn a_ten_megabyte_page_takes_time_linear_in_it() {
    let t = std::time::Instant::now();
    // The worst case for a naive search: almost matches everywhere.
    let page = format!("{}b", "a".repeat(10 << 20));
    let q = format!("{}b", "a".repeat(255));
    let mut f = Finder::new();
    f.find(&[&page], &q).unwrap();
    assert_eq!(f.matches().len(), 1);
    assert_eq!(f.matches()[0].start.utf8, (10 << 20) - 255);
    // Whole-word, rejecting at every step.
    f.set_whole_word(true);
    f.find(&[&page], &"a".repeat(255)).unwrap();
    assert_eq!(f.matches().len(), 0);
    // Many small runs.
    let runs: Vec<String> = (0..200_000).map(|i| format!("run {i} ")).collect();
    let refs: Vec<&str> = runs.iter().map(String::as_str).collect();
    f.set_whole_word(false);
    f.find(&refs, "run 199999").unwrap();
    assert_eq!(f.matches().len(), 1);
    let took = t.elapsed();
    assert!(took.as_secs() < 20, "{took:?}");
}

/// A plain search to check the engine against: folded characters, left to right,
/// not overlapping, the whole-word edges.
fn naive(runs: &[&str], q: &str, whole: bool) -> Vec<(usize, usize)> {
    let text: Vec<(char, usize, usize)> = runs
        .iter()
        .enumerate()
        .flat_map(|(r, s)| s.char_indices().map(move |(i, c)| (c, r, i)))
        .collect();
    let q: Vec<char> = q.chars().flat_map(|c| c.to_lowercase().next()).collect();
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = Vec::new();
    let mut i = 0;
    while i + q.len() <= text.len() && !q.is_empty() {
        let hit = (0..q.len()).all(|k| text[i + k].0.to_lowercase().next() == Some(q[k]));
        let edges = !whole
            || ((!word(q[0]) || i == 0 || !word(text[i - 1].0))
                && (!word(q[q.len() - 1])
                    || i + q.len() == text.len()
                    || !word(text[i + q.len()].0)));
        if hit && edges {
            out.push((text[i].1, text[i].2));
            i += q.len();
        } else {
            i += 1;
        }
    }
    out
}

#[test]
fn the_engine_agrees_with_a_plain_search_and_refining_agrees_with_both() {
    let mut x = 0x2545_F491_4F6C_DD1Du64;
    let mut next = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let alphabet: Vec<char> = "abAB _.é".chars().collect();
    for round in 0..3000 {
        let mut runs: Vec<String> = Vec::new();
        for _ in 0..(1 + next() % 6) {
            let n = next() % 12;
            runs.push(
                (0..n)
                    .map(|_| alphabet[(next() % alphabet.len() as u64) as usize])
                    .collect(),
            );
        }
        let refs: Vec<&str> = runs.iter().map(String::as_str).collect();
        let whole = next() % 2 == 0;
        let mut f = Finder::new();
        f.set_whole_word(whole);
        let mut q = String::new();
        for _ in 0..(1 + next() % 5) {
            q.push(alphabet[(next() % alphabet.len() as u64) as usize]);
            f.find(&refs, &q).unwrap();
            let got: Vec<(usize, usize)> = f
                .matches()
                .iter()
                .map(|m| (m.start.run, m.start.utf8))
                .collect();
            assert_eq!(
                got,
                naive(&refs, &q, whole),
                "round {round}: {refs:?} {q:?} whole={whole}"
            );
            let mut fresh = Finder::new();
            fresh.set_whole_word(whole);
            fresh.find(&refs, &q).unwrap();
            assert_eq!(f.matches(), fresh.matches(), "round {round}");
            for m in f.matches() {
                let s = &refs[m.start.run][m.start.utf8..];
                assert!(!s.is_empty());
                assert!(m.end.run >= m.start.run);
            }
        }
    }
}
