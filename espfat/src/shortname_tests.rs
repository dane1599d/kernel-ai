//! The entries read back by the directory reader's own long-name logic.

use super::*;
use crate::dir::Long;
use alloc::string::{String, ToString};

fn u(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn text(b: &[u8; 11]) -> String {
    let base = String::from_utf8_lossy(&b[..8]).trim_end().to_string();
    let ext = String::from_utf8_lossy(&b[8..]).trim_end().to_string();
    match ext.is_empty() {
        true => base,
        false => alloc::format!("{base}.{ext}"),
    }
}

/// What the directory reader makes of `p`'s entries.
fn read_back(p: &Plan) -> Option<Vec<u16>> {
    let mut long = Long::new();
    for e in &p.entries {
        long.take(e);
    }
    long.name(&p.short).map(<[u16]>::to_vec)
}

#[test]
fn entries_read_back_for_every_length() {
    for len in 1..=MAX_UNITS {
        let name: Vec<u16> = (0..len)
            .map(|i| {
                if i % 7 == 6 {
                    0x4E16
                } else {
                    0x61 + (i % 26) as u16
                }
            })
            .collect();
        let p = plan(&name, |_| false).unwrap();
        let want = clean(&name).unwrap();
        if p.entries.is_empty() {
            assert!(fits_short(want).is_some(), "{len}");
            continue;
        }
        assert_eq!(p.entries.len(), len.div_ceil(13), "{len}");
        assert_eq!(read_back(&p).as_deref(), Some(want), "{len}");
        // The first entry on disk is the last part, marked.
        assert_eq!(p.entries[0][0], 0x40 | len.div_ceil(13) as u8);
        assert_eq!(p.entries.last().unwrap()[0] & 0x1F, 1);
        let marked = p.entries.iter().filter(|e| e[0] & 0x40 != 0).count();
        assert_eq!(marked, 1, "{len}");
    }
}

#[test]
fn the_reader_refuses_entries_for_another_short_name() {
    let p = plan(&u("A long name here.txt"), |_| false).unwrap();
    let mut other = p.short;
    other[0] ^= 1;
    let mut long = Long::new();
    for e in &p.entries {
        long.take(e);
    }
    assert!(long.name(&other).is_none());
}

#[test]
fn a_tail_leaves_room_in_eight() {
    let b = *b"ABCDEFGHTXT";
    assert_eq!(text(&with_tail(&b, 1)), "ABCDEF~1.TXT");
    assert_eq!(text(&with_tail(&b, 10)), "ABCDE~10.TXT");
    assert_eq!(text(&with_tail(&b, 999_999)), "A~999999.TXT");
    let short = *b"AB         ";
    assert_eq!(text(&with_tail(&short, 1)), "AB~1");
    assert_eq!(&with_tail(&short, 1)[..8], b"AB~1    ");
}
