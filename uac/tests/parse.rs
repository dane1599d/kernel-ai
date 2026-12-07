//! The two sample devices read whole, and formats picked from them.

mod common;
use common::*;
use uac::request::rates_reply;
use uac::{Clock, Device, Error, Feature, Kind, Rates, Speed, Version, Want};

fn headset_device() -> Device {
    Device::parse(&config(&headset())).unwrap()
}

fn dac_device() -> Device {
    Device::parse(&config(&dac())).unwrap()
}

/// A RANGE reply of discrete rates.
fn discrete(rates: &[u32]) -> Rates {
    let mut reply = (rates.len() as u16).to_le_bytes().to_vec();
    for &hz in rates {
        for value in [hz, hz, 0] {
            reply.extend_from_slice(&value.to_le_bytes());
        }
    }
    rates_reply(&reply).unwrap()
}

fn want(rate: u32, channels: u8, bits: u8, playback: bool, speed: Speed) -> Want {
    Want {
        rate,
        channels,
        bits,
        playback,
        speed,
    }
}

#[test]
fn the_headset_s_graph_is_read_whole() {
    let device = headset_device();
    assert_eq!(device.version(), Version::Uac2);
    let control = &device.control;
    assert_eq!(control.interface, 0);
    assert_eq!(control.entities().count(), 7);
    assert_eq!(
        control.get(CLOCK).unwrap().kind,
        Kind::Clock(Clock::Source {
            attributes: 3,
            controls: 7
        })
    );
    assert_eq!(
        control.get(1).unwrap().kind,
        Kind::InputTerminal {
            terminal_type: 0x0101,
            channels: 2
        }
    );
    assert_eq!(control.get(3).unwrap().sources(), &[2]);
    assert_eq!(
        control.get(1).unwrap().clocks().collect::<Vec<_>>(),
        [CLOCK]
    );
    assert_eq!(control.clock_source(1), Some(CLOCK));
    assert_eq!(control.output_after(1), Some(3));
    assert_eq!(control.output_after(4), Some(6));
    // The master has mute and volume, each channel volume only.
    assert_eq!(
        control.feature_before(3),
        Some((
            2,
            Feature {
                channels: 2,
                mute: 0b001,
                volume: 0b111
            }
        ))
    );
    assert_eq!(control.feature_before(6).map(|(id, _)| id), Some(5));
    assert!(device.work > 0);
}

#[test]
fn the_headset_s_alt_settings_and_endpoints() {
    let device = headset_device();
    let alts: Vec<_> = device.alts().collect();
    assert_eq!(alts.len(), 4);
    let first = alts[0];
    assert_eq!((first.interface, first.alt, first.terminal), (1, 1, 1));
    assert_eq!((first.channels, first.subslot, first.bits), (2, 2, 16));
    assert!(first.rates.is_empty());
    assert_eq!(first.data.address, 0x01);
    assert!(first.data.asynchronous() && !first.data.is_in());
    assert_eq!(first.data.capacity(), 0x40);
    let feedback = first.feedback.unwrap();
    assert_eq!((feedback.address, feedback.interval), (0x81, 4));
    assert_eq!((alts[1].subslot, alts[1].bits), (3, 24));
    assert_eq!((alts[2].subslot, alts[2].bits), (4, 24));
    let capture = alts[3];
    assert_eq!(
        (capture.interface, capture.terminal, capture.channels),
        (2, 6, 1)
    );
    assert!(capture.data.is_in() && capture.feedback.is_none());
}

