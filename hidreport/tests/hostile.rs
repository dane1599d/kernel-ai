//! Hostile descriptors: each limit, each malformed item, and thousands of
//! mutated real descriptors. A parse returns a descriptor or an error,
//! never panics and never allocates; reports of random bytes against what
//! parses are read without panicking.

mod common;
#[path = "../../testkit/hostile.rs"]
mod hostile;

use common::{BOOT_KEYBOARD, MEDIA_ARRAY, MOUSE, NKRO_AND_MEDIA};
use hidreport::consumer::Consumer;
use hidreport::keyboard::Keyboard;
use hidreport::{
    Error, Kind, MAX_COLLECTIONS, MAX_FIELDS, MAX_REPORT_BYTES, MAX_STACK, MAX_USAGES, parse,
};
use hostile::{XorShift, fuzz, peak_alloc, truncations};

/// An input field of `count` elements of `size` bits, 0 to 1.
fn input(size: u8, count: u8) -> Vec<u8> {
    vec![0x15, 0x00, 0x25, 0x01, 0x75, size, 0x95, count, 0x81, 0x02]
}

fn err(bytes: &[u8]) -> Error {
    parse(bytes).expect_err("refused")
}

#[test]
fn push_past_8_deep_and_pop_on_empty_are_refused() {
    let push = |n: usize| {
        let mut d = vec![0x05, 0x01];
        d.extend(std::iter::repeat_n(0xA4, n));
        d
    };
    assert!(parse(&push(MAX_STACK)).is_ok());
    assert_eq!(
        err(&push(MAX_STACK + 1)),
        Error::PushTooDeep { at: 2 + MAX_STACK }
    );
    assert_eq!(err(&[0xB4]), Error::PopEmpty { at: 0 });
    assert_eq!(err(&[0xA4, 0xB4, 0xB4]), Error::PopEmpty { at: 2 });
    // Pop gives back what Push saved: size 8 count 2, pushed, then size 1.
    let mut d = vec![0x75, 0x08, 0x95, 0x02, 0xA4, 0x75, 0x01, 0xB4];
    d.extend([0x15, 0x00, 0x25, 0x01, 0x81, 0x02]);
    let parsed = parse(&d).unwrap();
    assert_eq!((parsed.fields()[0].size, parsed.fields()[0].count), (8, 2));
}

#[test]
fn a_report_size_past_32_bits_or_0_is_refused() {
    assert_eq!(err(&input(33, 1)), Error::BadReportSize { at: 8, size: 33 });
    assert_eq!(err(&input(0, 1)), Error::BadReportSize { at: 8, size: 0 });
    assert!(parse(&input(32, 1)).is_ok());
    // A 4-byte size that would overflow a 32-bit multiply.
    let d = [0x77, 0xFF, 0xFF, 0xFF, 0xFF, 0x95, 0x02, 0x81, 0x02];
    assert_eq!(
        err(&d),
        Error::BadReportSize {
            at: 7,
            size: u32::MAX
        }
    );
}

#[test]
fn size_times_count_past_4_kib_is_refused() {
    // 32 bits times 0xFFFFFFFF, which overflows 32 bits.
    let d = [0x75, 0x20, 0x97, 0xFF, 0xFF, 0xFF, 0xFF, 0x81, 0x02];
    assert_eq!(err(&d), Error::ReportTooLong { at: 7 });
    // 8 bits times 4096 is 4 KiB exactly; one more byte is past it.
    let d = |count: u16| {
        let [lo, hi] = count.to_le_bytes();
        vec![0x75, 0x08, 0x96, lo, hi, 0x81, 0x02]
    };
    assert_eq!(
        parse(&d(MAX_REPORT_BYTES as u16))
            .unwrap()
            .report_bytes(Kind::Input, 0),
        4096
    );
    assert_eq!(
        err(&d(MAX_REPORT_BYTES as u16 + 1)),
        Error::ReportTooLong { at: 5 }
    );
    // Two fields that together pass it, padding among them.
    let mut two = d(4000);
    two.extend([0x96, 0x00, 0x01, 0x81, 0x01]);
    assert_eq!(err(&two), Error::ReportTooLong { at: 10 });
}

