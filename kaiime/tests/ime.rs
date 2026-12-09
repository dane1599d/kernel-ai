use kaiime::jamo::{BASE, L_COUNT, T_COUNT, V_COUNT, key_jamo};
use kaiime::{Ime, Step};

/// Types keys (an upper-case letter is Shift), ending with a space that the
/// method does not use; returns everything committed and the final preedit
/// before the space.
fn type_str(keys: &str) -> (String, String) {
    let mut ime = Ime::new();
    let mut out = String::new();
    for k in keys.chars() {
        let s = ime.key(k, false);
        assert!(s.handled, "{k}");
        out.push_str(s.commit.as_str());
    }
    let pre = ime.preedit().as_str().to_string();
    let s = ime.key(' ', false);
    assert!(!s.handled);
    out.push_str(s.commit.as_str());
    (out, pre)
}

#[test]
fn hangul_is_composed_from_the_keys() {
    assert_eq!(type_str("gksrmf"), ("한글".to_string(), "글".to_string()));
    assert_eq!(type_str("dk"), ("아".to_string(), "아".to_string()));
    assert_eq!(type_str("gkf"), ("할".to_string(), "할".to_string()));
    assert_eq!(type_str("glg").0, "힣");
    assert_eq!(type_str("rk").0, "가");
    assert_eq!(type_str("rkr").0, "각");
    // Tense consonants with Shift.
    assert_eq!(type_str("Rk").0, "까");
    assert_eq!(type_str("Qk").0, "빠");
    assert_eq!(type_str("Ek").0, "따");
    assert_eq!(type_str("Wk").0, "짜");
    assert_eq!(type_str("Tk").0, "싸");
    // A tense final, and a tense that cannot be one.
    assert_eq!(type_str("rkR").0, "갂");
    assert_eq!(type_str("rkT").0, "갔");
    assert_eq!(type_str("rkE").0, "가ㄸ");
    // The shifted vowels.
    assert_eq!(type_str("do").0, "애");
    assert_eq!(type_str("dO").0, "얘");
    assert_eq!(type_str("dp").0, "에");
    assert_eq!(type_str("dP").0, "예");
}

#[test]
fn compound_vowels_and_double_finals() {
    assert_eq!(type_str("hk").0, "ㅘ");
    assert_eq!(type_str("rhk").0, "과");
    assert_eq!(type_str("rho").0, "괘");
    assert_eq!(type_str("rhl").0, "괴");
    assert_eq!(type_str("rnj").0, "궈");
    assert_eq!(type_str("rnp").0, "궤");
    assert_eq!(type_str("rnl").0, "귀");
    assert_eq!(type_str("rml").0, "긔");
    assert_eq!(type_str("rkqt").0, "값");
    assert_eq!(type_str("dkfg").0, "앓");
    assert_eq!(type_str("dksw").0, "앉");
    assert_eq!(type_str("dksg").0, "않");
}

#[test]
fn a_final_moves_to_the_next_syllable_before_a_vowel() {
    // 각 + ㅏ is 가가; 값 + ㅏ is 갑사.
    assert_eq!(type_str("rkrk"), ("가가".to_string(), "가".to_string()));
    assert_eq!(type_str("rkqtk"), ("갑사".to_string(), "사".to_string()));
    // 읽 + ㅏ: the second of ㄺ moves: 일가.
    assert_eq!(type_str("dlfrk"), ("일가".to_string(), "가".to_string()));
    // A compound vowel is not split before a vowel; the next vowel starts bare.
    assert_eq!(type_str("rhkk"), ("과ㅏ".to_string(), "ㅏ".to_string()));
}

#[test]
fn a_vowel_with_no_initial_is_a_bare_jamo_and_no_filler_is_added() {
    assert_eq!(type_str("k").0, "ㅏ");
    assert_eq!(type_str("kk").0, "ㅏㅏ");
    assert_eq!(type_str("hk").0, "ㅘ");
    assert_eq!(type_str("hkk").0, "ㅘㅏ");
    // A lone consonant before another, and a double that needs a vowel.
    assert_eq!(type_str("rr").0, "ㄱㄱ");
    assert_eq!(type_str("rt").0, "ㄱㅅ");
    assert_eq!(type_str("kr").0, "ㅏㄱ");
}

#[test]
fn backspace_takes_one_jamo_at_a_time() {
    let mut ime = Ime::new();
    for k in "rkqt".chars() {
        ime.key(k, false);
    }
    let mut seen = Vec::new();
    loop {
        let s = ime.backspace();
        if !s.handled {
            break;
        }
        assert!(s.commit.is_empty());
        seen.push(s.preedit.as_str().to_string());
    }
    assert_eq!(seen, ["갑", "가", "ㄱ", ""]);
    // Nothing being made: not handled, the caller deletes.
    assert_eq!(ime.backspace(), Step::default());
    // A compound vowel comes apart: 과 -> 고 -> ㄱ.
    for k in "rhk".chars() {
        ime.key(k, false);
    }
    assert_eq!(ime.backspace().preedit, "고");
    assert_eq!(ime.backspace().preedit, "ㄱ");
}