#[test]
fn the_headset_picks_by_its_clock_s_rates() {
    let device = headset_device();
    let rates = discrete(&[44_100, 48_000, 96_000]);
    let clock = |id| (id == CLOCK).then_some(rates);
    let choice = device
        .pick(&want(48_000, 2, 16, true, Speed::High), clock)
        .unwrap();
    assert_eq!((choice.setting.interface, choice.setting.alt), (1, 1));
    assert_eq!((choice.clock, choice.frame_bytes), (Some(CLOCK), 4));
    // 24 bits: three-byte subslots beat four.
    let choice = device
        .pick(&want(96_000, 2, 24, true, Speed::High), clock)
        .unwrap();
    assert_eq!((choice.setting.alt, choice.frame_bytes), (2, 6));
    let choice = device
        .pick(&want(48_000, 1, 16, false, Speed::High), clock)
        .unwrap();
    assert_eq!((choice.setting.interface, choice.setting.alt), (2, 1));
    // A rate the clock lacks, a clock not read, a count or depth it lacks.
    let no = |w: Want, f: &dyn Fn(u8) -> Option<Rates>| device.pick(&w, f).unwrap_err();
    assert_eq!(
        no(want(32_000, 2, 16, true, Speed::High), &clock),
        Error::NoFormat
    );
    assert_eq!(
        no(want(48_000, 2, 16, true, Speed::High), &|_| None),
        Error::NoFormat
    );
    assert_eq!(
        no(want(48_000, 6, 16, true, Speed::High), &clock),
        Error::NoFormat
    );
    assert_eq!(
        no(want(48_000, 2, 16, false, Speed::High), &clock),
        Error::NoFormat
    );
    // 192 kHz in 16 bits is 96 bytes a microframe, past alt 1's 64; at 24
    // bits alt 2's 96 is too few for 144, and alt 3's 192 takes it.
    let high = discrete(&[192_000]);
    let fast = |_| Some(high);
    assert_eq!(
        no(want(192_000, 2, 16, true, Speed::High), &fast),
        Error::NoFormat
    );
    let choice = device
        .pick(&want(192_000, 2, 24, true, Speed::High), fast)
        .unwrap();
    assert_eq!(choice.setting.alt, 3);
}

#[test]
fn the_dac_s_graph_formats_and_rates() {
    let device = dac_device();
    assert_eq!(device.version(), Version::Uac1);
    let control = &device.control;
    assert_eq!(control.entities().count(), 3);
    assert_eq!(control.clock_source(1), None);
    assert_eq!(
        control.feature_before(3),
        Some((
            2,
            Feature {
                channels: 2,
                mute: 1,
                volume: 1
            }
        ))
    );
    let alts: Vec<_> = device.alts().collect();
    assert_eq!(alts.len(), 3);
    assert_eq!(
        alts[0].rates.ranges(),
        &[
            (44_100, 44_100, 0),
            (48_000, 48_000, 0),
            (96_000, 96_000, 0)
        ]
    );
    assert!(alts[0].feedback.is_none());
    assert_eq!(alts[1].rates.ranges(), &[(8_000, 96_000, 1)]);
    assert!(alts[1].rates.has(11_025) && !alts[1].rates.has(192_000));
    // Alt 3's feedback is the endpoint its bSynchAddress names.
    assert_eq!(alts[2].feedback.map(|e| e.address), Some(0x81));
}

#[test]
fn the_dac_picks_by_its_format_s_rates() {
    let device = dac_device();
    let none = |_| None;
    let choice = device
        .pick(&want(44_100, 2, 16, true, Speed::Full), none)
        .unwrap();
    assert_eq!((choice.setting.alt, choice.clock), (1, None));
    let choice = device
        .pick(&want(48_000, 2, 16, true, Speed::Full), none)
        .unwrap();
    assert_eq!(choice.setting.alt, 1);
    let choice = device
        .pick(&want(88_200, 2, 24, true, Speed::Full), none)
        .unwrap();
    assert_eq!(choice.setting.alt, 2);
    for wrong in [
        want(32_000, 2, 16, true, Speed::Full),
        want(100_000, 2, 24, true, Speed::Full),
        want(48_000, 2, 16, false, Speed::Full),
        want(48_000, 1, 16, true, Speed::Full),
    ] {
        assert_eq!(device.pick(&wrong, none), Err(Error::NoFormat), "{wrong:?}");
    }
}

#[test]
fn a_clock_selector_and_multiplier_lead_to_the_source() {
    let mut parts = headset();
    let at = find(&parts, &[CS_INTERFACE, 0x0A]);
    parts.splice(
        at + 1..at + 1,
        [
            clock_source(0x30),
            clock_selector(0x31, &[0x32, 0x30]),
            clock_multiplier(0x32, CLOCK),
        ],
    );
    for id in [1, 3, 4, 6] {
        let at = find(&parts, &[CS_INTERFACE, if id % 3 == 1 { 2 } else { 3 }, id]);
        let place = if id % 3 == 1 { 7 } else { 8 };
        parts[at][place] = 0x31;
    }
    let device = Device::parse(&config(&parts)).unwrap();
    assert_eq!(device.control.get(0x31).unwrap().sources(), &[0x32, 0x30]);
    assert_eq!(device.control.clock_source(1), Some(CLOCK));
    let rates = discrete(&[48_000]);
    let choice = device
        .pick(&want(48_000, 2, 16, true, Speed::High), |id| {
            (id == CLOCK).then_some(rates)
        })
        .unwrap();
    assert_eq!(choice.clock, Some(CLOCK));
}

