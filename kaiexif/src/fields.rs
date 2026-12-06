//! The typed values: orientation, dates, rationals, GPS.

/// The eight Exif orientations: how the stored image is turned for display.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Orientation {
    /// 1: as stored.
    Normal,
    /// 2: mirrored left to right.
    MirrorHorizontal,
    /// 3: turned half way.
    Rotate180,
    /// 4: mirrored top to bottom.
    MirrorVertical,
    /// 5: mirrored along the diagonal from the top left.
    Transpose,
    /// 6: turned a quarter clockwise.
    Rotate90,
    /// 7: mirrored along the diagonal from the top right.
    Transverse,
    /// 8: turned a quarter anticlockwise.
    Rotate270,
}

/// A turn for display: mirror left to right first if `flip`, then rotate
/// `rotate` degrees clockwise (0, 90, 180 or 270).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Transform {
    pub flip: bool,
    pub rotate: u16,
}

impl Transform {
    /// Whether width and height trade places.
    pub fn swaps_axes(self) -> bool {
        !self.rotate.is_multiple_of(180)
    }
}

impl Orientation {
    /// From the tag's value, 1 to 8.
    pub fn from_code(code: u16) -> Option<Orientation> {
        use Orientation::*;
        Some(match code {
            1 => Normal,
            2 => MirrorHorizontal,
            3 => Rotate180,
            4 => MirrorVertical,
            5 => Transpose,
            6 => Rotate90,
            7 => Transverse,
            8 => Rotate270,
            _ => return None,
        })
    }

    /// The tag's value, 1 to 8.
    pub fn code(self) -> u16 {
        use Orientation::*;
        match self {
            Normal => 1,
            MirrorHorizontal => 2,
            Rotate180 => 3,
            MirrorVertical => 4,
            Transpose => 5,
            Rotate90 => 6,
            Transverse => 7,
            Rotate270 => 8,
        }
    }

    /// The turn that shows the image upright.
    pub fn transform(self) -> Transform {
        let (flip, rotate) = match self.code() {
            1 => (false, 0),
            2 => (true, 0),
            3 => (false, 180),
            4 => (true, 180),
            5 => (true, 270),
            6 => (false, 90),
            7 => (true, 90),
            _ => (false, 270),
        };
        Transform { flip, rotate }
    }
}

/// A fraction as the file has it; the denominator may be zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rational {
    pub num: u32,
    pub den: u32,
}

/// A date and time as written, `YYYY:MM:DD HH:MM:SS`, with no zone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DateTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

fn digits(b: &[u8]) -> Option<u32> {
    b.iter().try_fold(0u32, |n, c| match c {
        b'0'..=b'9' => Some(n * 10 + u32::from(c - b'0')),
        _ => None,
    })
}

impl DateTime {
    /// Parses the Exif form; a date that does not exist is `None`.
    pub fn parse(s: &str) -> Option<DateTime> {
        let b = s.as_bytes();
        if b.len() != 19
            || b[4] != b':'
            || b[7] != b':'
            || b[10] != b' '
            || b[13] != b':'
            || b[16] != b':'
        {
            return None;
        }
        let year = digits(&b[0..4])?;
        let (month, day) = (digits(&b[5..7])?, digits(&b[8..10])?);
        let (hour, minute, second) = (
            digits(&b[11..13])?,
            digits(&b[14..16])?,
            digits(&b[17..19])?,
        );
        let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
        let days = match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 => 28 + u32::from(leap),
            _ => return None,
        };
        if year == 0 || day == 0 || day > days || hour > 23 || minute > 59 || second > 59 {
            return None;
        }
        Some(DateTime {
            year: year as u16,
            month: month as u8,
            day: day as u8,
            hour: hour as u8,
            minute: minute as u8,
            second: second as u8,
        })
    }
}

/// `+HH:MM` or `-HH:MM` to minutes from UTC, up to 14 hours.
pub(crate) fn parse_offset(s: &str) -> Option<i16> {
    let b = s.as_bytes();
    if b.len() != 6 || b[3] != b':' {
        return None;
    }
    let sign = match b[0] {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let (h, m) = (digits(&b[1..3])?, digits(&b[4..6])?);
    if h > 14 || m > 59 || (h == 14 && m > 0) {
        return None;
    }
    Some(sign * (h * 60 + m) as i16)
}

/// Where the picture was taken. Kept apart from the rest of `Exif`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Gps {
    /// Degrees north (south is negative), in millionths.
    pub latitude_micro: Option<i32>,
    /// Degrees east (west is negative), in millionths.
    pub longitude_micro: Option<i32>,
    /// Metres above sea level (below is negative), in thousandths.
    pub altitude_milli: Option<i64>,
}

/// Degrees, minutes and seconds to millionths of a degree (each part cut, so
/// up to two millionths low), at most `max`
/// degrees; `None` for a zero denominator or a value past it.
pub(crate) fn micro_degrees(dms: [Rational; 3], max: u32) -> Option<u32> {
    let mut total = 0u128;
    for (part, r) in dms.iter().zip([1u128, 60, 3600]) {
        // Minutes and seconds are under 60.
        if part.den == 0 || (r != 1 && u64::from(part.num) >= 60 * u64::from(part.den)) {
            return None;
        }
        total += u128::from(part.num) * 1_000_000 / (u128::from(part.den) * r);
    }
    (total <= u128::from(max) * 1_000_000).then_some(total as u32)
}

/// Metres to thousandths, `None` for a zero denominator.
pub(crate) fn milli(r: Rational) -> Option<i64> {
    if r.den == 0 {
        return None;
    }
    Some((u128::from(r.num) * 1000 / u128::from(r.den)) as i64)
}
