//! Times and spans in 32.32 fixed point, and the NTP era.
//!
//! A [`Time`] is Unix seconds (signed, so before 1970 can be said and refused)
//! and a fraction in units of 2^-32 s. A [`Span`] is a signed difference in the
//! same unit, 64 bits: a little over 68 years either way. All arithmetic is
//! done in `i128` and brought back with a range check, so an offset that does
//! not fit is an error rather than a wrap.

/// Seconds from 1900-01-01 (NTP era 0) to 1970-01-01.
pub const NTP_UNIX_OFFSET: i64 = 2_208_988_800;
const ERA: i64 = 1 << 32;

/// An instant: Unix seconds and a binary fraction of a second.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Time {
    secs: i64,
    frac: u32,
}

/// A signed length of time, in units of 2^-32 s.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Span(i64);

impl Time {
    /// `secs` Unix seconds and `frac` units of 2^-32 s.
    pub const fn new(secs: i64, frac: u32) -> Time {
        Time { secs, frac }
    }
    /// Whole Unix seconds.
    pub const fn unix(secs: i64) -> Time {
        Time { secs, frac: 0 }
    }
    /// Unix seconds and nanoseconds (under a billion, else `None`).
    pub fn from_nanos(secs: i64, nanos: u32) -> Option<Time> {
        if nanos >= 1_000_000_000 {
            return None;
        }
        let frac = ((u64::from(nanos) << 32) / 1_000_000_000) as u32;
        Some(Time { secs, frac })
    }
    pub const fn secs(self) -> i64 {
        self.secs
    }
    pub const fn frac(self) -> u32 {
        self.frac
    }
    /// The fraction as nanoseconds.
    pub fn nanos(self) -> u32 {
        ((u64::from(self.frac) * 1_000_000_000) >> 32) as u32
    }
    pub(crate) fn q(self) -> i128 {
        (i128::from(self.secs) << 32) | i128::from(self.frac)
    }
    pub(crate) fn from_q(q: i128) -> Option<Time> {
        let secs = i64::try_from(q >> 32).ok()?;
        Some(Time {
            secs,
            frac: (q & 0xFFFF_FFFF) as u32,
        })
    }
    /// This instant plus `d`, or `None` past the range.
    pub fn checked_add(self, d: Span) -> Option<Time> {
        Time::from_q(self.q() + i128::from(d.0))
    }
    /// `self - other`, or `None` when the difference is over 68 years.
    pub fn checked_sub(self, other: Time) -> Option<Span> {
        Span::from_q(self.q() - other.q())
    }
    /// The 64-bit NTP timestamp (seconds since 1900 modulo 2^32, fraction);
    /// the era is dropped, as on the wire.
    pub fn to_ntp(self) -> u64 {
        let s = self.secs.wrapping_add(NTP_UNIX_OFFSET) as u32;
        (u64::from(s) << 32) | u64::from(self.frac)
    }
}

impl Span {
    pub const ZERO: Span = Span(0);
    pub const fn from_secs(s: i32) -> Span {
        Span((s as i64) << 32)
    }
    pub const fn from_millis(ms: i32) -> Span {
        Span(((ms as i64) << 32) / 1000)
    }
    /// `None` when the span does not fit (over 68 years).
    pub fn from_nanos(n: i64) -> Option<Span> {
        Span::from_q((i128::from(n) << 32) / 1_000_000_000)
    }
    pub(crate) fn from_q(q: i128) -> Option<Span> {
        i64::try_from(q).ok().map(Span)
    }
    /// The raw value in units of 2^-32 s.
    pub const fn raw(self) -> i64 {
        self.0
    }
    pub fn as_nanos(self) -> i128 {
        (i128::from(self.0) * 1_000_000_000) >> 32
    }
    pub const fn is_negative(self) -> bool {
        self.0 < 0
    }
    /// The size, without a sign (`i64::MIN` is fine).
    pub const fn magnitude(self) -> u64 {
        self.0.unsigned_abs()
    }
}

/// The instant a 64-bit NTP timestamp means, taking the era (each lasts
/// 2^32 s, about 136 years, and era 0 ends in February 2036) that puts it
/// nearest `pivot`, the local clock's reading.
pub(crate) fn from_ntp(raw: u64, pivot: Time) -> Option<Time> {
    let base = i64::from((raw >> 32) as u32).checked_sub(NTP_UNIX_OFFSET)?;
    let d = pivot.secs.checked_sub(base)?;
    let k = d.checked_add(ERA / 2)?.div_euclid(ERA);
    let secs = base.checked_add(k.checked_mul(ERA)?)?;
    Some(Time {
        secs,
        frac: raw as u32,
    })
}
