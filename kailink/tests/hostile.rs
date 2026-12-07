//! Hostile objects: mutated and truncated wcc objects never panic the linker, and
//! whatever it accepts it writes as a well-formed module.

mod common;

#[path = "../../fuzz/kailink_harness.rs"]
mod harness;
#[path = "../../testkit/hostile.rs"]
mod hostile;

use common::{FIXTURES, allow, fixture};
use kailink::{Layout, Session};

fn well_formed(wasm: &[u8]) {
    for payload in wasmparser::Parser::new(0).parse_all(wasm) {
        payload.expect("kailink wrote a malformed module");
    }
}

/// A session where every fixture's undefined names are defined.
fn rich_session() -> Session {
    let mut session = Session::new(Layout::default());
    for name in ["define_sq", "global", "fib", "redefine0", "redefine1"] {
        let linked = session.link(&fixture(name), &allow).unwrap();
        session.commit(&linked);
    }
    session
}

#[test]
fn mutated_objects_never_panic() {
    let session = rich_session();
    for (i, name) in FIXTURES.iter().enumerate() {
        let sample = fixture(name);
        hostile::fuzz(&sample, 0x4b41 + i as u64, 500, |bytes| {
            if let Ok(linked) = session.link(bytes, &allow) {
                well_formed(&linked.wasm);
            }
        });
    }
}

#[test]
fn truncated_objects_never_panic() {
    let session = rich_session();
    for name in FIXTURES {
        hostile::truncations(&fixture(name), |_, bytes| {
            if let Ok(linked) = session.link(bytes, &allow) {
                well_formed(&linked.wasm);
            }
        });
    }
}

#[test]
fn every_fixture_links_to_a_well_formed_module() {
    let session = rich_session();
    for name in FIXTURES {
        if let Ok(linked) = session.link(&fixture(name), &allow) {
            well_formed(&linked.wasm);
        }
    }
}

/// The fuzz target's body (`fuzz/kailink_harness.rs`, with its own session)
/// over each fixture and mutations of it.
#[test]
fn the_fuzz_target_returns_for_the_fixtures_and_their_mutations() {
    for (i, name) in FIXTURES.iter().enumerate() {
        let sample = fixture(name);
        harness::kailink_link(&sample);
        hostile::fuzz(&sample, 0xF11 + i as u64, 300, harness::kailink_link);
    }
}

/// The input libFuzzer's out-of-memory report named: a reloc section whose
/// count (about 247 million) is far past its bytes. It was a `with_capacity`
/// of the count; it must give an error or link, and allocate by the input.
#[test]
fn a_reloc_count_past_the_section_is_an_error_not_an_allocation() {
    let object = include_bytes!("fixtures/reloc_count_huge.o");
    harness::kailink_link(object);
    assert!(rich_session().link(object, &allow).is_err());
}

/// The second out-of-memory input (fuzz run 46343790818): a data section of 25
/// bytes whose segment count is 0xBFFFFFFF, which sized `segment_align`.
#[test]
fn a_data_count_past_the_section_is_an_error_not_an_allocation() {
    let object = include_bytes!("fixtures/data_count_huge.o");
    harness::kailink_link(object);
    assert!(rich_session().link(object, &allow).is_err());
}

/// Writes the `kailink_link` target's seeds to `$FUZZ_SEED_DIR/kailink_link/`:
/// each fixture object, named for it.
#[test]
#[ignore = "writes the fuzz corpus seeds; fuzz.yml runs it"]
fn write_fuzz_seeds() {
    let dir = std::env::var("FUZZ_SEED_DIR").expect("FUZZ_SEED_DIR names the corpus folder");
    let folder = std::path::Path::new(&dir).join("kailink_link");
    std::fs::create_dir_all(&folder).unwrap();
    for name in FIXTURES {
        std::fs::write(folder.join(name), fixture(name)).unwrap();
    }
    let huge = include_bytes!("fixtures/reloc_count_huge.o");
    std::fs::write(folder.join("reloc_count_huge"), huge).unwrap();
    let huge = include_bytes!("fixtures/data_count_huge.o");
    std::fs::write(folder.join("data_count_huge"), huge).unwrap();
}
