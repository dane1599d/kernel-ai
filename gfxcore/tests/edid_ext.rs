//! EDID extension blocks: CTA-861 and DisplayID 1.3 and 2.0 read with their
//! refresh rates and the preferred timing across blocks; then hostile blocks
//! (a count past the bytes, bad checksums, DTD offsets out of range,
//! overrunning data blocks, reserved VICs, DisplayID sections past their
//! block, 255 extensions, seeded mutations), each ending in a display or
//! nothing, never a panic, within the caps and with allocation bounded per
//! thread.

#[path = "../../testkit/hostile.rs"]
mod hostile;

use gfxcore::edid_ext::{
    Display, MAX_EXTENSIONS, MAX_TIMINGS, MAX_VICS, Source, Timing, Vic, read, vic,
};

const BLOCK: usize = 128;

/// The checksum byte of `block` made good.
fn summed(mut block: Vec<u8>) -> Vec<u8> {
    let sum = block[..BLOCK - 1]
        .iter()
        .fold(0u8, |s, &b| s.wrapping_add(b));
    block[BLOCK - 1] = 0u8.wrapping_sub(sum);
    block
}

/// 1920x1080 at 60 Hz: 148.5 MHz over 2200 by 1125.
const DTD_1080P: [u8; 18] = [
    0x02, 0x3A, 0x80, 0x18, 0x71, 0x38, 0x2D, 0x40, 0x58, 0x2C, 0x45, 0x00, 0, 0, 0, 0, 0, 0x1E,
];
/// 1280x720 at 60 Hz: 74.25 MHz over 1650 by 750.
const DTD_720P: [u8; 18] = [
    0x01, 0x1D, 0x00, 0x72, 0x51, 0xD0, 0x1E, 0x20, 0x6E, 0x28, 0x55, 0x00, 0, 0, 0, 0, 0, 0x1E,
];

/// A base block naming `extensions`, its first descriptor `first` (a
/// detailed timing, or a monitor name when None).
fn base(extensions: u8, first: Option<[u8; 18]>) -> Vec<u8> {
    let mut b = vec![0u8; BLOCK];
    b[..8].copy_from_slice(&[0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00]);
    b[0x12] = 1;
    b[0x13] = 4;
    match first {
        Some(d) => b[0x36..0x48].copy_from_slice(&d),
        None => b[0x36 + 3] = 0xFC,
    }
    b[126] = extensions;
    summed(b)
}

/// A CTA-861 block: `data` as its data block collection, then `dtds`.
fn cta(data: &[u8], dtds: &[[u8; 18]]) -> Vec<u8> {
    let mut b = vec![0u8; BLOCK];
    b[0] = 0x02;
    b[1] = 3;
    b[2] = (4 + data.len()) as u8;
    b[4..4 + data.len()].copy_from_slice(data);
    let mut at = 4 + data.len();
    for d in dtds {
        b[at..at + 18].copy_from_slice(d);
        at += 18;
    }
    summed(b)
}

/// A data block with `tag` and `payload`.
fn data_block(tag: u8, payload: &[u8]) -> Vec<u8> {
    let mut v = vec![(tag << 5) | payload.len() as u8];
    v.extend_from_slice(payload);
    v
}

/// A 20-byte DisplayID timing of 3840x2160 at 60 Hz (594 MHz over 4400 by
/// 2250), its clock in `unit_khz`, preferred or not.
fn did_timing(unit_khz: u32, preferred: bool) -> [u8; 20] {
    let mut d = [0u8; 20];
    let clock = 594_000 / unit_khz - 1;
    d[..3].copy_from_slice(&clock.to_le_bytes()[..3]);
    d[3] = if preferred { 0x80 } else { 0 };
    let put =
        |d: &mut [u8; 20], at: usize, v: u16| d[at..at + 2].copy_from_slice(&(v - 1).to_le_bytes());
    put(&mut d, 4, 3840);
    put(&mut d, 6, 560);
    put(&mut d, 8, 176);
    put(&mut d, 10, 88);
    put(&mut d, 12, 2160);
    put(&mut d, 14, 90);
    put(&mut d, 16, 8);
    put(&mut d, 18, 10);
    d
}

/// A DisplayID extension of `version` holding `blocks` (tag, payload), its
/// section checksum good.
fn displayid(version: u8, blocks: &[(u8, Vec<u8>)]) -> Vec<u8> {
    let mut payload = Vec::new();
    for (tag, p) in blocks {
        payload.extend_from_slice(&[*tag, 0, p.len() as u8]);
        payload.extend_from_slice(p);
    }
    let mut b = vec![0u8; BLOCK];
    b[0] = 0x70;
    b[1] = version;
    b[2] = payload.len() as u8;
    b[5..5 + payload.len()].copy_from_slice(&payload);
    let end = 5 + payload.len();
    let sum = b[1..end].iter().fold(0u8, |s, &x| s.wrapping_add(x));
    b[end] = 0u8.wrapping_sub(sum);
    summed(b)
}

