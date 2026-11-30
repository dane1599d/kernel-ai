//! The `kaimem_text` fuzz target's body (ADR 0013 section 3; P8 row 1): a
//! `kai-memory 1` file as the `memory` volume holds it, where anyone with the
//! person's files can edit it. `fuzz_targets/kaimem_text.rs` calls
//! [`kaimem_text`] with libFuzzer's input, and `kaimem/tests/hostile.rs`
//! includes this file and runs it over a sample file's mutations and prefixes.
//! It must return for any input: a bad header refuses the whole file, a bad
//! record is skipped and reported. What is read keeps the store's rules (ids
//! below the next one and never twice, no text twice in a scope, at most the
//! store's count, each text one line of at most the limit), every line is in a
//! record read or one skipped, and it writes back as a file that reads back as
//! the same memories with nothing skipped, and that is its own canonical form.
//! (The test also holds the allocation to the bytes; a fuzz binary cannot
//! take testkit's allocator.)

#![allow(dead_code)]

use kaimem::record::{Decoded, HEADER, MAX_MEMORIES, MAX_TEXT, decode, encode};

pub fn kaimem_text(data: &[u8]) {
    let text = String::from_utf8_lossy(data);
    let Ok(Decoded {
        next,
        memories,
        skipped,
    }) = decode(&text)
    else {
        assert!(!header_ok(&text), "{text:?} has a header and was refused");
        return;
    };
    assert!(memories.len() <= MAX_MEMORIES);
    for (i, memory) in memories.iter().enumerate() {
        assert!(memory.id < next, "{text:?}");
        assert!(!memories[..i].iter().any(|m| m.id == memory.id), "{text:?}");
        assert!(
            !memories[..i]
                .iter()
                .any(|m| m.scope == memory.scope && m.text.eq_ignore_ascii_case(&memory.text)),
            "{text:?}"
        );
        assert!(memory.text.len() <= MAX_TEXT && !memory.text.contains('\n'));
    }
    let lines = text.lines().count();
    let reported: usize = skipped.iter().map(|s| s.last + 1 - s.first).sum();
    assert_eq!(2 * memories.len() + reported, lines - 1, "{text:?}");
    for pair in skipped.windows(2) {
        assert!(pair[0].last < pair[1].first, "{skipped:?}");
    }
    let written = encode(next, &memories);
    let again = decode(&written).unwrap();
    assert_eq!((again.next, &again.memories), (next, &memories), "{text:?}");
    assert!(again.skipped.is_empty(), "{text:?}");
    assert_eq!(encode(next, &again.memories), written, "{text:?}");
}

/// Whether `text`'s first line is a `kai-memory 1` header.
fn header_ok(text: &str) -> bool {
    text.lines()
        .next()
        .and_then(|line| line.strip_prefix(HEADER)?.strip_prefix(" next="))
        .is_some_and(|next| next.parse::<u64>().is_ok())
}
