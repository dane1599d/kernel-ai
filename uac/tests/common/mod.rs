//! Descriptor sets built for the tests: a UAC2 high-speed headset and a UAC1
//! full-speed DAC, as lists of descriptors a test may change before
//! [`config`] joins them.

#![allow(dead_code)]

pub const CS_INTERFACE: u8 = 0x24;
pub const CS_ENDPOINT: u8 = 0x25;

/// Joins descriptors under a configuration descriptor with the right
/// wTotalLength.
pub fn config(parts: &[Vec<u8>]) -> Vec<u8> {
    let total: usize = 9 + parts.iter().map(Vec::len).sum::<usize>();
    let mut bytes = vec![9, 2, total as u8, (total >> 8) as u8, 3, 1, 0, 0x80, 50];
    for part in parts {
        bytes.extend_from_slice(part);
    }
    bytes
}

/// A descriptor of `kind` from its body: bLength is put in front.
pub fn desc(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![body.len() as u8 + 2, kind];
    out.extend_from_slice(body);
    out
}

pub fn cs(body: &[u8]) -> Vec<u8> {
    desc(CS_INTERFACE, body)
}

pub fn interface(number: u8, alt: u8, endpoints: u8, subclass: u8, protocol: u8) -> Vec<u8> {
    desc(4, &[number, alt, endpoints, 1, subclass, protocol, 0])
}

/// A 7-byte endpoint (UAC2), or with `uac1` a 9-byte one with bRefresh and
/// bSynchAddress.
pub fn endpoint(
    address: u8,
    attributes: u8,
    size: u16,
    interval: u8,
    synch: Option<u8>,
) -> Vec<u8> {
    let [lo, hi] = size.to_le_bytes();
    let mut body = vec![address, attributes, lo, hi, interval];
    if let Some(synch) = synch {
        body.extend_from_slice(&[0, synch]);
    }
    desc(5, &body)
}

fn rate3(hz: u32) -> [u8; 3] {
    let b = hz.to_le_bytes();
    [b[0], b[1], b[2]]
}

pub const CLOCK: u8 = 0x29;

/// UAC2 input terminal.
pub fn uac2_input(id: u8, terminal_type: u16, clock: u8, channels: u8) -> Vec<u8> {
    let [t0, t1] = terminal_type.to_le_bytes();
    cs(&[2, id, t0, t1, 0, clock, channels, 3, 0, 0, 0, 0, 0, 0, 0])
}

/// UAC2 output terminal.
pub fn uac2_output(id: u8, terminal_type: u16, source: u8, clock: u8) -> Vec<u8> {
    let [t0, t1] = terminal_type.to_le_bytes();
    cs(&[3, id, t0, t1, 0, source, clock, 0, 0, 0])
}

/// UAC2 feature unit: four bytes of controls for the master and each channel.
pub fn uac2_feature(id: u8, source: u8, controls: &[u32]) -> Vec<u8> {
    let mut body = vec![6, id, source];
    for c in controls {
        body.extend_from_slice(&c.to_le_bytes());
    }
    body.push(0);
    cs(&body)
}

pub fn clock_source(id: u8) -> Vec<u8> {
    cs(&[0x0A, id, 0x03, 0x07, 0, 0])
}

pub fn clock_selector(id: u8, pins: &[u8]) -> Vec<u8> {
    let mut body = vec![0x0B, id, pins.len() as u8];
    body.extend_from_slice(pins);
    body.extend_from_slice(&[0x03, 0]);
    cs(&body)
}

pub fn clock_multiplier(id: u8, source: u8) -> Vec<u8> {
    cs(&[0x0C, id, source, 0, 0])
}

/// UAC2 AS_GENERAL: PCM, Type I.
pub fn uac2_general(terminal: u8, channels: u8) -> Vec<u8> {
    cs(&[1, terminal, 0, 1, 1, 0, 0, 0, channels, 3, 0, 0, 0, 0])
}

pub fn uac2_format(subslot: u8, bits: u8) -> Vec<u8> {
    cs(&[2, 1, subslot, bits])
}

/// A UAC2 streaming alt setting with an OUT or IN data endpoint, and a
/// feedback endpoint for an async OUT one.
pub fn uac2_alt(
    iface: u8,
    alt: u8,
    terminal: u8,
    channels: u8,
    format: (u8, u8),
    data: u8,
    size: u16,
) -> Vec<Vec<u8>> {
    let out = data & 0x80 == 0;
    let mut parts = vec![
        interface(iface, alt, 1 + u8::from(out), 2, 0x20),
        uac2_general(terminal, channels),
        uac2_format(format.0, format.1),
        endpoint(data, 0x05, size, 1, None),
        desc(CS_ENDPOINT, &[1, 0, 0, 0, 0, 0]),
    ];
    if out {
        parts.push(endpoint(0x80 | (data & 0xF), 0x11, 4, 4, None));
    }
    parts
}