fn joined(blocks: &[Vec<u8>]) -> Vec<u8> {
    blocks.concat()
}

fn modes(display: &Display) -> Vec<(u32, u32, u32, bool)> {
    display
        .timings
        .iter()
        .map(|t| (t.width, t.height, t.refresh_mhz, t.interlaced))
        .collect()
}

/// An HDMI TV: VIC 16 native, VICs 4, 5 and 31, VIC 95 (past the table) and
/// a reserved 0; the HDMI VSDB; one DTD of 720p.
fn tv_cta() -> Vec<u8> {
    let mut data = data_block(2, &[0x90, 4, 5, 31, 95, 0]);
    data.extend(data_block(3, &[0x03, 0x0C, 0x00, 0x10, 0x00]));
    cta(&data, &[DTD_720P])
}

#[test]
fn a_base_block_alone() {
    let display = read(&base(0, Some(DTD_1080P))).unwrap();
    assert_eq!(modes(&display), [(1920, 1080, 60_000, false)]);
    assert_eq!(display.preferred.unwrap().source, Source::Base);
    assert_eq!((display.extensions, display.read), (0, 0));
    assert_eq!(display.skipped, Default::default());
    assert!(read(&base(0, None)).unwrap().preferred.is_none());
    let mut bad = base(0, None);
    bad[127] ^= 1;
    assert_eq!(read(&bad), None, "a bad base block is nothing");
}

#[test]
fn a_cta_block_gives_vics_hdmi_and_dtds() {
    let edid = joined(&[base(1, Some(DTD_1080P)), tv_cta()]);
    let display = read(&edid).unwrap();
    assert!(display.hdmi);
    assert_eq!(display.read, 1);
    assert_eq!(
        display.vics,
        [
            Vic {
                number: 16,
                native: true
            },
            Vic {
                number: 4,
                native: false
            },
            Vic {
                number: 5,
                native: false
            },
            Vic {
                number: 31,
                native: false
            },
            Vic {
                number: 95,
                native: false
            },
        ]
    );
    // 1080p from the base block and VIC 16 is kept once.
    assert_eq!(
        modes(&display),
        [
            (1920, 1080, 60_000, false),
            (1280, 720, 60_000, false),
            (1920, 1080, 60_000, true),
            (1920, 1080, 50_000, false),
        ]
    );
    assert_eq!(display.preferred.unwrap().source, Source::Base);
    assert_eq!(
        (display.skipped.untyped_vic, display.skipped.reserved_vic),
        (1, 1)
    );
    // With no detailed timing in the base block, the native VIC is preferred.
    let display = read(&joined(&[base(1, None), tv_cta()])).unwrap();
    let preferred = display.preferred.unwrap();
    assert_eq!(preferred.source, Source::Vic(16));
    assert_eq!(preferred.mode(), (1920, 1080));
    // With no native VIC either, the block's first DTD.
    let plain = cta(&data_block(2, &[4]), &[DTD_720P]);
    let display = read(&joined(&[base(1, None), plain])).unwrap();
    assert_eq!(display.preferred.unwrap().source, Source::CtaDtd);
    assert!(!display.hdmi);
}

#[test]
fn displayid_type_i_and_type_vii() {
    let v13 = displayid(0x13, &[(0x03, did_timing(10, false).to_vec())]);
    let v20 = displayid(0x20, &[(0x22, did_timing(1, true).to_vec())]);
    let display = read(&joined(&[base(2, None), v13, v20])).unwrap();
    assert_eq!(display.read, 2);
    assert_eq!(modes(&display), [(3840, 2160, 60_000, false)]);
    assert_eq!(display.timings[0].source, Source::DisplayIdI);
    // The type VII one is the same timing, kept once, and marked preferred.
    assert_eq!(display.preferred.unwrap().source, Source::DisplayIdVii);
    // A type I block in a 2.0 section, and type VII in 1.3, are not read.
    let crossed = [
        displayid(0x20, &[(0x03, did_timing(10, true).to_vec())]),
        displayid(0x13, &[(0x22, did_timing(1, true).to_vec())]),
    ];
    let display = read(&joined(&[
        base(2, None),
        crossed[0].clone(),
        crossed[1].clone(),
    ]));
    assert!(display.unwrap().timings.is_empty());
    // DisplayID's preferred beats a native VIC; the base block's beats both.
    let did = displayid(0x13, &[(0x03, did_timing(10, true).to_vec())]);
    let display = read(&joined(&[base(2, None), tv_cta(), did.clone()])).unwrap();
    assert_eq!(display.preferred.unwrap().source, Source::DisplayIdI);
    let display = read(&joined(&[base(2, Some(DTD_720P)), tv_cta(), did])).unwrap();
    assert_eq!(display.preferred.unwrap().source, Source::Base);
}

