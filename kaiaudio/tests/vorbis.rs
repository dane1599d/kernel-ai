//! Vorbis through lewton: a complete small stream the tests build (see
//! `common/vorbis.rs`) decodes; each setup value lewton would hang or panic on
//! is refused first; and bit flips in the packets, with the page CRCs made
//! again so that they reach the decoder, never panic it.

mod common;

use common::vorbis::*;
use common::*;
use kaiaudio::{Audio, Error, Limits, decode};

fn run(s: &Stream) -> Result<Audio, Error> {
    decode(&assemble(s), &Limits::default())
}

/// The base stream with `f` applied to its setup.
fn with(channels: u8, f: impl FnOnce(&mut Setup)) -> Result<Audio, Error> {
    let mut setup = Setup::base(channels);
    f(&mut setup);
    let (s, _) = base_stream(channels, &setup);
    run(&s)
}

/// Refused at the setup header, by this crate's walk of it.
fn refused(r: Result<Audio, Error>, what: &str) {
    match r {
        Err(Error::Bad(m)) if m.contains("Vorbis header") => {}
        other => panic!(
            "{what}: expected a refused header, got {:?}",
            other.map(|a| a.frames())
        ),
    }
}

/// Not refused at the setup header (it may fail later; these are controls).
fn passes_header(r: Result<Audio, Error>, what: &str) {
    if let Err(Error::Bad(m)) = &r {
        assert!(!m.contains("Vorbis header"), "{what}: refused: {m}");
    }
    assert!(
        !matches!(r, Err(Error::Codec)),
        "{what}: the codec panicked"
    );
}

#[test]
fn the_base_stream_decodes() {
    for channels in [1u8, 2] {
        let (s, total) = base_stream(channels, &Setup::base(channels));
        let a = run(&s).unwrap_or_else(|e| panic!("{channels} channels: {e}"));
        assert_eq!(a.channels, u16::from(channels));
        assert_eq!(a.frames(), total);
        assert_eq!(a.bits, 16);
        assert_eq!(a.vendor.as_deref(), Some("kai"));
        assert_eq!(a.tag("a"), Some("bcdef"));
        assert!(a.samples.iter().any(|&s| s != 0), "silence only");
    }
}

fn floor0(order: u32, rate: u32, bark: u32, amp_bits: u32, books: Vec<u32>) -> Floor {
    Floor::Zero {
        order,
        rate,
        bark,
        amp_bits,
        offset: 0,
        books,
    }
}

#[test]
fn floor_0_values_lewton_cannot_decode_are_refused() {
    let put = |f: Floor| move |s: &mut Setup| s.floors[0] = f;
    passes_header(
        with(1, put(floor0(4, 44_100, 64, 8, vec![1]))),
        "a sound floor 0",
    );
    // bark_map_size 0 makes its cosines NaN and the curve loop forever.
    refused(with(1, put(floor0(4, 44_100, 0, 8, vec![1]))), "bark 0");
    refused(with(1, put(floor0(4, 0, 64, 8, vec![1]))), "rate 0");
    refused(with(1, put(floor0(1, 44_100, 64, 8, vec![1]))), "order 1");
    refused(with(1, put(floor0(0, 44_100, 64, 8, vec![1]))), "order 0");
    refused(
        with(1, put(floor0(4, 44_100, 64, 31, vec![1]))),
        "31 amplitude bits",
    );
    // A book index equal to the count (lewton's check is off by one).
    refused(
        with(1, put(floor0(4, 44_100, 64, 8, vec![2]))),
        "book = count",
    );
    // A book with no vector table, or no dimensions.
    refused(
        with(1, put(floor0(4, 44_100, 64, 8, vec![0]))),
        "book without a table",
    );
}

fn unused_book() -> Book {
    Book {
        dims: 1,
        lengths: vec![0, 0],
        runs: None,
        lookup: None,
    }
}

fn floor1_with(class: Class, xs: Vec<u32>) -> Floor {
    Floor::One {
        classes: vec![class],
        parts: vec![0],
        mult: 0,
        rangebits: 8,
        xs,
    }
}

#[test]
fn floor_1_values_lewton_cannot_decode_are_refused() {
    let class = |master, books: Vec<u32>| Class {
        dims: 1,
        sub: 1,
        master,
        books,
    };
    let go = |c: Class, xs: Vec<u32>, extra: bool| {
        with(1, move |s| {
            if extra {
                s.books.push(unused_book());
            }
            s.floors[0] = floor1_with(c, xs);
        })
    };
    passes_header(
        go(class(0, vec![0, 1]), vec![10], true),
        "a sound floor 1 class",
    );
    // The class's master book, or a subclass book, has no used entries.
    refused(
        go(class(2, vec![0, 1]), vec![10], true),
        "unused master book",
    );
    refused(
        go(class(0, vec![3, 1]), vec![10], true),
        "unused subclass book",
    );
    // A book that is not there.
    refused(
        go(class(9, vec![0, 1]), vec![10], true),
        "master book out of range",
    );
    // A repeated x value (here, 0 twice).
    refused(go(class(0, vec![0, 1]), vec![0], true), "repeated x");
}