#[test]
fn an_item_past_the_end_is_refused_and_a_long_one_skipped() {
    // A long item: size 2, tag 0x10, two data bytes; then a field.
    let mut long = vec![0xFE, 0x02, 0x10, 0xAA, 0xBB];
    long.extend(input(8, 1));
    assert_eq!(parse(&long).unwrap().fields().len(), 1);
    for cut in [1, 2, 3, 4] {
        assert_eq!(err(&long[..cut]), Error::Truncated { at: 0 }, "{cut}");
    }
    // A long item claiming 255 bytes.
    assert_eq!(err(&[0xFE, 0xFF, 0x00, 1, 2]), Error::Truncated { at: 0 });
    // Short items whose data is cut.
    assert_eq!(err(&[0x05]), Error::Truncated { at: 0 });
    assert_eq!(
        err(&[0x05, 0x01, 0x27, 0x01, 0x02]),
        Error::Truncated { at: 2 }
    );
}

#[test]
fn a_usage_minimum_above_its_maximum_is_refused() {
    let mut d = vec![0x05, 0x07, 0x19, 0x10, 0x29, 0x0F];
    d.extend(input(1, 8));
    assert_eq!(err(&d), Error::BadUsageRange { at: 14 });
    // Equal is one usage.
    d[5] = 0x10;
    let parsed = parse(&d).unwrap();
    assert_eq!(parsed.fields()[0].range, Some((0x07_0010, 0x07_0010)));
}

#[test]
fn report_ids_of_0_or_past_255_and_255_of_them() {
    assert_eq!(err(&[0x85, 0x00]), Error::BadReportId { at: 0, id: 0 });
    assert_eq!(
        err(&[0x86, 0x00, 0x01]),
        Error::BadReportId { at: 0, id: 256 }
    );
    // 255 IDs with a byte of padding each: no fields, every report 1 byte.
    let mut d = vec![0x75, 0x08, 0x95, 0x01];
    for id in 1..=255u8 {
        d.extend([0x85, id, 0x81, 0x01]);
    }
    let parsed = parse(&d).unwrap();
    assert!((1..=255).all(|id| parsed.report_bytes(Kind::Input, id) == 1));
    // 255 IDs with a field each: bounded by MAX_FIELDS.
    let mut d = vec![0x15, 0x00, 0x25, 0x01, 0x75, 0x08, 0x95, 0x01];
    for id in 1..=255u8 {
        d.extend([0x85, id, 0x81, 0x02]);
    }
    assert!(matches!(err(&d), Error::TooManyFields { .. }));
    let (_, peak) = peak_alloc(|| parse(&d));
    assert_eq!(peak, 0);
    // A field with no ID before ones with IDs.
    let mut mixed = input(8, 1);
    mixed.extend([0x85, 0x01, 0x81, 0x02]);
    assert_eq!(err(&mixed), Error::MixedReportIds { at: 12 });
}

#[test]
fn collections_must_close_and_not_nest_too_deep() {
    assert_eq!(
        err(&[0xA1, 0x01, 0xA1, 0x00, 0xC0]),
        Error::UnclosedCollection(1)
    );
    assert_eq!(err(&[0xA1, 0x01]), Error::UnclosedCollection(1));
    assert_eq!(err(&[0xC0]), Error::UnbalancedEnd { at: 0 });
    assert_eq!(
        err(&[0xA1, 0x01, 0xC0, 0xC0]),
        Error::UnbalancedEnd { at: 3 }
    );
    let deep = |n: usize| {
        let mut d: Vec<u8> = [0xA1, 0x00].repeat(n);
        d.extend(std::iter::repeat_n(0xC0, n));
        d
    };
    assert!(parse(&deep(MAX_COLLECTIONS)).is_ok());
    assert_eq!(
        err(&deep(MAX_COLLECTIONS + 1)),
        Error::CollectionsTooDeep {
            at: 2 * MAX_COLLECTIONS
        }
    );
}

