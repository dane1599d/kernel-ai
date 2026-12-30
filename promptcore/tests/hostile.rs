//! Hostile entries and messages: cut, mutated or bent at every byte, an entry
//! is prepared or refused with a line, never a panic, and a message is read or
//! refused; what reads writes back as the same bytes. Work and memory stay
//! bounded by the input.

#[path = "../../fuzz/cc_harness.rs"]
mod harness;
#[path = "../../testkit/hostile.rs"]
mod hostile;

use harness::session;
use promptcore::wire::{Request, parse_reply};
use promptcore::{Defs, Mode};

const ENTRY: &str = "#define N 3\n#include <string.h>\n\
typedef struct { I64 x, y; } Pt;\n\
struct Point { I64 x; } here = {1};\n\
enum Color { RED, GREEN = (1 + 1), BLUE };\n\
static I64 k = 2;\n\
const char *const names[N] = {\"a\", \"b\", \"c\"};\n\
I64 Sq(I64 x) { if (x < 0) { return -x * x; } else return x * x; }\n\
U0 Hi() { for (I64 i = 0; i < N; i++) Print(\"%d\\n\", i); }\n\
I64 y = Sq(3), *p = &y;\n\
do { y--; } while (y > 0);\n\
\"x=%d\\n\", y;\n\
Hi;\n\
/* the end */ Sq(y)";

/// The harness's `entry`, with its work held to the input's size.
fn entry(defs: &Defs, bytes: &[u8]) {
    let ((), peak) = hostile::peak_alloc(|| harness::entry(defs, bytes));
    assert!(
        peak <= 64 * 1024 + 64 * bytes.len(),
        "{peak} bytes for {} bytes",
        bytes.len()
    );
}

#[test]
fn the_sample_entry_prepares() {
    let defs = session();
    let p = defs.prepare(9, ENTRY, Mode::Eval).unwrap();
    assert!(p.run.is_some() && p.fallback.is_some());
    assert!(p.defs.len() >= 10, "{:?}", p.defs);
}

#[test]
fn mutated_entries_are_prepared_or_refused() {
    let defs = session();
    hostile::fuzz(ENTRY.as_bytes(), 12, 20_000, |bytes| entry(&defs, bytes));
    hostile::truncations(ENTRY.as_bytes(), |_, cut| entry(&defs, cut));
}

#[test]
fn bent_entries_are_prepared_or_refused() {
    let defs = session();
    let words = [
        "{",
        "}",
        "(",
        ")",
        "[",
        "]",
        ";",
        ",",
        "=",
        "\"",
        "'",
        "/*",
        "*/",
        "#",
        "\\\n",
        "if",
        "else",
        "do",
        "while",
        "typedef",
        "struct",
        "enum",
        "static",
        "const",
        "__attribute__",
        "\n#if 1\n",
        "\n#define\n",
        "\n#include <\n",
        "Hi",
        "Sq",
        "\u{0}",
        "é",
    ];
    let mut rng = hostile::XorShift::new(0x12c);
    for _ in 0..20_000 {
        let mut text = String::from(ENTRY);
        for _ in 0..1 + rng.below(3) {
            let mut at = rng.below(text.len() + 1);
            while !text.is_char_boundary(at) {
                at -= 1;
            }
            text.insert_str(at, words[rng.below(words.len())]);
        }
        entry(&defs, text.as_bytes());
    }
}

#[test]
fn deep_and_long_entries_stay_bounded() {
    let defs = session();
    let max = promptcore::MAX_ENTRY;
    for text in [
        "(".repeat(max),
        "{".repeat(max / 2) + &"}".repeat(max / 2),
        "if (1) ".repeat(max / 7),
        "do ".repeat(max / 3),
        "I64 ".repeat(max / 4),
        "x,".repeat(max / 2),
        "\"".repeat(max),
        "/*".repeat(max / 2),
        "#define A\n".repeat(max / 10),
        "enum { ".to_string() + &"A,".repeat(max / 2 - 8) + "};",
        "struct S { ".to_string() + &"struct S { ".repeat(max / 12),
        // Half type, half names: the type is written again for each name.
        "typedef ".to_string() + &"const ".repeat(max / 12) + "int " + &"a,".repeat(max / 4 - 8),
        "extern ".to_string() + &"const ".repeat(max / 12) + "int " + &"a,".repeat(max / 4 - 8),
        "const ".repeat(max / 12) + "int " + &"a,".repeat(max / 4 - 8),
    ] {
        entry(&defs, text.as_bytes());
    }
}

/// A session filled by many entries undoes them all, each in place.
#[test]
fn many_entries_commit_and_undo() {
    let mut defs = session();
    let start = defs.listing();
    let mut rng = hostile::XorShift::new(5);
    let names = ["a", "b", "c", "Sq", "Twice", "Big", "Pt"];
    let mut committed = 0;
    for seq in 10..400u64 {
        let name = names[rng.below(names.len())];
        let text = match rng.below(4) {
            0 => format!("I64 {name} = {seq};"),
            1 => format!("I64 {name}(I64 x) {{ return x + {seq}; }}"),
            2 => format!("typedef I64 {name};"),
            _ => format!("#define {name} {seq}"),
        };
        let p = defs.prepare(seq, &text, Mode::Eval).unwrap();
        defs.commit(seq, p.defs, &p.drops);
        committed += 1;
    }
    for _ in 0..committed {
        defs.undo().unwrap();
    }
    assert_eq!(defs.listing(), start);
}