/// A typical UAC2 headset at high speed: one internal programmable clock;
/// playback USB in (1) -> feature (2) -> headphones (3); capture mic (4) ->
/// feature (5) -> USB out (6). Streaming interface 1 plays at 16 bits
/// (alt 1), 24 in 3 bytes (alt 2) and 24 in 4 (alt 3); interface 2 records
/// mono 16 bits.
pub fn headset() -> Vec<Vec<u8>> {
    let mut parts = vec![
        desc(0x0B, &[0, 3, 1, 0, 0x20, 0]),
        interface(0, 0, 0, 1, 0x20),
        cs(&[1, 0x00, 0x02, 0x04, 0, 0, 0]),
        clock_source(CLOCK),
        uac2_input(1, 0x0101, CLOCK, 2),
        uac2_feature(2, 1, &[0x0F, 0x0C, 0x0C]),
        uac2_output(3, 0x0402, 2, CLOCK),
        uac2_input(4, 0x0201, CLOCK, 1),
        uac2_feature(5, 4, &[0x0F, 0x0C]),
        uac2_output(6, 0x0101, 5, CLOCK),
        interface(1, 0, 0, 2, 0x20),
    ];
    parts.extend(uac2_alt(1, 1, 1, 2, (2, 16), 0x01, 0x40));
    parts.extend(uac2_alt(1, 2, 1, 2, (3, 24), 0x01, 0x60));
    parts.extend(uac2_alt(1, 3, 1, 2, (4, 24), 0x01, 0xC0));
    parts.push(interface(2, 0, 0, 2, 0x20));
    parts.extend(uac2_alt(2, 1, 6, 1, (2, 16), 0x82, 0x40));
    parts
}

/// A UAC1 format: Type I, discrete rates, or continuous with `None`.
pub fn uac1_format(channels: u8, subslot: u8, bits: u8, rates: Option<&[u32]>) -> Vec<u8> {
    let mut body = vec![2, 1, channels, subslot, bits];
    match rates {
        Some(list) => {
            body.push(list.len() as u8);
            for &hz in list {
                body.extend_from_slice(&rate3(hz));
            }
        }
        None => {
            body.push(0);
            body.extend_from_slice(&rate3(8_000));
            body.extend_from_slice(&rate3(96_000));
        }
    }
    cs(&body)
}

pub fn uac1_general(terminal: u8) -> Vec<u8> {
    cs(&[1, terminal, 1, 1, 0])
}

/// A UAC1 DAC at full speed: USB in (1) -> feature (2, master mute and
/// volume) -> speaker (3). Alt 1 is 16 bits at 44.1, 48 and 96 kHz
/// (adaptive); alt 2 is 24 bits in 3 bytes from 8 to 96 kHz; alt 3 is 16
/// bits at 48 kHz, async with a feedback endpoint named by bSynchAddress.
pub fn dac() -> Vec<Vec<u8>> {
    vec![
        interface(0, 0, 0, 1, 0),
        cs(&[1, 0x00, 0x01, 0, 0, 1, 1]),
        cs(&[2, 1, 0x01, 0x01, 0, 2, 3, 0, 0, 0]),
        cs(&[6, 2, 1, 1, 0x03, 0, 0, 0]),
        cs(&[3, 3, 0x01, 0x03, 0, 2, 0]),
        interface(1, 0, 0, 2, 0),
        interface(1, 1, 1, 2, 0),
        uac1_general(1),
        uac1_format(2, 2, 16, Some(&[44_100, 48_000, 96_000])),
        endpoint(0x01, 0x09, 4 * 97, 1, Some(0)),
        desc(CS_ENDPOINT, &[1, 1, 0, 0, 0]),
        interface(1, 2, 1, 2, 0),
        uac1_general(1),
        uac1_format(2, 3, 24, None),
        endpoint(0x01, 0x09, 6 * 97, 1, Some(0)),
        interface(1, 3, 2, 2, 0),
        uac1_general(1),
        uac1_format(2, 2, 16, Some(&[48_000])),
        endpoint(0x01, 0x05, 4 * 49, 1, Some(0x81)),
        endpoint(0x81, 0x01, 3, 1, Some(0)),
    ]
}

/// The index of the first part whose bytes start with `prefix` after bLength.
pub fn find(parts: &[Vec<u8>], prefix: &[u8]) -> usize {
    parts
        .iter()
        .position(|p| p[1..].starts_with(prefix))
        .expect("the part is in the set")
}
