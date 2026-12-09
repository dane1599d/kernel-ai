//! Real descriptors parsed, their fields read, and the media key and NKRO
//! keyboard decoders over them.

use hidreport::consumer::{Consumer, Key};
use hidreport::keyboard::Keyboard;
use hidreport::{Kind, page, parse, usage};

mod common;

use common::{BOOT_KEYBOARD, MEDIA_ARRAY, MOUSE, NKRO_AND_MEDIA};

#[test]
fn the_boot_keyboard_s_fields() {
    let d = parse(BOOT_KEYBOARD).unwrap();
    assert!(!d.report_ids);
    let fields = d.fields();
    // Modifiers, LEDs, keys: the padding is not a field.
    assert_eq!(fields.len(), 3);
    let modifiers = fields[0];
    assert_eq!(
        (
            modifiers.kind,
            modifiers.bit_offset,
            modifiers.size,
            modifiers.count
        ),
        (Kind::Input, 0, 1, 8)
    );
    assert!(modifiers.variable);
    assert_eq!(
        modifiers.range,
        Some((usage(page::KEYBOARD, 0xE0), usage(page::KEYBOARD, 0xE7)))
    );
    let leds = fields[1];
    assert_eq!(
        (leds.kind, leds.count, leds.usage_page),
        (Kind::Output, 5, page::LED)
    );
    let keys = fields[2];
    assert_eq!((keys.bit_offset, keys.size, keys.count), (16, 8, 6));
    assert!(!keys.variable);
    assert_eq!((keys.logical_min, keys.logical_max), (0, 0x65));
    assert_eq!(d.report_bytes(Kind::Input, 0), 8);
    assert_eq!(d.report_bytes(Kind::Output, 0), 1);
    // Left Shift and A, B.
    let report = [0x02, 0, 0x04, 0x05, 0, 0, 0, 0];
    assert_eq!(keys.value(&report, 0), Some(4));
    assert_eq!(d.array_usage(&keys, 4), Some(usage(page::KEYBOARD, 4)));
    assert_eq!(d.usage(&modifiers, 1), Some(usage(page::KEYBOARD, 0xE1)));
    assert_eq!(modifiers.value(&report, 1), Some(1));
}

#[test]
fn a_mouse_s_signed_axes() {
    let d = parse(MOUSE).unwrap();
    let axes = d.fields()[1];
    assert_eq!((axes.logical_min, axes.logical_max), (-127, 127));
    assert!(axes.relative && axes.variable);
    assert_eq!(
        d.listed(&axes),
        [
            usage(page::GENERIC_DESKTOP, 0x30),
            usage(page::GENERIC_DESKTOP, 0x31)
        ]
    );
    let report = [0x01, 0xFB, 0x07];
    assert_eq!(
        (axes.value(&report, 0), axes.value(&report, 1)),
        (Some(-5), Some(7))
    );
    assert_eq!(axes.value(&report, 2), None, "past the count");
    assert_eq!(axes.value(&report[..2], 1), None, "past the report");
}

#[test]
fn report_ids_split_the_reports() {
    let d = parse(NKRO_AND_MEDIA).unwrap();
    assert!(d.report_ids);
    assert_eq!(d.report(Kind::Input, 1).count(), 2);
    assert_eq!(d.report(Kind::Input, 2).count(), 1);
    assert_eq!(d.report_bytes(Kind::Input, 1), 21);
    assert_eq!(d.report_bytes(Kind::Input, 2), 1);
    assert_eq!(d.split(&[2, 0x01]), Some((2, &[0x01][..])));
    assert_eq!(d.split(&[]), None);
}

#[test]
fn media_keys_from_one_bit_usages() {
    let d = parse(NKRO_AND_MEDIA).unwrap();
    let mut consumer = Consumer::new();
    let mut seen = Vec::new();
    // Volume up, then volume up and mute, then nothing.
    for report in [[2, 0b001], [2, 0b101], [2, 0]] {
        consumer.report(&d, &report, |key, down| seen.push((key, down)));
    }
    assert_eq!(
        seen,
        [
            (Key::VolumeUp, true),
            (Key::Mute, true),
            (Key::VolumeUp, false),
            (Key::Mute, false)
        ]
    );
    // A keyboard report (ID 1) leaves the media keys as they are.
    consumer.report(&d, &[2, 0b1000], |_, _| {});
    let mut after = Vec::new();
    consumer.report(&d, &[1; 21], |key, down| after.push((key, down)));
    assert!(after.is_empty());
}

#[test]
fn media_keys_from_a_usage_index() {
    let d = parse(MEDIA_ARRAY).unwrap();
    let mut consumer = Consumer::new();
    let mut seen = Vec::new();
    for report in [
        [0xCD, 0x00],
        [0xB5, 0x00],
        [0x00, 0x00],
        [0xB6, 0],
        [0xEA, 0],
    ] {
        consumer.report(&d, &report, |key, down| seen.push((key, down)));
    }
    assert_eq!(
        seen,
        [
            (Key::PlayPause, true),
            (Key::PlayPause, false),
            (Key::Next, true),
            (Key::Next, false),
            (Key::Previous, true),
            (Key::Previous, false),
            (Key::VolumeDown, true)
        ]
    );
}

#[test]
fn an_nkro_keyboard_reports_every_key_held() {
    let d = parse(NKRO_AND_MEDIA).unwrap();
    let mut keyboard = Keyboard::new();
    let mut seen = Vec::new();
    // Left Control and ten letters at once, then two released.
    let mut report = [0u8; 21];
    report[0] = 1;
    report[1] = 0x01;
    for id in 4..14u8 {
        report[2 + usize::from(id / 8)] |= 1 << (id % 8);
    }
    keyboard.report(&d, &report, |id, down| seen.push((id, down)));
    assert_eq!(seen.len(), 11);
    assert!(seen.iter().all(|&(_, down)| down));
    assert!(seen.contains(&(0xE0, true)) && seen.contains(&(13, true)));
    assert!((4..14).all(|id| keyboard.held(id)));
    seen.clear();
    report[2] &= !(1 << 4 | 1 << 5);
    keyboard.report(&d, &report, |id, down| seen.push((id, down)));
    assert_eq!(seen, [(4, false), (5, false)]);
    // A media report (ID 2) leaves the keys as they are.
    seen.clear();
    keyboard.report(&d, &[2, 0], |id, down| seen.push((id, down)));
    assert!(seen.is_empty());
}

#[test]
fn a_six_key_array_and_its_rollover() {
    let d = parse(BOOT_KEYBOARD).unwrap();
    let mut keyboard = Keyboard::new();
    let mut seen = Vec::new();
    keyboard.report(&d, &[0x02, 0, 0x04, 0, 0, 0, 0, 0], |id, down| {
        seen.push((id, down))
    });
    assert_eq!(seen, [(0x04, true), (0xE1, true)]);
    // ErrorRollOver in every slot: nothing changes.
    seen.clear();
    keyboard.report(&d, &[0, 0, 1, 1, 1, 1, 1, 1], |id, down| {
        seen.push((id, down))
    });
    assert!(seen.is_empty());
    assert!(keyboard.held(0x04) && keyboard.held(0xE1));
    keyboard.report(&d, &[0; 8], |id, down| seen.push((id, down)));
    assert_eq!(seen, [(0x04, false), (0xE1, false)]);
}
