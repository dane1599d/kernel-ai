//! Packet sizes per frame and microframe, and async feedback.

use uac::iso::{Pacer, feedback, period};
use uac::{Endpoint, Error, Speed};

fn endpoint(max_packet: u16, extra: u8, interval: u8) -> Endpoint {
    Endpoint {
        address: 0x01,
        attributes: 0x05,
        max_packet,
        extra,
        interval,
    }
}

/// One second's packet frame counts.
fn second(pacer: &mut Pacer, speed: Speed, interval: u8) -> Vec<u32> {
    let units = match speed {
        Speed::Full => 1_000,
        Speed::High => 8_000,
    };
    let packets = units / period(interval).unwrap();
    (0..packets).map(|_| pacer.next_frames()).collect()
}

#[test]
fn forty_four_one_is_nine_44s_and_a_45() {
    let mut pacer = Pacer::new(44_100, Speed::Full, &endpoint(4 * 45, 0, 1), 4).unwrap();
    let first: Vec<u32> = (0..10).map(|_| pacer.next_frames()).collect();
    assert_eq!(first, [44, 44, 44, 44, 44, 44, 44, 44, 44, 45]);
    assert_eq!(pacer.next_bytes(), 44 * 4);
}

#[test]
fn every_second_sums_exactly_to_the_rate() {
    let rates = [
        8_000, 11_025, 22_050, 32_000, 44_100, 48_000, 88_200, 96_000, 176_400, 192_000,
    ];
    let cases = [
        (Speed::Full, 1),
        (Speed::Full, 2),
        (Speed::Full, 4),
        (Speed::High, 1),
        (Speed::High, 2),
        (Speed::High, 3),
        (Speed::High, 4),
    ];
    for &hz in &rates {
        for (speed, interval) in cases {
            let endpoint = endpoint(1024, 2, interval);
            let mut pacer = Pacer::new(hz, speed, &endpoint, 2).unwrap();
            for _ in 0..3 {
                let packets = second(&mut pacer, speed, interval);
                let sum: u32 = packets.iter().sum();
                assert_eq!(sum, hz, "{hz} {speed:?} {interval}");
                // Each packet is the floor or the ceiling of the mean.
                let low = packets.iter().min().unwrap();
                let high = packets.iter().max().unwrap();
                assert!(high - low <= 1, "{hz} {speed:?} {interval}");
            }
        }
    }
}

#[test]
fn high_speed_packets_are_per_microframe() {
    let mut pacer = Pacer::new(48_000, Speed::High, &endpoint(24, 0, 1), 4).unwrap();
    assert!((0..8).all(|_| pacer.next_bytes() == 24));
    // bInterval 4 is every eighth microframe: a millisecond's 48 frames.
    let mut pacer = Pacer::new(48_000, Speed::High, &endpoint(192, 0, 4), 4).unwrap();
    assert_eq!(pacer.next_frames(), 48);
    let mut pacer = Pacer::new(44_100, Speed::High, &endpoint(24, 0, 1), 4).unwrap();
    let eight: Vec<u32> = (0..80).map(|_| pacer.next_frames()).collect();
    assert_eq!(eight.iter().sum::<u32>(), 441);
}

#[test]
fn packets_must_fit_the_endpoint() {
    // 44.1 kHz needs 45 frames sometimes: 180 bytes, one over 179.
    assert_eq!(
        Pacer::new(44_100, Speed::Full, &endpoint(179, 0, 1), 4),
        Err(Error::PacketTooBig {
            bytes: 180,
            max: 179
        })
    );
    // Two extra transactions triple a high-bandwidth endpoint's room.
    assert!(Pacer::new(384_000, Speed::High, &endpoint(64, 2, 1), 4).is_ok());
    assert!(Pacer::new(384_000, Speed::High, &endpoint(64, 1, 1), 4).is_err());
    assert_eq!(
        Pacer::new(48_000, Speed::Full, &endpoint(192, 0, 1), 0),
        Err(Error::ZeroChannels)
    );
}

#[test]
fn intervals_outside_one_to_sixteen_are_refused() {
    for interval in [0, 17, 255] {
        assert_eq!(
            Pacer::new(48_000, Speed::Full, &endpoint(1023, 0, interval), 4),
            Err(Error::BadInterval(interval))
        );
    }
    assert_eq!(period(16), Ok(1 << 15));
}

#[test]
fn feedback_decodes_at_each_speed() {
    // 48 frames per frame in 10.14: 48 << 14.
    assert_eq!(
        feedback(Speed::Full, &(48u32 << 14).to_le_bytes()[..3]),
        Ok(48 << 16)
    );
    // 44.1 per frame: 44.1 * 2^14 = 722534.4, sent as 722534.
    assert_eq!(feedback(Speed::Full, &[0x66, 0x06, 0x0B]), Ok(722_534 << 2));
    // 6 frames per microframe in 16.16.
    assert_eq!(
        feedback(Speed::High, &(6u32 << 16).to_le_bytes()),
        Ok(6 << 16)
    );
    assert_eq!(feedback(Speed::Full, &[1, 2]), Err(Error::ShortReply));
    assert_eq!(feedback(Speed::High, &[1, 2, 3]), Err(Error::ShortReply));
}

#[test]
fn feedback_sets_the_rate_within_an_eighth_of_nominal() {
    let mut pacer = Pacer::new(48_000, Speed::Full, &endpoint(4 * 60, 0, 1), 4).unwrap();
    // The device runs a little fast: 48.5 frames a frame.
    pacer.feedback(48 << 16 | 0x8000).unwrap();
    let frames: Vec<u32> = (0..4).map(|_| pacer.next_frames()).collect();
    assert_eq!(frames.iter().sum::<u32>(), 194);
    // An eighth off is the limit: 54 and 42 pass, past them does not.
    pacer.feedback(54 << 16).unwrap();
    pacer.feedback(42 << 16).unwrap();
    for value in [(54 << 16) + 1, (42 << 16) - 1, 0, u32::MAX] {
        assert_eq!(
            pacer.feedback(value),
            Err(Error::Feedback {
                value,
                nominal: 48 << 16
            })
        );
    }
    // Feedback whose packets would not fit is refused, the rate kept.
    let mut tight = Pacer::new(48_000, Speed::Full, &endpoint(4 * 49, 0, 1), 4).unwrap();
    assert_eq!(
        tight.feedback(50 << 16),
        Err(Error::PacketTooBig {
            bytes: 200,
            max: 196
        })
    );
    assert_eq!(tight.next_frames(), 48);
}

#[test]
fn high_speed_feedback_is_per_microframe() {
    let mut pacer = Pacer::new(44_100, Speed::High, &endpoint(32, 0, 1), 4).unwrap();
    // 5.5125 frames a microframe, as the device says it.
    let value = (44_100u64 << 16) / 8_000;
    pacer.feedback(value as u32).unwrap();
    let sum: u32 = (0..8_000).map(|_| pacer.next_frames()).sum();
    assert!((44_099..=44_100).contains(&sum), "{sum}");
}

#[test]
fn full_speed_feedback_sent_as_16_16_is_refused_safely() {
    let mut pacer = Pacer::new(48_000, Speed::Full, &endpoint(4 * 60, 0, 1), 4).unwrap();
    // 48.0 in 16.16 read as 10.14 is four times the rate.
    let value = feedback(Speed::Full, &(48u32 << 16).to_le_bytes()).unwrap();
    assert_eq!(value, 192 << 16);
    assert!(matches!(pacer.feedback(value), Err(Error::Feedback { .. })));
    assert_eq!(pacer.next_frames(), 48);
}
