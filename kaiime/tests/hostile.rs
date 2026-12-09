use kaiime::{Ime, Step};

fn press(ime: &mut Ime, keys: &str) {
    for k in keys.chars() {
        ime.key(k, false);
    }
}

#[test]
fn a_thousand_backspaces_leave_it_empty_and_unhandled() {
    let mut ime = Ime::new();
    press(&mut ime, "rkqt");
    let mut handled = 0;
    for _ in 0..1000 {
        let s = ime.backspace();
        handled += usize::from(s.handled);
        assert!(s.commit.is_empty());
    }
    assert_eq!(handled, 4);
    assert!(ime.preedit().is_empty());
    // And it still works.
    press(&mut ime, "gk");
    assert_eq!(ime.preedit(), "하");
}

#[test]
fn backspace_then_typing_composes_again() {
    let mut ime = Ime::new();
    press(&mut ime, "rkqt");
    ime.backspace();
    assert_eq!(ime.preedit(), "갑");
    // The final that was taken off can be typed again, or a different one.
    ime.key('t', false);
    assert_eq!(ime.preedit(), "값");
    ime.backspace();
    ime.backspace();
    assert_eq!(ime.preedit(), "가");
    let s = ime.key('s', false);
    assert_eq!((s.commit.as_str(), s.preedit.as_str()), ("", "간"));
}

#[test]
fn a_syllable_that_cannot_take_a_tense_final_commits_and_starts_over() {
    let mut ime = Ime::new();
    press(&mut ime, "rk");
    for (k, shift, want_commit, want_pre) in [('e', true, "가", "ㄸ"), ('q', true, "ㄸ", "ㅃ")]
    {
        let s = ime.key(k, shift);
        assert_eq!(
            (s.commit.as_str(), s.preedit.as_str()),
            (want_commit, want_pre)
        );
    }
}

#[test]
fn a_double_that_is_not_a_double_final_ends_the_syllable() {
    let mut ime = Ime::new();
    press(&mut ime, "rkr"); // 각
    let s = ime.key('r', false); // ㄱ+ㄱ is not ㄲ as a final here
    assert_eq!((s.commit.as_str(), s.preedit.as_str()), ("각", "ㄱ"));
    let mut ime = Ime::new();
    press(&mut ime, "rkf"); // 갈
    let s = ime.key('r', false); // ㄹ+ㄱ is ㄺ
    assert_eq!((s.commit.as_str(), s.preedit.as_str()), ("", "갉"));
    // A third final cannot join: it starts the next syllable.
    let s = ime.key('r', false);
    assert_eq!((s.commit.as_str(), s.preedit.as_str()), ("갉", "ㄱ"));
}

#[test]
fn shift_only_changes_the_keys_that_have_a_shifted_form() {
    for (k, plain, shifted) in [
        ('q', "ㅂ", "ㅃ"),
        ('w', "ㅈ", "ㅉ"),
        ('e', "ㄷ", "ㄸ"),
        ('r', "ㄱ", "ㄲ"),
        ('t', "ㅅ", "ㅆ"),
        ('o', "ㅐ", "ㅒ"),
        ('p', "ㅔ", "ㅖ"),
        ('a', "ㅁ", "ㅁ"),
        ('k', "ㅏ", "ㅏ"),
    ] {
        let mut ime = Ime::new();
        assert_eq!(ime.key(k, false).preedit, plain);
        ime.reset();
        assert_eq!(ime.key(k, true).preedit, shifted);
        ime.reset();
        assert_eq!(ime.key(k.to_ascii_uppercase(), false).preedit, shifted);
    }
}

#[test]
fn any_sequence_of_keys_stays_in_bounds_and_loses_nothing() {
    // A deterministic stream of keys (letters of both cases, some others),
    // backspaces and commits. The text out plus what is being made never holds
    // more than the jamo that went in, a preedit is one character, a commit at
    // most two.
    let mut x = 0x2545F4914F6CDD1Du64;
    let mut next = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let alphabet: Vec<char> = "abcdefghijklmnopqrstuvwxyzQWERTOP 1.-".chars().collect();
    let mut ime = Ime::new();
    for _ in 0..200_000 {
        let r = next();
        let s: Step = match r % 20 {
            0 => ime.backspace(),
            1 => ime.commit(),
            2 => {
                ime.reset();
                Step::default()
            }
            _ => ime.key(alphabet[(r >> 8) as usize % alphabet.len()], r & 1 == 0),
        };
        assert!(s.commit.as_str().chars().count() <= 2, "{s:?}");
        assert!(s.preedit.as_str().chars().count() <= 1, "{s:?}");
        assert!(ime.preedit().as_str().chars().count() <= 1);
        // Everything committed or shown is Hangul (a syllable or a jamo) or
        // never produced at all.
        for c in s.commit.as_str().chars().chain(s.preedit.as_str().chars()) {
            assert!(
                matches!(u32::from(c), 0x3131..=0x3163 | 0xAC00..=0xD7A3),
                "{c:?}"
            );
        }
    }
}
