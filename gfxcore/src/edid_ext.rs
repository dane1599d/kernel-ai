//! The EDID extension blocks after the base block (plan 6 H-6, ahead of P7):
//! CTA-861 (a TV's or an HDMI monitor's) and DisplayID 1.3 and 2.0 (a laptop
//! panel's or a high-resolution monitor's). Each display's timings come with
//! their refresh rates, so a caller can keep them per display.
//!
//! The base block's extension count (byte 126) says how many blocks follow;
//! at most [`MAX_EXTENSIONS`] are read and the rest counted, and blocks it
//! names that the bytes do not hold are counted missing. Every block has its own checksum: a block that fails it is
//! dropped and the others are kept.
//!
//! - CTA-861: detailed timing descriptors from the block's DTD offset (4 to
//!   127; 0 is none), the video data block's VICs with their native flag
//!   ([`vic`] types VICs 1 to 64 from CTA-861's table), and whether an HDMI
//!   vendor-specific data block (IEEE OUI 00-0C-03) is present.
//! - DisplayID: one section per block, its length kept inside the block and
//!   its own checksum holding; type I timings (DisplayID 1.x) and type VII
//!   (2.0).
//!
//! The preferred timing across all blocks is the base block's first detailed
//! timing, else the first DisplayID timing marked preferred, else the first
//! native VIC that is typed, else the first CTA-861 detailed timing.
//!
//! Written from VESA E-EDID 1.4, CTA-861-G and VESA DisplayID 1.3 and 2.0.

use alloc::vec::Vec;

use crate::edid;

const BLOCK: usize = 128;
/// Extension blocks read at most; past it they are counted, not read.
pub const MAX_EXTENSIONS: usize = 16;
/// Timings kept at most from one EDID.
pub const MAX_TIMINGS: usize = 256;
/// VICs kept at most; SVDs past it are counted.
pub const MAX_VICS: usize = 64;
const DTD: usize = 18;
const CTA_TAG: u8 = 0x02;
const DISPLAYID_TAG: u8 = 0x70;
/// The HDMI Licensing IEEE OUI, least significant byte first.
const HDMI_OUI: [u8; 3] = [0x03, 0x0C, 0x00];

/// A timing: its active area, its refresh rate and where it came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timing {
    pub width: u32,
    pub height: u32,
    /// The refresh rate in mHz (59,940 for 59.94 Hz); for an interlaced
    /// timing, the field rate.
    pub refresh_mhz: u32,
    pub interlaced: bool,
    pub source: Source,
}

impl Timing {
    /// The mode, width by height.
    pub fn mode(&self) -> edid::Mode {
        (self.width, self.height)
    }
}

/// Where a timing was read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// A detailed timing in the base block.
    Base,
    /// A detailed timing in a CTA-861 block.
    CtaDtd,
    /// A video data block's VIC.
    Vic(u8),
    /// A DisplayID type I timing.
    DisplayIdI,
    /// A DisplayID type VII timing.
    DisplayIdVii,
}

/// A VIC from a video data block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Vic {
    pub number: u8,
    /// The display's native format (SVD values 129 to 192).
    pub native: bool,
}

/// What was passed over, by why.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Skipped {
    /// Blocks the extension count names that the bytes do not hold.
    pub missing: u16,
    /// Blocks past [`MAX_EXTENSIONS`].
    pub past_cap: u16,
    /// Blocks dropped for a bad checksum.
    pub bad_checksum: u16,
    /// Blocks of a tag not read here (a block map, say).
    pub other_tag: u16,
    /// CTA-861 blocks with a DTD offset of 1 to 3 or past 127.
    pub bad_dtd_offset: u16,
    /// Data blocks that ran past their collection or section.
    pub overrun: u16,
    /// SVDs that are reserved (0, 128, 254, 255).
    pub reserved_vic: u16,
    /// VICs past [`vic`]'s table, kept as numbers only.
    pub untyped_vic: u16,
    /// DisplayID sections whose length runs past the block, or whose
    /// checksum fails.
    pub bad_section: u16,
    /// Timings that describe nothing (an empty area, no clock, or a refresh
    /// under 1 mHz), or past [`MAX_TIMINGS`].
    pub bad_timing: u16,
    /// DisplayID timing blocks whose payload is not whole 20-byte
    /// descriptors (the whole ones are read).
    pub partial_descriptor: u16,
    /// SVDs past [`MAX_VICS`], neither kept nor typed.
    pub past_vic_cap: u16,
}

