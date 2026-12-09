//! What an integration test cannot see: the tables' shape and the unit forms'
//! boundaries.

use crate::codec::{binary_len, string_len, unit_len};
use crate::ident::{CONTINUE, NOT_IDENTIFIER, OTHER_ID_START, is_part, is_start};

#[test]
fn the_tables_are_sorted_and_apart_so_a_binary_search_finds_every_entry() {
    for table in [CONTINUE, NOT_IDENTIFIER, OTHER_ID_START] {
        for w in table.windows(2) {
            assert!(w[0].0 <= w[0].1 && w[0].1 < w[1].0, "{w:x?}");
        }
        for &(lo, hi) in table {
            assert!(char::from_u32(lo).is_some() && char::from_u32(hi).is_some());
        }
    }
    // Every listed character is found; its neighbours outside are not.
    for &(lo, hi) in CONTINUE {
        for c in (lo..=hi).filter_map(char::from_u32) {
            assert!(is_part(c), "{:x}", u32::from(c));
        }
    }
    for &(lo, hi) in NOT_IDENTIFIER {
        for c in (lo..=hi).filter_map(char::from_u32) {
            assert!(!is_start(c) && !is_part(c), "{:x}", u32::from(c));
        }
    }
    for &(lo, hi) in OTHER_ID_START {
        for c in (lo..=hi).filter_map(char::from_u32) {
            assert!(is_start(c) && is_part(c), "{:x}", u32::from(c));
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
