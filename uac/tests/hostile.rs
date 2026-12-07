//! Hostile descriptors and replies: each is a named error, never a panic or
//! a loop.

#[path = "../../testkit/hostile.rs"]
mod hostile;

mod common;
use common::*;
use uac::request::rates_reply;
use uac::{Cap, Device, Error, MAX_ALTS, MAX_ENTITIES, Rates, Speed, Want};

fn parse(parts: &[Vec<u8>]) -> Result<Device, Error> {
    Device::parse(&config(parts))
}

/// The headset with one change.
fn headset_with(change: impl FnOnce(&mut Vec<Vec<u8>>)) -> Result<Device, Error> {
    let mut parts = headset();
    change(&mut parts);
    parse(&parts)
}

fn dac_with(change: impl FnOnce(&mut Vec<Vec<u8>>)) -> Result<Device, Error> {
    let mut parts = dac();
    change(&mut parts);
    parse(&parts)
}

/// Where a part starts in the configuration.
fn offset(parts: &[Vec<u8>], index: usize) -> u16 {
    (9 + parts[..index].iter().map(Vec::len).sum::<usize>()) as u16
}

#[test]
fn lengths_of_zero_one_or_past_the_end() {
    let parts = headset();
    let at = find(&parts, &[CS_INTERFACE, 6, 2]);
    let place = offset(&parts, at);
    for (length, error) in [
        (0, Error::ZeroLength { at: place }),
        (1, Error::Short { at: place }),
    ] {
        let mut bytes = config(&parts);
        bytes[usize::from(place)] = length;
        assert_eq!(Device::parse(&bytes).unwrap_err(), error);
    }
    // The last descriptor's bLength at its most.
    let last = offset(&parts, parts.len() - 1);
    let mut bytes = config(&parts);
    bytes[usize::from(last)] = 255;
    assert_eq!(
        Device::parse(&bytes).unwrap_err(),
        Error::PastEnd { at: last }
    );
    // The last descriptor one byte past wTotalLength.
    let mut bytes = config(&parts);
    let total = bytes.len() as u16 - 1;
    bytes[2..4].copy_from_slice(&total.to_le_bytes());
    assert!(matches!(Device::parse(&bytes), Err(Error::PastEnd { .. })));
    // wTotalLength past the bytes, or under the header.
    for total in [bytes.len() as u16 + 1, 8, 0xFFFF] {
        bytes[2..4].copy_from_slice(&total.to_le_bytes());
        assert_eq!(Device::parse(&bytes).unwrap_err(), Error::Truncated);
    }
    assert_eq!(
        Device::parse(&[9, 4, 0, 0]).unwrap_err(),
        Error::NotConfiguration
    );
}

#[test]
fn descriptors_too_short_for_their_kind() {
    for prefix in [
        &[CS_INTERFACE, 2, 1][..],
        &[CS_INTERFACE, 3, 3],
        &[CS_INTERFACE, 6, 2],
        &[CS_INTERFACE, 0x0A],
        &[CS_INTERFACE, 1, 0x00, 0x02],
        &[CS_INTERFACE, 1, 1, 0],
    ] {
        let mut parts = headset();
        let at = find(&parts, prefix);
        // A feature unit needs room for the master's controls at least.
        let keep = if prefix[1] == 6 { 9 } else { 4 };
        parts[at].truncate(keep);
        parts[at][0] = keep as u8;
        assert_eq!(
            parse(&parts).unwrap_err(),
            Error::Short {
                at: offset(&parts, at)
            },
            "{prefix:?}"
        );
    }
    // A UAC1 header whose interface list runs past it.
    let error = dac_with(|parts| parts[1][7] = 4).unwrap_err();
    assert_eq!(error, Error::Short { at: 18 });
}

#[test]
fn an_id_referenced_and_missing() {
    let feature = |parts: &mut Vec<Vec<u8>>| find(parts, &[CS_INTERFACE, 6, 2]);
    let error = headset_with(|p| {
        let at = feature(p);
        p[at][4] = 9;
    });
    assert_eq!(error.unwrap_err(), Error::Missing(9));
    let error = dac_with(|p| p[4][7] = 7);
    assert_eq!(error.unwrap_err(), Error::Missing(7));
    // A stream linked to a terminal that is not there.
    let error = dac_with(|p| {
        let at = find(p, &[CS_INTERFACE, 1, 1, 1]);
        p[at][3] = 0x40;
    });
    assert_eq!(error.unwrap_err(), Error::Missing(0x40));
    // A UAC2 terminal with no clock, or a clock that is not there.
    for (clock, error) in [(0, Error::Missing(0)), (0x50, Error::Missing(0x50))] {
        let got = headset_with(|p| {
            let at = find(p, &[CS_INTERFACE, 2, 4]);
            p[at][7] = clock;
        });
        assert_eq!(got.unwrap_err(), error);
    }
}