#[test]
fn two_displays_keep_their_own_refresh_rates() {
    let laptop = read(&joined(&[
        base(1, None),
        displayid(0x20, &[(0x22, did_timing(1, true).to_vec())]),
    ]))
    .unwrap();
    let tv = read(&joined(&[base(1, None), tv_cta()])).unwrap();
    assert_eq!(laptop.preferred.unwrap().refresh_mhz, 60_000);
    let fifty = tv.timings.iter().find(|t| t.source == Source::Vic(31));
    assert_eq!(fifty.unwrap().refresh_mhz, 50_000);
}

#[test]
fn the_vic_table() {
    let t = |n| vic(n).map(|t: Timing| (t.width, t.height, t.refresh_mhz / 1000, t.interlaced));
    assert_eq!(t(1), Some((640, 480, 60, false)));
    assert_eq!(t(5), Some((1920, 1080, 60, true)));
    assert_eq!(t(16), Some((1920, 1080, 60, false)));
    assert_eq!(t(17), Some((720, 576, 50, false)));
    assert_eq!(t(32), Some((1920, 1080, 24, false)));
    assert_eq!(t(60), Some((1280, 720, 24, false)));
    assert_eq!(t(63), Some((1920, 1080, 120, false)));
    assert_eq!(t(64), Some((1920, 1080, 100, false)));
    assert_eq!(t(0), None);
    assert_eq!(t(65), None);
    assert_eq!(t(255), None);
}

#[test]
fn a_count_past_the_bytes_reads_what_is_there() {
    let display = read(&joined(&[base(3, None), tv_cta()])).unwrap();
    assert_eq!((display.extensions, display.read), (3, 1));
    assert_eq!(display.skipped.missing, 2);
    // A partial block is missing too.
    let mut edid = joined(&[base(2, None), tv_cta()]);
    edid.extend_from_slice(&tv_cta()[..100]);
    assert_eq!(read(&edid).unwrap().skipped.missing, 1);
}

#[test]
fn a_bad_checksum_drops_that_block_only() {
    let mut bad = tv_cta();
    bad[127] ^= 1;
    let good = displayid(0x13, &[(0x03, did_timing(10, true).to_vec())]);
    let display = read(&joined(&[base(2, None), bad, good])).unwrap();
    assert_eq!((display.read, display.skipped.bad_checksum), (1, 1));
    assert!(!display.hdmi && display.vics.is_empty());
    assert_eq!(modes(&display), [(3840, 2160, 60_000, false)]);
}

#[test]
fn a_dtd_offset_under_4_or_past_127() {
    for offset in [1u8, 2, 3, 128, 200, 255] {
        let mut block = tv_cta();
        block[2] = offset;
        let display = read(&joined(&[base(1, None), summed(block)])).unwrap();
        assert_eq!(display.skipped.bad_dtd_offset, 1, "offset {offset}");
        assert!(display.timings.is_empty() && display.vics.is_empty());
    }
    // 0 is no DTDs and no data blocks; 127 is DTDs from none.
    let mut block = tv_cta();
    block[2] = 0;
    let display = read(&joined(&[base(1, None), summed(block)])).unwrap();
    assert_eq!(display.skipped, Default::default());
    assert!(display.timings.is_empty());
    let mut block = tv_cta();
    block[2] = 127;
    let display = read(&joined(&[base(1, None), summed(block)])).unwrap();
    assert!(display.hdmi);
}

#[test]
fn data_blocks_that_overrun_stop_the_collection() {
    // A video block claiming 31 bytes in a collection of 4.
    let mut data = vec![(2 << 5) | 31, 16, 4, 5];
    data.extend(data_block(3, &[0x03, 0x0C, 0x00]));
    let mut block = cta(&data, &[DTD_720P]);
    block[2] = 8; // the collection ends before the HDMI block
    let display = read(&joined(&[base(1, None), summed(block)])).unwrap();
    assert_eq!(display.skipped.overrun, 1);
    assert!(display.vics.is_empty() && !display.hdmi);
    // A DisplayID data block past its section.
    let mut did = displayid(0x13, &[(0x03, did_timing(10, true).to_vec())]);
    did[5 + 2] = 40;
    let end = 5 + usize::from(did[2]);
    let sum = did[1..end].iter().fold(0u8, |s, &x| s.wrapping_add(x));
    did[end] = 0u8.wrapping_sub(sum);
    let display = read(&joined(&[base(1, None), summed(did)])).unwrap();
    assert_eq!(display.skipped.overrun, 1);
    assert!(display.timings.is_empty());
}