const REQUESTS: [&str; 7] = [
    "open main origin=user",
    "eval 12\nI64 Sq(I64 x) {\n  return x * x;\n}",
    "replay 3\nI64 x;",
    "resume 12 ok\n{\"status\":0}",
    "dis Sq",
    "build hello 0.0.1",
    "undo",
];

/// The parse's work held to the input's size, then the harness's round trip.
fn request(bytes: &[u8]) {
    if let Ok(text) = core::str::from_utf8(bytes) {
        let (_, peak) = hostile::peak_alloc(|| Request::parse(text));
        assert!(peak <= 4096 + 2 * text.len());
    }
    harness::request(bytes);
}

#[test]
fn mutated_requests_are_read_or_refused() {
    for sample in REQUESTS {
        hostile::fuzz(sample.as_bytes(), 3, 5_000, request);
        hostile::truncations(sample.as_bytes(), |_, cut| request(cut));
    }
}

const REPLY: &[u8] = b"out 13\nline 1\nline 2def fn 7 2\nSqdef type - 12\nstruct Pointretyped Sq\nvalue i64 2\n42need 3 9\n{\"a\":\"b\"}";

/// The harness's `reply`, with its work held to the input's size.
fn reply(bytes: &[u8]) {
    let ((), peak) = hostile::peak_alloc(|| harness::reply(bytes));
    assert!(peak <= 4096 + 64 * bytes.len());
}

#[test]
fn mutated_replies_are_read_or_refused() {
    assert!(parse_reply(REPLY).is_ok());
    hostile::fuzz(REPLY, 4, 30_000, reply);
    hostile::truncations(REPLY, |_, cut| reply(cut));
    hostile::fuzz(b"out 2\nhidone 1 2 3\n", 5, 10_000, reply);
}

/// Every count and number in a reply's headers, as each interesting value and
/// one past it, in decimal.
#[test]
fn extreme_numbers_are_read_or_refused() {
    let shapes = [
        "out {}\nhiok\n",
        "def fn {} 2\nSqok\n",
        "def fn 7 {}\nSqok\n",
        "need {} 2\n{}",
        "err {} 1\nx",
        "err 1 {}\nx",
        "done {} 0 0\n",
        "undone {}\n",
        "value i64 {}\n42",
    ];
    for shape in shapes {
        for value in hostile::INTERESTING {
            for text in [format!("{value}"), format!("{}", u128::from(value) + 1)] {
                reply(shape.replacen("{}", &text, 1).as_bytes());
            }
        }
    }
}

/// The fuzz targets' own entry points over their seeds and mutations of them.
#[test]
fn the_fuzz_targets_return_for_their_seeds_and_mutations() {
    let mut seeds: Vec<Vec<u8>> = REQUESTS
        .iter()
        .map(|r| [&[0u8][..], r.as_bytes()].concat())
        .collect();
    seeds.push([&[1u8][..], REPLY].concat());
    for (n, seed) in seeds.iter().enumerate() {
        harness::cc_wire(seed);
        hostile::fuzz(seed, 0xCC + n as u64, 3_000, harness::cc_wire);
    }
    harness::cc_entry(ENTRY.as_bytes());
    hostile::fuzz(ENTRY.as_bytes(), 0xCE, 3_000, harness::cc_entry);
}

/// The unit repeats a declaration's type for each of its names, so many names
/// behind a long type are refused, at their line, before the text is built.
#[test]
fn a_long_type_with_many_names_is_refused() {
    let defs = session();
    harness::cc_entry(harness::MANY_NAMES.as_bytes());
    let names = |n: usize| vec!["a"; n].join(",");
    let long = "const ".repeat(200) + "int ";
    for storage in ["", "typedef ", "extern "] {
        let fits = format!("{storage}{long}{};", names(8));
        assert!(defs.prepare(9, &fits, Mode::Eval).is_ok(), "{storage}");
        let over = format!("I64 x;\n{storage}{long}{};", names(400));
        let ((), peak) = hostile::peak_alloc(|| {
            let e = defs.prepare(9, &over, Mode::Eval).unwrap_err();
            assert_eq!(e.line(), 2, "{storage}: {e}");
        });
        assert!(peak <= 64 * over.len(), "{peak} bytes");
    }
    // Written once for all its names, so it is not held to the bound.
    let once = format!("static {long}{};", names(400));
    assert!(defs.prepare(9, &once, Mode::Eval).is_ok());
}

/// Writes the `cc_wire` and `cc_entry` targets' seeds to
/// `$FUZZ_SEED_DIR/cc_wire/` and `cc_entry/`: each request, with an even byte
/// first, the reply sample with an odd one, the sample entry, and the crash
/// [`harness::MANY_NAMES`].
#[test]
#[ignore = "writes the fuzz corpus seeds; fuzz.yml runs it"]
fn write_fuzz_seeds() {
    let dir = std::env::var("FUZZ_SEED_DIR").expect("FUZZ_SEED_DIR names the corpus folder");
    let wire = std::path::Path::new(&dir).join("cc_wire");
    let entries = std::path::Path::new(&dir).join("cc_entry");
    std::fs::create_dir_all(&wire).unwrap();
    std::fs::create_dir_all(&entries).unwrap();
    for (n, request) in REQUESTS.iter().enumerate() {
        std::fs::write(
            wire.join(format!("request-{n}")),
            [&[0u8][..], request.as_bytes()].concat(),
        )
        .unwrap();
    }
    std::fs::write(wire.join("reply"), [&[1u8][..], REPLY].concat()).unwrap();
    std::fs::write(entries.join("entry"), ENTRY).unwrap();
    std::fs::write(entries.join("many-names"), harness::MANY_NAMES).unwrap();
}
