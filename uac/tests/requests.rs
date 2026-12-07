//! The class requests' SETUP bytes and data, and their replies.

use uac::request::*;
use uac::{Cap, Error, Version};

fn feature(version: Version, channel: u8) -> FeatureAt {
    FeatureAt {
        version,
        unit: 2,
        interface: 0,
        channel,
    }
}

#[test]
fn uac1_sets_and_reads_the_rate_on_the_endpoint() {
    let at = RateAt::Endpoint(0x01);
    let out = set_rate(at, 44_100).unwrap();
    assert_eq!(out.setup, [0x22, 0x01, 0x00, 0x01, 0x01, 0x00, 3, 0]);
    assert_eq!(out.data(), &[0x44, 0xAC, 0x00]);
    assert_eq!(get_rate(at), [0xA2, 0x81, 0x00, 0x01, 0x01, 0x00, 3, 0]);
    assert_eq!(rate_reply(at, &[0x80, 0xBB, 0x00]), Ok(48_000));
    assert_eq!(rate_reply(at, &[0x80, 0xBB]), Err(Error::ShortReply));
    assert_eq!(rate_reply(at, &[0, 0, 0]), Err(Error::BadRate(0)));
}

#[test]
fn uac2_sets_and_reads_the_rate_on_the_clock() {
    let at = RateAt::Clock {
        id: 0x29,
        interface: 0,
    };
    let out = set_rate(at, 48_000).unwrap();
    assert_eq!(out.setup, [0x21, 0x01, 0x00, 0x01, 0x00, 0x29, 4, 0]);
    assert_eq!(out.data(), &[0x80, 0xBB, 0, 0]);
    assert_eq!(get_rate(at), [0xA1, 0x01, 0x00, 0x01, 0x00, 0x29, 4, 0]);
    assert_eq!(rate_reply(at, &[0x00, 0x77, 0x01, 0x00]), Ok(96_000));
    assert_eq!(rate_reply(at, &[0x00, 0x77, 0x01]), Err(Error::ShortReply));
    assert_eq!(
        rate_range(0x29, 0),
        [0xA1, 0x02, 0x00, 0x01, 0x00, 0x29, 194, 0]
    );
    assert_eq!(set_rate(at, 0), Err(Error::BadRate(0)));
    assert_eq!(set_rate(at, 1_000_000), Err(Error::BadRate(1_000_000)));
    let select = select_clock(0x31, 0, 2);
    assert_eq!(select.setup, [0x21, 0x01, 0x00, 0x01, 0x00, 0x31, 1, 0]);
    assert_eq!(select.data(), &[2]);
}

#[test]
fn mute_and_volume_on_a_feature_unit() {
    for version in [Version::Uac1, Version::Uac2] {
        let master = feature(version, 0);
        let set = set_mute(master, true);
        assert_eq!(set.setup, [0x21, 0x01, 0, 0x01, 0, 2, 1, 0]);
        assert_eq!(set.data(), &[1]);
        assert_eq!(set_mute(master, false).data(), &[0]);
        let volume = set_volume(feature(version, 2), -0x0C00);
        assert_eq!(volume.setup, [0x21, 0x01, 2, 0x02, 0, 2, 2, 0]);
        assert_eq!(volume.data(), &[0x00, 0xF4]);
    }
    let get = |version| get_mute(feature(version, 1));
    assert_eq!(get(Version::Uac1), [0xA1, 0x81, 1, 0x01, 0, 2, 1, 0]);
    assert_eq!(get(Version::Uac2), [0xA1, 0x01, 1, 0x01, 0, 2, 1, 0]);
    let uac1 = |kind| get_volume(feature(Version::Uac1, 0), kind);
    assert_eq!(uac1(Get::Cur), Some([0xA1, 0x81, 0, 0x02, 0, 2, 2, 0]));
    assert_eq!(uac1(Get::Min), Some([0xA1, 0x82, 0, 0x02, 0, 2, 2, 0]));
    assert_eq!(uac1(Get::Max), Some([0xA1, 0x83, 0, 0x02, 0, 2, 2, 0]));
    assert_eq!(uac1(Get::Res), Some([0xA1, 0x84, 0, 0x02, 0, 2, 2, 0]));
    assert_eq!(uac1(Get::Range), None);
    let uac2 = |kind| get_volume(feature(Version::Uac2, 0), kind);
    assert_eq!(uac2(Get::Cur), Some([0xA1, 0x01, 0, 0x02, 0, 2, 2, 0]));
    assert_eq!(uac2(Get::Range), Some([0xA1, 0x02, 0, 0x02, 0, 2, 98, 0]));
    assert_eq!(uac2(Get::Min), None);
    assert_eq!(mute_reply(&[1]), Ok(true));
    assert_eq!(mute_reply(&[]), Err(Error::ShortReply));
    assert_eq!(volume_reply(&[0x00, 0xF4]), Ok(-0x0C00));
    assert_eq!(volume_reply(&[0x00]), Err(Error::ShortReply));
}