#[test]
fn reserved_vics_are_counted_not_kept() {
    let block = cta(&data_block(2, &[0, 128, 254, 255, 129]), &[]);
    let display = read(&joined(&[base(1, None), block])).unwrap();
    assert_eq!(display.skipped.reserved_vic, 4);
    assert_eq!(
        display.vics,
        [Vic {
            number: 1,
            native: true
        }]
    );
    assert_eq!(display.preferred.unwrap().mode(), (640, 480));
}

#[test]
fn a_displayid_section_past_its_block_or_badly_summed() {
    for len in [122u8, 123, 200, 255] {
        let mut did = displayid(0x13, &[(0x03, did_timing(10, true).to_vec())]);
        did[2] = len;
        let display = read(&joined(&[base(1, None), summed(did)])).unwrap();
        assert_eq!(display.skipped.bad_section, 1, "length {len}");
        assert!(display.timings.is_empty());
    }
    let mut did = displayid(0x13, &[(0x03, did_timing(10, true).to_vec())]);
    did[6] ^= 1; // the section's sum, not the block's
    let display = read(&joined(&[base(1, None), summed(did)])).unwrap();
    assert_eq!(display.skipped.bad_section, 1);
}

#[test]
fn two_hundred_and_fifty_five_extensions_are_capped() {
    let mut blocks = vec![base(255, None)];
    for i in 0..255u8 {
        // Each a different DTD, so none is a repeat.
        let mut d = DTD_720P;
        d[2] = i;
        blocks.push(cta(&data_block(2, &[0x81, 2, 3, 4, 16]), &[d; 6]));
    }
    let edid = joined(&blocks);
    let (display, peak) = hostile::peak_alloc(|| read(&edid).unwrap());
    assert_eq!(display.read as usize, MAX_EXTENSIONS);
    assert_eq!(display.skipped.past_cap as usize, 255 - MAX_EXTENSIONS);
    assert_eq!(display.skipped.missing, 0);
    assert!(display.timings.len() <= MAX_TIMINGS);
    assert!(display.vics.len() <= MAX_VICS);
    assert!(peak < 64 * 1024, "{peak} bytes");
}

/// The bounds every display read keeps.
fn check(edid: &[u8]) {
    let (display, peak) = hostile::peak_alloc(|| read(edid));
    assert!(
        peak < 64 * 1024,
        "{peak} bytes for {} EDID bytes",
        edid.len()
    );
    let Some(display) = display else { return };
    assert!(display.read as usize <= MAX_EXTENSIONS);
    assert!(display.timings.len() <= MAX_TIMINGS);
    assert!(display.vics.len() <= MAX_VICS);
    for t in &display.timings {
        assert!(t.width > 0 && t.height > 0 && t.refresh_mhz > 0, "{t:?}");
    }
    if let Some(p) = display.preferred {
        assert!(p.width > 0 && p.height > 0);
    }
}

fn sample() -> Vec<u8> {
    joined(&[
        base(2, Some(DTD_1080P)),
        tv_cta(),
        displayid(0x20, &[(0x22, did_timing(1, true).to_vec())]),
    ])
}

#[test]
fn every_field_of_every_extension_at_every_extreme() {
    let edid = sample();
    hostile::sweep_fields(&edid, BLOCK..edid.len(), |_, mutated| {
        let mut m = mutated.to_vec();
        for block in m.chunks_mut(BLOCK).skip(1) {
            let fixed = summed(block.to_vec());
            block.copy_from_slice(&fixed);
        }
        check(&m);
    });
}

#[test]
fn seeded_mutations_with_good_checksums() {
    let edid = sample();
    let mut rng = hostile::XorShift::new(0x00ED_1DE8);
    for _ in 0..4_000 {
        let mut m = hostile::mutate(&mut rng, &edid);
        let whole = m.len() / BLOCK * BLOCK;
        for block in m[..whole].chunks_mut(BLOCK) {
            let fixed = summed(block.to_vec());
            block.copy_from_slice(&fixed);
        }
        check(&m);
    }
    hostile::truncations(&edid, |_, cut| check(cut));
}

#[test]
fn every_byte_value_in_the_extensions() {
    let edid = sample();
    for at in BLOCK..edid.len() - 1 {
        for value in [0u8, 1, 3, 4, 0x1F, 0x20, 0x7F, 0x80, 0xFE, 0xFF] {
            let mut m = edid.clone();
            m[at] = value;
            let start = at / BLOCK * BLOCK;
            let fixed = summed(m[start..start + BLOCK].to_vec());
            m[start..start + BLOCK].copy_from_slice(&fixed);
            check(&m);
        }
    }
}
