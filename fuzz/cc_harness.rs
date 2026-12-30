//! The `cc_wire` and `cc_entry` fuzz targets' bodies (ADR 0012 section 6; P8
//! row 1): the `kai-cc 1` wire between `cc` and the shell, which carries
//! replies built from model-written C, and the entries `cc` prepares from it.
//! `fuzz_targets/cc_wire.rs` and `cc_entry.rs` call [`cc_wire`] and
//! [`cc_entry`] with libFuzzer's input, and `promptcore/tests/hostile.rs`
//! includes this file and runs [`request`], [`reply`] and [`entry`] over its
//! samples, prefixes and mutations, with its allocation checks around them
//! (a fuzz binary cannot take testkit's allocator). All must return for any
//! input.
//!
//! `cc_wire`'s first byte picks the reader: an even one reads the rest as a
//! request (`Request::parse`), which gives back the same text if it reads; an
//! odd one as a reply (`parse_reply`), whose records pushed into a reply of no
//! limit give back the same bytes, the last of them terminal. `cc_entry`'s
//! input is an entry's text, prepared in a session holding a few definitions,
//! in each mode.

#![allow(dead_code)]

use std::cell::OnceCell;

use promptcore::wire::{Record, Reply, Request, parse_reply};
use promptcore::{Defs, MAX_REPEATED, Mode, open};

/// A request that reads gives back the same text.
pub fn request(bytes: &[u8]) {
    let Ok(text) = core::str::from_utf8(bytes) else {
        return;
    };
    if let Ok(request) = Request::parse(text) {
        assert_eq!(request.text(), text);
    }
}

/// Records of a reply that reads, pushed again, give back the same bytes.
pub fn reply(bytes: &[u8]) {
    if let Ok(records) = parse_reply(bytes) {
        let mut again = Reply::new(usize::MAX);
        for record in &records {
            again.push(record).unwrap();
        }
        assert_eq!(again.into_bytes(), bytes);
        assert!(records.last().is_some_and(Record::terminal));
    }
}

/// A session holding a function, a type and a procedure.
pub fn session() -> Defs {
    let mut defs = Defs::new();
    for (seq, entry) in [
        "I64 Twice(I64 x) { return x + x; }",
        "typedef long long Big;",
        "U0 Bye(void) { }",
    ]
    .iter()
    .enumerate()
    {
        let p = defs.prepare(seq as u64, entry, Mode::Eval).unwrap();
        defs.commit(seq as u64, p.defs, &p.drops);
    }
    defs
}

/// A crash libFuzzer found: one type name of 52 bytes for 20 names, more text
/// than [`entry`] allowed while it took the unit for linear in the entry.
pub const MANY_NAMES: &str = "typedefyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyy else#deo n,nn,nnn,n,ne n,n,o n,ndouble,n,no n,n,nnn,n,n n,n,o n,n,nnn,n,nn nl";

/// An entry is prepared or refused in each mode; what is prepared is bounded by
/// the entry's size.
pub fn entry(defs: &Defs, bytes: &[u8]) {
    let Ok(text) = core::str::from_utf8(bytes) else {
        return;
    };
    let _ = open(text);
    for mode in [Mode::Eval, Mode::Replay] {
        if let Ok(p) = defs.prepare(9, text, mode) {
            // The unit is the prelude, the entry's text a few times over, fixed
            // wrappers, and each declaration's type once for each of its names.
            // A type of S bytes and N names, two bytes each with their commas,
            // take S + 2N of the entry, so S * N is at most an eighth of its
            // length squared; a quarter allows for spaces `split` adds, and
            // promptcore refuses more than MAX_REPEATED.
            let prelude = defs.prelude(&[]).len();
            let repeated = (text.len() * text.len() / 4).min(MAX_REPEATED);
            let most = 64 + prelude + 8 * text.len() + repeated;
            assert!(p.source.len() <= most, "{text:?}");
            assert!(p.defs.len() <= text.len());
        }
    }
}

pub fn cc_wire(data: &[u8]) {
    let Some((&which, rest)) = data.split_first() else {
        return;
    };
    if which % 2 == 0 {
        request(rest);
    } else {
        reply(rest);
    }
}

thread_local! {
    static SESSION: OnceCell<Defs> = const { OnceCell::new() };
}

pub fn cc_entry(data: &[u8]) {
    SESSION.with(|cell| entry(cell.get_or_init(session), data));
}