#[test]
fn a_clock_reference_to_something_else() {
    let error = headset_with(|p| {
        let at = find(p, &[CS_INTERFACE, 3, 3]);
        p[at][8] = 2;
    });
    assert_eq!(error.unwrap_err(), Error::NotAClock(2));
    let error = headset_with(|p| p.insert(4, clock_selector(0x31, &[CLOCK, 1])));
    assert_eq!(error.unwrap_err(), Error::NotAClock(1));
    let error = headset_with(|p| p.insert(4, clock_multiplier(0x32, 5)));
    assert_eq!(error.unwrap_err(), Error::NotAClock(5));
}

#[test]
fn loops_in_the_unit_and_clock_graphs() {
    // The feature unit takes from the output terminal that takes from it.
    let error = headset_with(|p| {
        let at = find(p, &[CS_INTERFACE, 6, 2]);
        p[at][4] = 3;
    });
    assert!(matches!(error, Err(Error::Loop(2 | 3))), "{error:?}");
    // A unit that takes from itself.
    let error = headset_with(|p| {
        let at = find(p, &[CS_INTERFACE, 6, 5]);
        p[at][4] = 5;
    });
    assert_eq!(error.unwrap_err(), Error::Loop(5));
    // A selector and a multiplier that take from each other, and a mixer
    // ring through three units.
    let error = headset_with(|p| {
        p.insert(4, clock_selector(0x31, &[0x32, CLOCK]));
        p.insert(5, clock_multiplier(0x32, 0x31));
    });
    assert!(matches!(error, Err(Error::Loop(0x31 | 0x32))), "{error:?}");
    let error = headset_with(|p| {
        p.insert(4, cs(&[4, 0x40, 2, 1, 0x42, 0, 0, 0, 0]));
        p.insert(5, cs(&[5, 0x41, 1, 0x40, 0]));
        p.insert(6, cs(&[4, 0x42, 1, 0x41, 0, 0, 0, 0]));
    });
    assert!(matches!(error, Err(Error::Loop(0x40..=0x42))), "{error:?}");
}

#[test]
fn ids_that_are_zero_or_twice() {
    let error = headset_with(|p| p.insert(4, clock_source(0)));
    assert_eq!(error.unwrap_err(), Error::ZeroId);
    let error = headset_with(|p| p.insert(4, clock_source(2)));
    assert_eq!(error.unwrap_err(), Error::DuplicateId(2));
}

#[test]
fn units_pins_channels_and_alts_past_their_caps() {
    let error = headset_with(|p| {
        for id in 0..MAX_ENTITIES as u8 {
            p.insert(4, clock_source(0x80 + id));
        }
    });
    assert_eq!(error.unwrap_err(), Error::TooMany(Cap::Entities));
    let error = headset_with(|p| p.insert(4, clock_selector(0x31, &[CLOCK; 9])));
    assert_eq!(error.unwrap_err(), Error::TooMany(Cap::Pins));
    let error = headset_with(|p| p.insert(4, cs(&[4, 0x40, 200, 1])));
    assert_eq!(error.unwrap_err(), Error::TooMany(Cap::Pins));
    let error = headset_with(|p| {
        let at = find(p, &[CS_INTERFACE, 6, 2]);
        p[at] = uac2_feature(2, 1, &[0x0F; 33]);
    });
    assert_eq!(error.unwrap_err(), Error::TooMany(Cap::Channels));
    // Thirty-one channels and the master fit.
    assert!(
        headset_with(|p| {
            let at = find(p, &[CS_INTERFACE, 6, 2]);
            p[at] = uac2_feature(2, 1, &[0x0F; 32]);
        })
        .is_ok()
    );
    // Alts past the cap are skipped and counted; the first sixteen stay.
    let device = headset_with(|p| {
        for alt in 4..=MAX_ALTS as u8 + 2 {
            p.extend(uac2_alt(1, alt, 1, 2, (2, 16), 0x01, 0x40));
        }
    })
    .unwrap();
    assert_eq!(device.alts().count(), MAX_ALTS);
    assert_eq!(device.skipped, 3);
    // A UAC1 header listing more streams than the cap fails the parse.
    let error = dac_with(|p| p[1] = cs(&[1, 0x00, 0x01, 0, 0, 9, 1, 2, 3, 4, 5, 6, 7, 8, 9]));
    assert_eq!(error.unwrap_err(), Error::TooMany(Cap::Streams));
}

/// The parse is Ok, with one alt skipped and the `kept` ones read.
#[track_caller]
fn skips_one(result: Result<Device, Error>, kept: &[(u8, u8)]) {
    let device = result.expect("a bad alt costs only itself");
    assert_eq!(device.skipped, 1);
    let alts: Vec<_> = device.alts().map(|a| (a.interface, a.alt)).collect();
    assert_eq!(alts, kept);
}

