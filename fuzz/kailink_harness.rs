//! The `kailink_link` fuzz target's body (P8 row 1; ADR 0012 D3-D4): a
//! relocatable Wasm object `wcc -c` wrote, or anything shaped like one, linked
//! into a session that already holds some definitions, through the public
//! `Session::link` (the object reader is private). `fuzz_targets/kailink_link.rs`
//! calls [`kailink_link`] with libFuzzer's input, and `kailink/tests/hostile.rs`
//! includes this file and runs it over the fixtures. It must return for any
//! input, and any module the linker accepts must be well formed to wasmparser.

#![allow(dead_code)]

use std::cell::OnceCell;

use kailink::{FuncType, Layout, Session, ValType};

/// The fixtures the session holds, so an object that uses them links.
const DEFINERS: [(&str, &[u8]); 5] = [
    (
        "define_sq",
        include_bytes!("../kailink/tests/fixtures/define_sq.o"),
    ),
    (
        "global",
        include_bytes!("../kailink/tests/fixtures/global.o"),
    ),
    ("fib", include_bytes!("../kailink/tests/fixtures/fib.o")),
    (
        "redefine0",
        include_bytes!("../kailink/tests/fixtures/redefine0.o"),
    ),
    (
        "redefine1",
        include_bytes!("../kailink/tests/fixtures/redefine1.o"),
    ),
];

/// The `kai` imports the fixtures use: `print_i64`, `print_str` and `need`.
pub fn allow(field: &str, ty: &FuncType) -> bool {
    use ValType::{I32, I64};
    let want: (&[ValType], &[ValType]) = match field {
        "print_i64" => (&[I64], &[]),
        "print_str" => (&[I32, I32], &[]),
        "need" => (&[I64], &[I64]),
        _ => return false,
    };
    ty.params == want.0 && ty.results == want.1
}

/// A session where the definers are committed.
pub fn rich_session() -> Session {
    let mut session = Session::new(Layout::default());
    for (name, object) in DEFINERS {
        let linked = session
            .link(object, &allow)
            .unwrap_or_else(|e| panic!("{name}: {e:?}"));
        session.commit(&linked);
    }
    session
}

pub fn well_formed(wasm: &[u8]) {
    for payload in wasmparser::Parser::new(0).parse_all(wasm) {
        payload.expect("kailink wrote a malformed module");
    }
}

thread_local! {
    static SESSION: OnceCell<Session> = const { OnceCell::new() };
}

pub fn kailink_link(data: &[u8]) {
    SESSION.with(|cell| {
        let session = cell.get_or_init(rich_session);
        if let Ok(linked) = session.link(data, &allow) {
            well_formed(&linked.wasm);
        }
    });
}