#[test]
fn focus_loss_commits_what_stands_and_reset_drops_it() {
    let mut ime = Ime::new();
    for k in "gks".chars() {
        ime.key(k, false);
    }
    let s = ime.commit();
    assert_eq!(
        (s.commit.as_str(), s.preedit.as_str(), s.handled),
        ("한", "", true)
    );
    assert!(!ime.commit().handled);
    ime.key('r', false);
    ime.reset();
    assert!(ime.preedit().is_empty());
}

#[test]
fn a_key_that_is_not_a_jamo_key_flushes_and_is_left_to_the_caller() {
    for k in [' ', '1', '.', '\n', '\u{8}', 'é', '한', '\0', '😀'] {
        let mut ime = Ime::new();
        for c in "gk".chars() {
            ime.key(c, false);
        }
        let s = ime.key(k, false);
        assert_eq!((s.commit.as_str(), s.handled), ("하", false), "{k:?}");
        assert!(ime.preedit().is_empty());
    }
    // With nothing being made it commits nothing.
    let s = Ime::new().key('1', true);
    assert!(s.commit.is_empty() && !s.handled);
}

/// Every syllable of Unicode's block, typed from the keys of its own initial,
/// vowel and final, comes out as that syllable, and decomposes by Unicode's
/// own arithmetic back to the same indexes.
#[test]
fn every_initial_vowel_final_triple_is_the_syllable_unicode_has() {
    let key_of = |j: char| {
        ('a'..='z')
            .flat_map(|k| [(k, false), (k, true)])
            .find(|&(k, s)| key_jamo(k, s) == Some(j))
    };
    let typed = |ime: &mut Ime, j: char| {
        let (k, s) = key_of(j).unwrap_or_else(|| panic!("no key for {j}"));
        ime.key(k, s);
    };
    // Initials, vowel pairs and final pairs in the order Unicode lists them,
    // each as the keys that make it.
    let lead = "ㄱㄲㄴㄷㄸㄹㅁㅂㅃㅅㅆㅇㅈㅉㅊㅋㅌㅍㅎ";
    let vowel: [&str; 21] = [
        "ㅏ", "ㅐ", "ㅑ", "ㅒ", "ㅓ", "ㅔ", "ㅕ", "ㅖ", "ㅗ", "ㅗㅏ", "ㅗㅐ", "ㅗㅣ", "ㅛ", "ㅜ",
        "ㅜㅓ", "ㅜㅔ", "ㅜㅣ", "ㅠ", "ㅡ", "ㅡㅣ", "ㅣ",
    ];
    let tail: [&str; 28] = [
        "", "ㄱ", "ㄲ", "ㄱㅅ", "ㄴ", "ㄴㅈ", "ㄴㅎ", "ㄷ", "ㄹ", "ㄹㄱ", "ㄹㅁ", "ㄹㅂ", "ㄹㅅ",
        "ㄹㅌ", "ㄹㅍ", "ㄹㅎ", "ㅁ", "ㅂ", "ㅂㅅ", "ㅅ", "ㅆ", "ㅇ", "ㅈ", "ㅊ", "ㅋ", "ㅌ", "ㅍ",
        "ㅎ",
    ];
    assert_eq!((lead.chars().count() as u32, L_COUNT), (19, 19));
    assert_eq!((vowel.len() as u32, V_COUNT), (21, 21));
    assert_eq!((tail.len() as u32, T_COUNT), (28, 28));
    let mut count = 0;
    for (l, lc) in lead.chars().enumerate() {
        for (v, vs) in vowel.iter().enumerate() {
            for (t, ts) in tail.iter().enumerate() {
                let mut ime = Ime::new();
                typed(&mut ime, lc);
                vs.chars()
                    .chain(ts.chars())
                    .for_each(|j| typed(&mut ime, j));
                let s = ime.key(' ', false);
                let want = char::from_u32(BASE + ((l * 21 + v) * 28 + t) as u32).unwrap();
                assert_eq!(s.commit.as_str(), want.to_string(), "{lc}{vs}{ts}");
                // Unicode's decomposition of what came out.
                let idx = u32::from(want) - 0xAC00;
                assert_eq!(
                    (idx / 588, idx % 588 / 28, idx % 28),
                    (l as u32, v as u32, t as u32)
                );
                count += 1;
            }
        }
    }
    assert_eq!(count, 11_172);
}