/// One display's EDID, base block and extensions.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Display {
    /// Every timing, base block first, then each extension in order; the
    /// same timing from two places is kept once (the first).
    pub timings: Vec<Timing>,
    pub preferred: Option<Timing>,
    pub vics: Vec<Vic>,
    /// An HDMI vendor-specific data block is present.
    pub hdmi: bool,
    /// The extension count the base block gives.
    pub extensions: u8,
    /// Extension blocks read whole with a good checksum.
    pub read: u16,
    pub skipped: Skipped,
}

impl Display {
    fn add(&mut self, timing: Option<Timing>) -> Option<Timing> {
        let Some(timing) = timing else {
            self.skipped.bad_timing = self.skipped.bad_timing.saturating_add(1);
            return None;
        };
        let same = |t: &Timing| {
            (t.width, t.height, t.refresh_mhz, t.interlaced)
                == (
                    timing.width,
                    timing.height,
                    timing.refresh_mhz,
                    timing.interlaced,
                )
        };
        if !self.timings.iter().any(same) {
            if self.timings.len() == MAX_TIMINGS {
                self.skipped.bad_timing = self.skipped.bad_timing.saturating_add(1);
                return None;
            }
            self.timings.push(timing);
        }
        Some(timing)
    }
}

fn bump(counter: &mut u16) {
    *counter = counter.saturating_add(1);
}

fn checksum_holds(bytes: &[u8]) -> bool {
    bytes.iter().fold(0u8, |sum, &b| sum.wrapping_add(b)) == 0
}

/// Reads `edid`'s base block and its extensions. None when the base block is
/// missing, has no header or fails its checksum.
pub fn read(edid: &[u8]) -> Option<Display> {
    let base = edid::base(edid)?;
    let mut display = Display {
        extensions: base[126],
        ..Display::default()
    };
    let mut preferred = None;
    for (i, d) in base[0x36..0x36 + 4 * DTD].chunks(DTD).enumerate() {
        if is_timing(d) {
            let timing = display.add(dtd(d, Source::Base));
            if i == 0 {
                preferred = timing;
            }
        }
    }
    let mut cta_native = None;
    let mut cta_first = None;
    let mut displayid = None;
    let count = usize::from(display.extensions);
    let readable = count.min(MAX_EXTENSIONS);
    display.skipped.past_cap = (count - readable) as u16;
    for index in 1..=readable {
        let Some(block) = edid.get(index * BLOCK..(index + 1) * BLOCK) else {
            display.skipped.missing = (readable + 1 - index) as u16;
            break;
        };
        if !checksum_holds(block) {
            bump(&mut display.skipped.bad_checksum);
            continue;
        }
        display.read += 1;
        match block[0] {
            CTA_TAG => {
                let (native, first) = cta(block, &mut display);
                cta_native = cta_native.or(native);
                cta_first = cta_first.or(first);
            }
            DISPLAYID_TAG => displayid = displayid.or(display_id(block, &mut display)),
            _ => bump(&mut display.skipped.other_tag),
        }
    }
    display.preferred = preferred.or(displayid).or(cta_native).or(cta_first);
    Some(display)
}

/// Whether an 18-byte descriptor is a detailed timing (a pixel clock not 0).
fn is_timing(d: &[u8]) -> bool {
    d[0] != 0 || d[1] != 0
}

/// The refresh rate in mHz, rounded to nearest, of `clock_hz` over a
/// `h_total` by `v_total` frame shown in `fields` (2 when interlaced: the
/// field rate). None when there is none, or it is under 1 mHz.
fn refresh(clock_hz: u64, h_total: u32, v_total: u32, fields: u64) -> Option<u32> {
    let pixels = u64::from(h_total) * u64::from(v_total);
    if pixels == 0 || clock_hz == 0 {
        return None;
    }
    let rate = (clock_hz * 1000 * fields + pixels / 2) / pixels;
    u32::try_from(rate).ok().filter(|&r| r > 0)
}