fn range32(count: u16, triples: &[(u32, u32, u32)]) -> Vec<u8> {
    let mut reply = count.to_le_bytes().to_vec();
    for &(a, b, c) in triples {
        for v in [a, b, c] {
            reply.extend_from_slice(&v.to_le_bytes());
        }
    }
    reply
}

#[test]
fn rate_ranges_are_read_and_checked() {
    let rates = rates_reply(&range32(2, &[(44_100, 48_000, 3_900), (96_000, 96_000, 0)])).unwrap();
    assert_eq!(rates.ranges().len(), 2);
    assert!(rates.has(44_100) && rates.has(48_000) && rates.has(96_000));
    assert!(!rates.has(46_000) && !rates.has(88_200));
    assert_eq!(rates_reply(&range32(0, &[])), Err(Error::EmptyRange));
    assert_eq!(
        rates_reply(&range32(3, &[(48_000, 48_000, 0)])),
        Err(Error::Overrun {
            count: 3,
            bytes: 14
        })
    );
    assert_eq!(
        rates_reply(&range32(0xFFFF, &[])),
        Err(Error::Overrun {
            count: 0xFFFF,
            bytes: 2
        })
    );
    let many: Vec<_> = (1..=17).map(|k| (k * 8_000, k * 8_000, 0)).collect();
    assert_eq!(
        rates_reply(&range32(17, &many)),
        Err(Error::TooMany(Cap::Rates))
    );
    assert_eq!(
        rates_reply(&range32(1, &[(48_000, 44_100, 0)])),
        Err(Error::BadRange)
    );
    assert_eq!(
        rates_reply(&range32(1, &[(0, 48_000, 0)])),
        Err(Error::BadRate(0))
    );
    assert_eq!(rates_reply(&[1]), Err(Error::ShortReply));
}

#[test]
fn volume_ranges_are_read_and_checked() {
    let reply = |count: u16, triples: &[(i16, i16, i16)]| {
        let mut out = count.to_le_bytes().to_vec();
        for &(a, b, c) in triples {
            for v in [a, b, c] {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        out
    };
    assert_eq!(
        volume_range_reply(&reply(2, &[(-0x7F00, -0x1000, 0x100), (-0x1000, 0, 0x80)])),
        Ok(VolumeRange {
            min: -0x7F00,
            max: 0,
            res: 0x100
        })
    );
    assert_eq!(volume_range_reply(&reply(0, &[])), Err(Error::EmptyRange));
    assert_eq!(
        volume_range_reply(&reply(2, &[(0, 1, 1)])),
        Err(Error::Overrun { count: 2, bytes: 8 })
    );
    assert_eq!(
        volume_range_reply(&reply(1, &[(1, 0, 1)])),
        Err(Error::BadRange)
    );
}
