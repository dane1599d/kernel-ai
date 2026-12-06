#![allow(dead_code)]
use std::sync::LazyLock;
use webnet::Headers;
use webnet::origin::{Origin, Partition};

/// The partition the tests' cache entries are in: one page's, framing itself.
pub static PART: LazyLock<Partition> = LazyLock::new(|| {
    let o = Origin::of("https://app.test");
    Partition::new(&o, &o).unwrap()
});

/// Another site's partition.
pub static OTHER: LazyLock<Partition> = LazyLock::new(|| {
    let o = Origin::of("https://evil.test");
    Partition::new(&o, &o).unwrap()
});

pub fn h(lines: &[(&str, &str)]) -> Headers {
    Headers::from_pairs(lines.iter().copied()).unwrap()
}

/// RFC 9110 5.6.7's example, `Sun, 06 Nov 1994 08:49:37 GMT`.
pub const T0: u64 = 784_111_777;

/// An IMF-fixdate for `t` seconds since the epoch (the inverse of the parser,
/// written here so a test names its times in seconds).
pub fn date(t: u64) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let days = (t / 86_400) as i64;
    let secs = t % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{}, {:02} {} {} {:02}:{:02}:{:02} GMT",
        DAYS[(days % 7) as usize],
        d,
        MONTHS[(m - 1) as usize],
        y,
        secs / 3600,
        secs % 3600 / 60,
        secs % 60
    )
}

/// A small deterministic generator for the hostile tests.
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    /// `n` bytes drawn mostly from the characters header grammars care about.
    pub fn text(&mut self, n: usize) -> String {
        const SET: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJ0123456789=,;\" \t\\-*:/.%[]@";
        (0..n).map(|_| SET[self.below(SET.len())] as char).collect()
    }
}