/// A detailed timing descriptor (E-EDID section 3.10.2): the clock in
/// 10 kHz units, the active and blanking pixels with their high nibbles. An
/// interlaced one gives its vertical lines per field: its frame is twice the
/// active lines tall, and twice the field's lines plus one long, shown at
/// twice the frame rate (the field rate).
fn dtd(d: &[u8], source: Source) -> Option<Timing> {
    let clock_hz = u64::from(u16::from_le_bytes([d[0], d[1]])) * 10_000;
    let width = u32::from(d[2]) | (u32::from(d[4] & 0xF0) << 4);
    let h_blank = u32::from(d[3]) | (u32::from(d[4] & 0x0F) << 8);
    let height = u32::from(d[5]) | (u32::from(d[7] & 0xF0) << 4);
    let v_blank = u32::from(d[6]) | (u32::from(d[7] & 0x0F) << 8);
    if width == 0 || height == 0 {
        return None;
    }
    let interlaced = d[17] & 0x80 != 0;
    let (height, v_total, fields) = match interlaced {
        true => (2 * height, 2 * (height + v_blank) + 1, 2),
        false => (height, height + v_blank, 1),
    };
    Some(Timing {
        width,
        height,
        refresh_mhz: refresh(clock_hz, width + h_blank, v_total, fields)?,
        interlaced,
        source,
    })
}

/// A CTA-861 block: its data block collection (bytes 4 up to the DTD
/// offset) and its DTDs. Returns the first native typed VIC's timing and the
/// first DTD's.
fn cta(block: &[u8], display: &mut Display) -> (Option<Timing>, Option<Timing>) {
    let offset = usize::from(block[2]);
    if offset == 0 {
        return (None, None);
    }
    if !(4..=127).contains(&offset) {
        bump(&mut display.skipped.bad_dtd_offset);
        return (None, None);
    }
    let mut native = None;
    let mut at = 4;
    while at < offset {
        let header = block[at];
        let (tag, len) = (header >> 5, usize::from(header & 0x1F));
        let Some(payload) = block
            .get(at + 1..at + 1 + len)
            .filter(|_| at + 1 + len <= offset)
        else {
            bump(&mut display.skipped.overrun);
            break;
        };
        match tag {
            2 => {
                for &svd in payload {
                    if let Some(timing) = svd_timing(svd, display)
                        && native.is_none()
                    {
                        native = Some(timing);
                    }
                }
            }
            3 if payload.get(..3) == Some(&HDMI_OUI) => display.hdmi = true,
            _ => {}
        }
        at += 1 + len;
    }
    let mut first = None;
    let mut at = offset;
    // DTDs end at the checksum byte or at padding (a clock of 0).
    while at + DTD <= 127 && is_timing(&block[at..at + DTD]) {
        let timing = display.add(dtd(&block[at..at + DTD], Source::CtaDtd));
        first = first.or(timing);
        at += DTD;
    }
    (native, first)
}

/// One short video descriptor: its VIC kept, its timing added when typed.
/// Returns the timing when the SVD marks it native.
fn svd_timing(svd: u8, display: &mut Display) -> Option<Timing> {
    let (number, native) = match svd {
        0 | 128 | 254 | 255 => {
            bump(&mut display.skipped.reserved_vic);
            return None;
        }
        129..=192 => (svd & 0x7F, true),
        _ => (svd, false),
    };
    if display.vics.len() == MAX_VICS {
        bump(&mut display.skipped.past_vic_cap);
        return None;
    }
    display.vics.push(Vic { number, native });
    let Some(timing) = vic(number) else {
        bump(&mut display.skipped.untyped_vic);
        return None;
    };
    let timing = display.add(Some(timing))?;
    native.then_some(timing)
}

/// A DisplayID section in an extension block: from byte 1, its version,
/// payload length, product type and extension count, then data blocks, then
/// its checksum. Returns the first timing marked preferred.
fn display_id(block: &[u8], display: &mut Display) -> Option<Timing> {
    let version = block[1];
    let len = usize::from(block[2]);
    // The section's 4 header bytes, its payload and its checksum lie before
    // the block's own checksum at 127.
    let end = 5 + len;
    if end >= 127 || !checksum_holds(&block[1..=end]) {
        bump(&mut display.skipped.bad_section);
        return None;
    }
    let mut preferred = None;
    let mut at = 5;
    while at + 3 <= end {
        let (tag, payload_len) = (block[at], usize::from(block[at + 2]));
        if tag == 0 && payload_len == 0 {
            break; // padding
        }
        let Some(payload) = block
            .get(at + 3..at + 3 + payload_len)
            .filter(|_| at + 3 + payload_len <= end)
        else {
            bump(&mut display.skipped.overrun);
            break;
        };
        let kind = match (tag, version >= 0x20) {
            (0x03, false) => Some(Source::DisplayIdI),
            (0x22, true) => Some(Source::DisplayIdVii),
            _ => None,
        };
        if let Some(kind) = kind {
            let (whole, rest) = payload.as_chunks::<20>();
            if !rest.is_empty() {
                bump(&mut display.skipped.partial_descriptor);
            }
            for d in whole {
                let marked = d[3] & 0x80 != 0;
                if let Some(timing) = display.add(displayid_timing(d, kind))
                    && marked
                {
                    preferred = preferred.or(Some(timing));
                }
            }
        }
        at += 3 + payload_len;
    }
    preferred
}