#[test]
fn residue_values_lewton_cannot_decode_are_refused() {
    let res = |f: fn(&mut Residue)| move |s: &mut Setup| f(&mut s.residues[0]);
    passes_header(with(1, res(|_| {})), "the base residue");
    // Bit 7 of a cascade is never checked by lewton.
    refused(with(1, res(|r| r.cascade[1] = 0x81)), "cascade bit 7");
    refused(
        with(1, res(|r| (r.begin, r.end) = (20, 16))),
        "ends before it begins",
    );
    refused(with(1, res(|r| r.books[1] = vec![9])), "book out of range");
    refused(with(1, res(|r| r.books[1] = vec![0])), "book with no table");
    refused(with(1, res(|r| r.classbook = 9)), "class book out of range");
    // A vector book of no dimensions divides by zero under residue 0.
    refused(
        with(1, |s| {
            s.books[1].dims = 0;
            s.books[1].lookup = Some((2, 2, vec![]));
            s.residues[0].kind = 0;
        }),
        "a vector book with no dimensions",
    );
    refused(
        with(1, |s| {
            s.books.push(unused_book());
            s.residues[0].classbook = 2;
        }),
        "a class book with no used entries",
    );
}

#[test]
fn codebook_lengths_and_mappings_are_checked() {
    // An ordered codebook whose codeword length passes 32.
    refused(
        with(1, |s| {
            let runs = Some(vec![0; 40]);
            s.books.push(Book {
                dims: 1,
                lengths: vec![1; 4],
                runs,
                lookup: None,
            });
        }),
        "a codeword over 32 bits",
    );
    refused(
        with(1, |s| s.mappings[0].floors[0] = 1),
        "a submap floor that is not there",
    );
    refused(
        with(1, |s| s.mappings[0].residues[0] = 3),
        "a submap residue that is not there",
    );
    refused(
        with(2, |s| s.mappings[0].coupling = vec![(0, 0)]),
        "a coupling of a channel with itself",
    );
    refused(
        with(3, |s| s.mappings[0].coupling = vec![(0, 3)]),
        "a coupling to channel 3 of 3",
    );
    refused(
        with(1, |s| s.modes[1].1 = 4),
        "a mode on a mapping that is not there",
    );
}

#[test]
fn eight_channels_at_the_largest_window_are_refused() {
    let setup = Setup::base(1);
    let mk = |channels, b1| {
        let (mut s, _) = base_stream(1, &setup);
        s.packets[0] = vorbis_ident(channels, 44_100, 6, b1);
        run(&s)
    };
    assert_eq!(
        mk(8, 13).unwrap_err(),
        Error::TooBig("channels at this window size")
    );
    // Seven fit under 65536 (and then fail on the header for another reason).
    assert!(!matches!(mk(7, 13), Err(Error::TooBig(_))));
    assert!(!matches!(mk(8, 12), Err(Error::TooBig(_))));
}

#[test]
fn a_granule_that_goes_backwards_is_refused() {
    let (mut s, _) = base_stream(1, &Setup::base(1));
    s.granules[7] = 5;
    assert!(matches!(run(&s).unwrap_err(), Error::Bad(m) if m.contains("granule")));
    // A hostile near-maximum granule does not overflow.
    let (mut s, _) = base_stream(1, &Setup::base(1));
    s.granules[5] = i64::MAX;
    let r = run(&s);
    assert!(!matches!(r, Err(Error::Codec)));
}

#[test]
fn every_cut_of_the_base_stream_is_refused() {
    for channels in [1u8, 2] {
        let (s, _) = base_stream(channels, &Setup::base(channels));
        let bytes = assemble(&s);
        for cut in 0..bytes.len() {
            match decode(&bytes[..cut], &Limits::default()) {
                Ok(_) => panic!("a stream cut at {cut} of {} decoded", bytes.len()),
                Err(Error::Codec) => panic!("the codec panicked on a cut at {cut}"),
                Err(_) => {}
            }
        }
    }
}

#[test]
fn a_stream_with_no_end_page_is_truncated() {
    let (s, _) = base_stream(1, &Setup::base(1));
    let mut bytes = assemble(&s);
    // Clear the end-of-stream flag of the last page: the file ends cleanly at a
    // page boundary, as a cut file does.
    let (mut at, mut last) = (0, 0);
    while at + 27 <= bytes.len() {
        last = at;
        let segs = bytes[at + 26] as usize;
        let body: usize = bytes[at + 27..at + 27 + segs]
            .iter()
            .map(|&x| x as usize)
            .sum();
        at += 27 + segs + body;
    }
    bytes[last + 5] &= !4;
    recrc(&mut bytes);
    assert_eq!(
        decode(&bytes, &Limits::default()).unwrap_err(),
        Error::Truncated
    );
}

/// Bit flips in the packets, the page CRCs made again, so each reaches the
/// header readers or the audio decoder. Whatever comes back, it is not a panic.
#[test]
fn damaged_streams_never_panic_the_codec() {
    for channels in [1u8, 2] {
        let (base, _) = base_stream(channels, &Setup::base(channels));
        let mut seed = 0xC0FFEEu64 + u64::from(channels);
        let (mut ok, mut refused) = (0, 0);
        for _ in 0..6000 {
            let mut s = Stream {
                packets: base.packets.clone(),
                granules: base.granules.clone(),
            };
            for _ in 0..1 + seed % 3 {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                // Half the flips land in the three headers.
                let pick = (seed >> 40) as usize;
                let i = if pick.is_multiple_of(2) {
                    pick / 2 % 3
                } else {
                    pick / 2 % s.packets.len()
                };
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let at = (seed >> 33) as usize % s.packets[i].len();
                s.packets[i][at] ^= 1 << ((seed >> 20) % 8);
            }
            match run(&s) {
                Ok(_) => ok += 1,
                Err(Error::Codec) => panic!("the codec panicked on a damaged stream"),
                Err(_) => refused += 1,
            }
        }
        println!("{channels} channels: {ok} decoded, {refused} refused");
        assert!(ok > 0 && refused > 0);
    }
}
