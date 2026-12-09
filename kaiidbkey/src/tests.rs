//! What an integration test cannot see: the tables' shape and the unit forms'
//! boundaries.

use std::vec;
use std::vec::Vec;

use crate::codec::{binary_len, string_len, unit_len};
use crate::ident::{Table, is_part, is_start};
use crate::ident_table::{ID_CONTINUE, ID_START};

/// Each code point's membership, read from the table start to end rather than
/// by a binary search.
fn expand(table: Table) -> Vec<bool> {
    let mut v = vec![false; 0x11_0000];
    for &(lo, hi) in table {
        for c in lo..=hi {
            v[c as usize] = true;
        }
    }
    v
}

#[test]
fn the_tables_are_sorted_and_apart_so_a_binary_search_finds_every_entry() {
    for table in [ID_START, ID_CONTINUE] {
        for w in table.windows(2) {
            // Apart and not touching: a range's neighbours are outside it.
            assert!(w[0].0 <= w[0].1 && w[0].1 + 1 < w[1].0, "{w:x?}");
        }
        for &(lo, hi) in table {
            assert!(char::from_u32(lo).is_some() && char::from_u32(hi).is_some());
        }
    }
    // Every code point gets the table's answer, ASCII's fast path included,
    // plus ECMAScript's own: `$` and `_` start one, `$`, ZWNJ and ZWJ go on.
    let (start, part) = (expand(ID_START), expand(ID_CONTINUE));
    for c in (0..=0x10FFFF).filter_map(char::from_u32) {
        let i = c as usize;
        assert_eq!(is_start(c), start[i] || matches!(c, '$' | '_'), "{i:x}");
        let extra = matches!(c, '$' | '\u{200C}' | '\u{200D}');
        assert_eq!(is_part(c), part[i] || extra, "{i:x}");
    }
    // Every listed character is found; its neighbours outside are not.
    found_with_neighbours_outside(ID_START, is_start);
    found_with_neighbours_outside(ID_CONTINUE, is_part);
}

/// Each range's ends pass `test`, and the code points just outside it fail,
/// unless ECMAScript names them itself.
fn found_with_neighbours_outside(table: Table, test: fn(char) -> bool) {
    for &(lo, hi) in table {
        for c in [lo, hi].into_iter().filter_map(char::from_u32) {
            assert!(test(c), "{:x}", u32::from(c));
        }
        let outside = [lo.checked_sub(1), hi.checked_add(1)];
        for c in outside.into_iter().flatten().filter_map(char::from_u32) {
            if !matches!(c, '$' | '_' | '\u{200C}' | '\u{200D}') {
                assert!(!test(c), "{:x}", u32::from(c));
            }
        }
    }
}

#[test]
fn the_unit_forms_meet_at_their_boundaries() {
    assert_eq!(
        [0, 0x7E, 0x7F, 0x407E, 0x407F, 0xFFFF].map(unit_len),
        [1, 1, 2, 2, 3, 3]
    );
    assert_eq!(string_len(&[]), 2);
    assert_eq!(string_len(&[0x41, 0x100, 0xD800]), 2 + 1 + 2 + 3);
    assert_eq!(binary_len(&[0, 0xFD, 0xFE, 0xFF]), 2 + 1 + 1 + 2 + 2);
}

#[test]
fn every_start_may_also_continue() {
    for c in (0..=0x10FFFF).filter_map(char::from_u32) {
        if is_start(c) {
            assert!(is_part(c), "{:x}", u32::from(c));
        }
    }
}