const HEADSET_REST: [(u8, u8); 3] = [(1, 2), (1, 3), (2, 1)];
const DAC_REST: [(u8, u8); 2] = [(1, 2), (1, 3)];

#[test]
fn an_alt_with_no_channels_or_bad_sizes_is_skipped() {
    skips_one(
        headset_with(|p| {
            let at = find(p, &[CS_INTERFACE, 1, 1, 0, 1]);
            p[at][10] = 0;
        }),
        &HEADSET_REST,
    );
    skips_one(
        dac_with(|p| {
            let at = find(p, &[CS_INTERFACE, 2, 1, 2]);
            p[at][4] = 0;
        }),
        &DAC_REST,
    );
    for subslot in [0, 5, 255] {
        skips_one(
            headset_with(|p| {
                let at = find(p, &[CS_INTERFACE, 2, 1, 2]);
                p[at][4] = subslot;
            }),
            &HEADSET_REST,
        );
        skips_one(
            dac_with(|p| {
                let at = find(p, &[CS_INTERFACE, 2, 1, 2, 2]);
                p[at][5] = subslot;
            }),
            &DAC_REST,
        );
    }
    for bits in [0, 17, 255] {
        skips_one(
            headset_with(|p| {
                let at = find(p, &[CS_INTERFACE, 2, 1, 2]);
                p[at][5] = bits;
            }),
            &HEADSET_REST,
        );
    }
    // A feature unit's control size is AudioControl's: it fails the parse.
    let error = dac_with(|p| p[3][5] = 0);
    assert_eq!(error.unwrap_err(), Error::BadControlSize);
}

#[test]
fn an_alt_with_bad_rates_is_skipped() {
    let format = |p: &mut Vec<Vec<u8>>| find(p, &[CS_INTERFACE, 2, 1, 2, 2]);
    for rates in [&[48_000; 17][..], &[44_100, 0], &[0xFF_FFFF]] {
        skips_one(
            dac_with(|p| {
                let at = format(p);
                p[at] = uac1_format(2, 2, 16, Some(rates));
            }),
            &DAC_REST,
        );
    }
    // A continuous range from 96 kHz down to 8, on alt 2.
    skips_one(
        dac_with(|p| {
            let at = find(p, &[CS_INTERFACE, 2, 1, 2, 3]);
            p[at][8..11].copy_from_slice(&[0x00, 0x77, 0x01]);
            p[at][11..14].copy_from_slice(&[0x40, 0x1F, 0x00]);
        }),
        &[(1, 1), (1, 3)],
    );
    // A count of nine rates with three listed is a length: it fails.
    let error = dac_with(|p| {
        let at = format(p);
        p[at][7] = 9;
    });
    assert!(matches!(error, Err(Error::Short { .. })), "{error:?}");
    // An empty RANGE reply gives no rates to pick from.
    assert_eq!(rates_reply(&[0, 0]).unwrap_err(), Error::EmptyRange);
}

#[test]
fn no_control_interface_header_or_version() {
    let error = dac_with(|p| {
        p.remove(1);
    });
    assert_eq!(error.unwrap_err(), Error::NoControl);
    let error = dac_with(|p| {
        p.drain(0..5);
    });
    assert_eq!(error.unwrap_err(), Error::NoControl);
    let error = dac_with(|p| p[1][4] = 3);
    assert_eq!(error.unwrap_err(), Error::Version(0x0300));
    assert_eq!(parse(&[]).unwrap_err(), Error::NoControl);
}

fn exercise(device: &Device) {
    for id in 0..=255 {
        let _ = device.control.clock_source(id);
        let _ = device.control.feature_before(id);
        let _ = device.control.output_after(id);
    }
    let rates = rates_reply(&[1, 0, 0x80, 0xBB, 0, 0, 0x80, 0xBB, 0, 0, 0, 0, 0, 0]).unwrap();
    for playback in [false, true] {
        let want = Want {
            rate: 48_000,
            channels: 2,
            bits: 16,
            playback,
            speed: Speed::High,
        };
        let _ = device.pick(&want, |_| Some(rates));
        let _ = device.pick(&want, |_| None::<Rates>);
    }
}

#[test]
fn mutations_and_truncations_end_in_ok_or_a_named_error() {
    for (n, sample) in [config(&headset()), config(&dac())].iter().enumerate() {
        let run = |bytes: &[u8]| {
            if let Ok(device) = Device::parse(bytes) {
                exercise(&device);
            }
        };
        run(sample);
        hostile::truncations(sample, |_, cut| run(cut));
        hostile::fuzz(sample, 0x5541_4300 + n as u64, 4_000, run);
        hostile::sweep_fields(sample, 0..sample.len(), |_, bytes| run(bytes));
    }
}