#[test]
fn a_logical_minimum_above_its_maximum_is_refused() {
    let d = [0x15, 0x05, 0x25, 0x04, 0x75, 0x08, 0x95, 0x01, 0x81, 0x02];
    assert_eq!(err(&d), Error::BadLogical { at: 8 });
    // -1 to 1 is fine; 0 to 0xFF (one byte) is 0 to 255, not 0 to -1.
    let signed = [0x15, 0xFF, 0x25, 0x01, 0x75, 0x08, 0x95, 0x01, 0x81, 0x02];
    let field = parse(&signed).unwrap().fields()[0];
    assert_eq!((field.logical_min, field.logical_max), (-1, 1));
    let unsigned = [0x15, 0x00, 0x25, 0xFF, 0x75, 0x08, 0x95, 0x01, 0x81, 0x02];
    assert_eq!(parse(&unsigned).unwrap().fields()[0].logical_max, 255);
    // A negative minimum makes 0xFF -1: below -127, refused.
    let below = [0x15, 0x81, 0x25, 0xFF, 0x75, 0x08, 0x95, 0x01, 0x81, 0x02];
    assert!(parse(&below).is_ok(), "-127 to -1");
    let refused = [0x15, 0xFF, 0x25, 0x81, 0x75, 0x08, 0x95, 0x01, 0x81, 0x02];
    assert_eq!(err(&refused), Error::BadLogical { at: 8 });
}

#[test]
fn usages_past_the_pool_are_refused() {
    let mut d = vec![0x05, 0x0C];
    for _ in 0..=MAX_USAGES {
        d.extend([0x09, 0xE9]);
    }
    assert!(matches!(err(&d), Error::TooManyUsages { .. }));
}

#[test]
fn every_cut_of_each_real_descriptor_parses_or_is_refused() {
    for sample in [BOOT_KEYBOARD, NKRO_AND_MEDIA, MEDIA_ARRAY, MOUSE] {
        truncations(sample, |_, cut| {
            let (_, peak) = peak_alloc(|| parse(cut));
            assert_eq!(peak, 0);
        });
    }
}

#[test]
fn mutated_descriptors_and_random_reports_never_panic_or_allocate() {
    let mut rng = XorShift::new(0x4849_4452);
    for (seed, sample) in [BOOT_KEYBOARD, NKRO_AND_MEDIA, MEDIA_ARRAY, MOUSE]
        .into_iter()
        .enumerate()
    {
        fuzz(sample, seed as u64 + 1, 5_000, |bytes| {
            let (parsed, peak) = peak_alloc(|| parse(bytes));
            assert_eq!(peak, 0, "parse allocated");
            let Ok(d) = parsed else { return };
            for field in d.fields() {
                assert!((1..=32).contains(&field.size));
                assert!(field.logical_min <= field.logical_max);
                let end =
                    u64::from(field.bit_offset) + u64::from(field.size) * u64::from(field.count);
                assert!(end <= MAX_REPORT_BYTES as u64 * 8);
            }
            assert!(d.fields().len() <= MAX_FIELDS);
            let mut report = [0u8; 64];
            for byte in report.iter_mut() {
                *byte = rng.next() as u8;
            }
            let len = rng.below(report.len());
            let ((), peak) = peak_alloc(|| {
                Consumer::new().report(&d, &report[..len], |_, _| {});
                Keyboard::new().report(&d, &report[..len], |_, _| {});
                for field in d.fields() {
                    for index in 0..field.count.min(64) {
                        if let Some(value) = field.value(&report[..len], index) {
                            let _ = d.array_usage(field, value);
                        }
                        let _ = d.usage(field, index);
                    }
                }
            });
            assert_eq!(peak, 0, "reading allocated");
        });
    }
}
