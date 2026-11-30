//! The `kai_index` fuzz target's body (ADR 0013 section 4; P8 row 1): a
//! `kai-index 1` file as the `index` volume holds it. `fuzz_targets/kai_index.rs`
//! calls [`kai_index`] with libFuzzer's input, and `semindex/tests/hostile.rs`
//! includes this file and runs it over a sample's mutations and prefixes, with
//! its allocation check around the call (a fuzz binary cannot take testkit's
//! allocator). It must return for any input. What is read is no more than the
//! file's bytes could hold, and the committed part of it reads again, by
//! itself, as the same index with nothing torn.
//!
//! semindex brings `infer`, `bpe`, `gguf`, `quant` and `cpufeat` into the fuzz
//! graph; they are the workspace's own crates, with no new external one.

#![allow(dead_code)]

use semindex::format::{Header, open};

pub fn kai_index(bytes: &[u8]) {
    let header = Header::default();
    let Ok(opened) = open(bytes, &header) else {
        return;
    };
    assert!(opened.committed <= bytes.len());
    assert!(opened.index.chunks() <= bytes.len());
    assert_eq!(opened.torn, opened.committed < bytes.len());
    let again = open(&bytes[..opened.committed], &header).expect("the committed part reads");
    assert!(!again.torn);
    assert_eq!(again.committed, opened.committed);
    assert_eq!(again.index.generation, opened.index.generation);
    assert_eq!(again.index.files().count(), opened.index.files().count());
    assert_eq!(again.index.chunks(), opened.index.chunks());
}