/// A 20-byte DisplayID detailed timing: the pixel clock (in 10 kHz units for
/// type I, 1 kHz for type VII) and each count stored one less than it is.
fn displayid_timing(d: &[u8], kind: Source) -> Option<Timing> {
    let clock = u64::from(u32::from_le_bytes([d[0], d[1], d[2], 0])) + 1;
    let clock_hz = match kind {
        Source::DisplayIdVii => clock * 1_000,
        _ => clock * 10_000,
    };
    let field = |at: usize| u32::from(u16::from_le_bytes([d[at], d[at + 1]])) + 1;
    let (width, h_blank) = (field(4), field(6));
    let (height, v_blank) = (field(12), field(14));
    Some(Timing {
        width,
        height,
        refresh_mhz: refresh(clock_hz, width + h_blank, height + v_blank, 1)?,
        interlaced: d[3] & 0x10 != 0,
        source: kind,
    })
}

/// CTA-861's VICs 1 to 64 (CTA-861-G table 3): width, height, nominal
/// refresh in Hz, interlaced. The double-clocked 480i, 576i, 240p and 288p
/// formats give their width as sent, 1440 or 2880. Each 59.94 Hz format is
/// also its 60 Hz twin; the nominal rate is given.
const VICS: [(u16, u16, u16, bool); 64] = [
    (640, 480, 60, false),
    (720, 480, 60, false),
    (720, 480, 60, false),
    (1280, 720, 60, false),
    (1920, 1080, 60, true),
    (1440, 480, 60, true),
    (1440, 480, 60, true),
    (1440, 240, 60, false),
    (1440, 240, 60, false),
    (2880, 480, 60, true),
    (2880, 480, 60, true),
    (2880, 240, 60, false),
    (2880, 240, 60, false),
    (1440, 480, 60, false),
    (1440, 480, 60, false),
    (1920, 1080, 60, false),
    (720, 576, 50, false),
    (720, 576, 50, false),
    (1280, 720, 50, false),
    (1920, 1080, 50, true),
    (1440, 576, 50, true),
    (1440, 576, 50, true),
    (1440, 288, 50, false),
    (1440, 288, 50, false),
    (2880, 576, 50, true),
    (2880, 576, 50, true),
    (2880, 288, 50, false),
    (2880, 288, 50, false),
    (1440, 576, 50, false),
    (1440, 576, 50, false),
    (1920, 1080, 50, false),
    (1920, 1080, 24, false),
    (1920, 1080, 25, false),
    (1920, 1080, 30, false),
    (2880, 480, 60, false),
    (2880, 480, 60, false),
    (2880, 576, 50, false),
    (2880, 576, 50, false),
    (1920, 1080, 50, true),
    (1920, 1080, 100, true),
    (1280, 720, 100, false),
    (720, 576, 100, false),
    (720, 576, 100, false),
    (1440, 576, 100, true),
    (1440, 576, 100, true),
    (1920, 1080, 120, true),
    (1280, 720, 120, false),
    (720, 480, 120, false),
    (720, 480, 120, false),
    (1440, 480, 120, true),
    (1440, 480, 120, true),
    (720, 576, 200, false),
    (720, 576, 200, false),
    (1440, 576, 200, true),
    (1440, 576, 200, true),
    (720, 480, 240, false),
    (720, 480, 240, false),
    (1440, 480, 240, true),
    (1440, 480, 240, true),
    (1280, 720, 24, false),
    (1280, 720, 25, false),
    (1280, 720, 30, false),
    (1920, 1080, 120, false),
    (1920, 1080, 100, false),
];

/// VIC `number`'s timing, for VICs 1 to 64; None for the rest.
pub fn vic(number: u8) -> Option<Timing> {
    let &(width, height, hz, interlaced) = VICS.get(usize::from(number).checked_sub(1)?)?;
    Some(Timing {
        width: u32::from(width),
        height: u32::from(height),
        refresh_mhz: u32::from(hz) * 1000,
        interlaced,
        source: Source::Vic(number),
    })
}