#[test]
fn other_formats_and_classes_are_passed_over() {
    let mut parts = dac();
    // Alt 1 becomes a Type II (MPEG) format: it is left out, the rest stay.
    let at = find(&parts, &[CS_INTERFACE, 2, 1, 2, 2]);
    parts[at][3] = 2;
    // A HID interface with an endpoint after it all.
    parts.push(desc(4, &[3, 0, 1, 3, 0, 0, 0]));
    parts.push(endpoint(0x83, 0x03, 8, 10, None));
    let device = Device::parse(&config(&parts)).unwrap();
    assert_eq!(device.alts().map(|a| a.alt).collect::<Vec<_>>(), [2, 3]);
}

/// A second UAC2 function: its own control interface (3) with a clock and
/// a terminal pair, and a streaming interface (4) with one good alt.
fn second_uac2(association: bool) -> Vec<Vec<u8>> {
    let mut parts = vec![];
    if association {
        parts.push(desc(0x0B, &[3, 2, 1, 0, 0x20, 0]));
    }
    parts.extend([
        interface(3, 0, 0, 1, 0x20),
        cs(&[1, 0x00, 0x02, 0x04, 0, 0, 0]),
        clock_source(0x50),
        uac2_input(0x51, 0x0101, 0x50, 2),
        uac2_output(0x52, 0x0301, 0x51, 0x50),
        interface(4, 0, 0, 2, 0x20),
    ]);
    parts.extend(uac2_alt(4, 1, 0x51, 2, (2, 16), 0x03, 0x40));
    parts
}

#[test]
fn only_the_first_uac2_function_s_streams_are_kept() {
    let ours = [(1, 1), (1, 2), (1, 3), (2, 1)];
    let alts = |device: &Device| -> Vec<(u8, u8)> {
        device.alts().map(|a| (a.interface, a.alt)).collect()
    };
    // Bounded by the Interface Association descriptors.
    let mut parts = headset();
    parts.extend(second_uac2(true));
    let device = Device::parse(&config(&parts)).unwrap();
    assert_eq!(alts(&device), ours);
    assert_eq!((device.skipped, device.control.entities().count()), (0, 7));
    // Without them, the second control interface ends the first function.
    let mut parts = headset();
    parts.remove(0);
    parts.extend(second_uac2(false));
    assert_eq!(alts(&Device::parse(&config(&parts)).unwrap()), ours);
    // An association that leaves out interface 2: its stream is passed over.
    let mut parts = headset();
    parts[0][3] = 2;
    assert_eq!(
        alts(&Device::parse(&config(&parts)).unwrap()),
        [(1, 1), (1, 2), (1, 3)]
    );
}

#[test]
fn only_the_uac1_header_s_streams_are_kept() {
    let good = |iface: u8| {
        vec![
            interface(iface, 1, 1, 2, 0),
            uac1_general(1),
            uac1_format(2, 2, 16, Some(&[48_000])),
            endpoint(0x02, 0x09, 4 * 49, 1, Some(0)),
        ]
    };
    // Interface 2 is a good stream the header does not list; then a second
    // function lists interface 6 for itself.
    let mut parts = dac();
    parts.extend(good(2));
    parts.extend([
        interface(5, 0, 0, 1, 0),
        cs(&[1, 0x00, 0x01, 0, 0, 1, 6]),
        cs(&[2, 1, 0x01, 0x01, 0, 2, 3, 0, 0, 0]),
    ]);
    parts.extend(good(6));
    let device = Device::parse(&config(&parts)).unwrap();
    assert_eq!(device.control.streams(), &[1]);
    let alts: Vec<_> = device.alts().map(|a| (a.interface, a.alt)).collect();
    assert_eq!(alts, [(1, 1), (1, 2), (1, 3)]);
    // Listed, interface 2 is kept.
    parts[1] = cs(&[1, 0x00, 0x01, 0, 0, 2, 1, 2]);
    let device = Device::parse(&config(&parts)).unwrap();
    assert_eq!(device.control.streams(), &[1, 2]);
    assert_eq!(device.alts().count(), 4);
}
