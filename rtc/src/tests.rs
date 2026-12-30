//! The clock read from fake registers, and every way they can be wrong.

use super::*;
use std::vec::Vec;

pub(crate) const CENTURY_AT: u8 = 0x32;
const REGISTER: Century = Century::Register {
    at: CENTURY_AT,
    window: 2000,
};

/// CMOS registers: `uip` reads of status A that show an update first (all of
/// them when `stuck`), and `ticks`, register writes applied one at a time
/// after each read of status A. Writes are kept in order (`set`'s tests); a
/// chip that `ignores_set` keeps running, so SET does not stick and the
/// time it is given is lost to its next update.
pub(crate) struct Fake {
    pub(crate) regs: [u8; 128],
    pub(crate) uip: u32,
    pub(crate) stuck: bool,
    ticks: Vec<(u8, u8)>,
    /// Register writes applied when the fake has served this many reads.
    at_read: Vec<(u32, u8, u8)>,
    reads: u32,
    pub(crate) waited_us: u64,
    pub(crate) writes: Vec<(u8, u8)>,
    pub(crate) ignores_set: bool,
}

impl Fake {
    /// 2026-12-08 23:10:05 in BCD, 24-hour, century 20 at 0x32.
    pub(crate) fn new() -> Self {
        let mut regs = [0u8; 128];
        regs[usize::from(reg::SECONDS)] = 0x05;
        regs[usize::from(reg::MINUTES)] = 0x10;
        regs[usize::from(reg::HOURS)] = 0x23;
        regs[usize::from(reg::DAY)] = 0x08;
        regs[usize::from(reg::MONTH)] = 0x12;
        regs[usize::from(reg::YEAR)] = 0x26;
        regs[usize::from(reg::STATUS_B)] = HOURS_24;
        regs[usize::from(CENTURY_AT)] = 0x20;
        Self {
            regs,
            uip: 0,
            stuck: false,
            ticks: Vec::new(),
            at_read: Vec::new(),
            reads: 0,
            waited_us: 0,
            writes: Vec::new(),
            ignores_set: false,
        }
    }

    pub(crate) fn set(mut self, index: u8, value: u8) -> Self {
        self.regs[usize::from(index)] = value;
        self
    }

    fn read(&mut self, century: Century) -> Result<Reading, Error> {
        read(self, century)
    }
}

impl set::CmosWrite for Fake {
    fn write(&mut self, index: u8, value: u8) {
        self.writes.push((index, value));
        let time = matches!(
            index,
            reg::SECONDS | reg::MINUTES | reg::HOURS | reg::DAY | reg::MONTH | reg::YEAR
        );
        match (self.ignores_set, index) {
            (true, reg::STATUS_B) => self.regs[usize::from(index)] = value & !set::SET,
            (true, _) if time => {}
            _ => self.regs[usize::from(index)] = value,
        }
    }
}

impl Cmos for Fake {
    fn read(&mut self, index: u8) -> u8 {
        self.reads += 1;
        let now = self.reads;
        for &(_, at, value) in self.at_read.iter().filter(|t| t.0 == now) {
            self.regs[usize::from(at)] = value;
        }
        if index != reg::STATUS_A {
            return self.regs[usize::from(index)];
        }
        if !self.ticks.is_empty() {
            let (at, value) = self.ticks.remove(0);
            self.regs[usize::from(at)] = value;
        }
        if self.stuck || self.uip > 0 {
            self.uip = self.uip.saturating_sub(1);
            return UIP;
        }
        0
    }

    fn wait_us(&mut self, us: u32) {
        self.waited_us += u64::from(us);
    }
}

fn utc(year: i32, month: u8, day: u8, hour: u8, minute: u8, second: u8) -> u64 {
    DateTime::date(year, month, day)
        .at(hour, minute, second)
        .seconds() as u64
}

#[test]
fn a_bcd_24_hour_clock_with_a_century_register_reads() {
    let reading = Fake::new().read(REGISTER).unwrap();
    assert_eq!(reading.time, DateTime::date(2026, 12, 8).at(23, 10, 5));
    assert_eq!(reading.unix, utc(2026, 12, 8, 23, 10, 5));
    assert_eq!(reading.unix, 1_796_771_405);
    assert!(!reading.binary && reading.hours_24);
}

#[test]
fn a_binary_12_hour_clock_reads() {
    let clock = |hours| {
        Fake::new()
            .set(reg::STATUS_B, BINARY)
            .set(reg::SECONDS, 59)
            .set(reg::MINUTES, 30)
            .set(reg::HOURS, hours)
            .set(reg::DAY, 29)
            .set(reg::MONTH, 2)
            .set(reg::YEAR, 24)
            .set(CENTURY_AT, 20)
            .read(REGISTER)
            .unwrap()
    };
    for (hours, want) in [(PM | 11, 23), (12, 0), (PM | 12, 12), (1, 1), (PM | 1, 13)] {
        let reading = clock(hours);
        assert_eq!(reading.time, DateTime::date(2024, 2, 29).at(want, 30, 59));
        assert!(reading.binary && !reading.hours_24);
    }
}

#[test]
fn bad_bcd_nibbles_are_refused() {
    for (at, byte) in [
        (reg::SECONDS, 0x5A),
        (reg::MINUTES, 0xA0),
        (reg::HOURS, 0x1F),
        (reg::DAY, 0x0B),
        (reg::MONTH, 0xC1),
        (reg::YEAR, 0x9A),
        (CENTURY_AT, 0x2F),
    ] {
        let read = Fake::new().set(at, byte).read(REGISTER);
        assert_eq!(read, Err(Error::BadBcd(byte)), "register {at:#x}");
    }
}

#[test]
fn fields_out_of_range_are_refused() {
    let century = REGISTER;
    let cases = [
        (reg::MONTH, 0x00, Error::BadMonth(0)),
        (reg::MONTH, 0x13, Error::BadMonth(13)),
        (reg::SECONDS, 0x60, Error::BadSecond(60)),
        (reg::MINUTES, 0x60, Error::BadMinute(60)),
        (reg::HOURS, 0x24, Error::BadHour(24)),
        (reg::DAY, 0x00, Error::BadDay(0)),
        (reg::DAY, 0x32, Error::BadDay(32)),
    ];
    for (at, byte, error) in cases {
        assert_eq!(Fake::new().set(at, byte).read(century), Err(error));
    }
    let mut binary = Fake::new()
        .set(reg::STATUS_B, BINARY | HOURS_24)
        .set(reg::SECONDS, 1)
        .set(reg::MINUTES, 1)
        .set(reg::HOURS, 1)
        .set(reg::DAY, 8)
        .set(reg::MONTH, 12)
        .set(reg::YEAR, 100)
        .set(CENTURY_AT, 20);
    assert_eq!(binary.read(century), Err(Error::BadYear(100)));
}

#[test]
fn a_day_its_month_does_not_have_is_refused() {
    let century = REGISTER;
    let february = |day, year, hundreds| {
        Fake::new()
            .set(reg::MONTH, 0x02)
            .set(reg::DAY, day)
            .set(reg::YEAR, year)
            .set(CENTURY_AT, hundreds)
            .read(century)
    };
    assert_eq!(february(0x31, 0x26, 0x20), Err(Error::BadDay(31)));
    assert_eq!(february(0x30, 0x24, 0x20), Err(Error::BadDay(30)));
    assert_eq!(february(0x29, 0x25, 0x20), Err(Error::BadDay(29)));
    assert!(february(0x29, 0x24, 0x20).is_ok(), "2024 is a leap year");
    assert!(february(0x29, 0x00, 0x20).is_ok(), "so is 2000");
    assert_eq!(
        february(0x29, 0x00, 0x21),
        Err(Error::BadDay(29)),
        "2100 is not"
    );
    let mut april = Fake::new().set(reg::MONTH, 0x04).set(reg::DAY, 0x31);
    assert_eq!(april.read(century), Err(Error::BadDay(31)));
}

#[test]
fn hour_0_in_12_hour_mode_is_refused() {
    let twelve = Fake::new().set(reg::STATUS_B, 0);
    assert_eq!(
        twelve.set(reg::HOURS, 0x00).read(REGISTER),
        Err(Error::BadHour(0))
    );
    let twelve = Fake::new().set(reg::STATUS_B, 0);
    assert_eq!(
        twelve.set(reg::HOURS, PM).read(REGISTER),
        Err(Error::BadHour(0))
    );
    let twelve = Fake::new().set(reg::STATUS_B, 0);
    assert_eq!(
        twelve.set(reg::HOURS, 0x13).read(REGISTER),
        Err(Error::BadHour(13))
    );
    // A PM bit on a 24-hour clock is no hour either.
    let mut day = Fake::new().set(reg::HOURS, PM | 0x01);
    assert_eq!(day.read(REGISTER), Err(Error::BadHour(81)));
}

#[test]
fn a_century_register_out_of_range_is_refused_and_0_means_none() {
    for (byte, error) in [
        (0x18, Error::BadCentury(18)),
        (0x22, Error::BadCentury(22)),
        (0x99, Error::BadCentury(99)),
        (0xFF, Error::BadBcd(0xFF)),
    ] {
        let read = Fake::new().set(CENTURY_AT, byte).read(REGISTER);
        assert_eq!(read, Err(error));
    }
    // 19 is a century, but 1926 is before the epoch.
    let read = Fake::new().set(CENTURY_AT, 0x19).read(REGISTER);
    assert_eq!(read, Err(Error::BeforeEpoch(1926)));
    // A register that reads 0 was never set: the window stands in, and the
    // reading says so.
    let reading = Fake::new().set(CENTURY_AT, 0).read(REGISTER).unwrap();
    assert_eq!(reading.time.year, 2026);
    assert_eq!(
        reading.source,
        Source::EmptyRegister {
            at: CENTURY_AT,
            window: 2000
        }
    );
    let set = Fake::new().read(REGISTER).unwrap();
    assert_eq!(set.source, Source::Register(CENTURY_AT));
    let windowed = Fake::new().read(Century::Window(2000)).unwrap();
    assert_eq!(windowed.source, Source::Window(2000));
}

#[test]
fn decode_without_the_century_byte_is_its_own_error() {
    let raw = Raw {
        second: 0,
        minute: 0,
        hour: 0,
        day: 1,
        month: 1,
        year: 0x26,
        century: None,
        status_b: HOURS_24,
    };
    assert_eq!(
        decode(&raw, REGISTER),
        Err(Error::MissingCentury(CENTURY_AT))
    );
    let raw = Raw {
        century: Some(0x20),
        ..raw
    };
    assert_eq!(decode(&raw, REGISTER).map(|r| r.time.year), Ok(2026));
}

#[test]
fn a_century_index_that_is_not_cmos_ram_is_refused_or_left_for_the_window() {
    for at in [0x00, 0x05, reg::STATUS_B, 0x0D, 0x80, 0xFF] {
        let register = Century::Register { at, window: 2000 };
        assert_eq!(Fake::new().read(register), Err(Error::BadCenturyIndex(at)));
        assert_eq!(Century::from_fadt(Some(at), 2000), Century::Window(2000));
    }
    assert_eq!(Century::from_fadt(None, 2000), Century::Window(2000));
    for at in [0x32, 0x0E, 0x7F] {
        assert_eq!(
            Century::from_fadt(Some(at), 2000),
            Century::Register { at, window: 2000 }
        );
    }
}

#[test]
fn a_two_digit_year_takes_the_stated_window_and_no_other() {
    let at = |year: u8, window: u16| {
        Fake::new()
            .set(reg::YEAR, year)
            .read(Century::Window(window))
            .map(|r| r.time.year)
    };
    assert_eq!(at(0x26, 2000), Ok(2026));
    assert_eq!(at(0x99, 2000), Ok(2099));
    assert_eq!(at(0x79, 1980), Ok(2079));
    assert_eq!(at(0x85, 1980), Ok(1985));
    assert_eq!(at(0x26, 2026), Ok(2026));
    assert_eq!(at(0x25, 2026), Ok(2125));
    assert_eq!(at(0x26, 1969), Err(Error::BadWindow(1969)));
    assert_eq!(at(0x26, 2101), Err(Error::BadWindow(2101)));
}

#[test]
fn the_bounds_are_pinned() {
    assert_eq!(UIP_POLLS * POLL_US, 20_000, "20 ms of UIP polls");
    assert_eq!(MAX_READS, 5);
}

#[test]
fn uip_set_for_one_poll_less_than_the_bound_is_waited_out() {
    let mut fake = Fake::new();
    fake.uip = UIP_POLLS - 1;
    assert!(fake.read(REGISTER).is_ok());
    assert_eq!(fake.waited_us, u64::from((UIP_POLLS - 1) * POLL_US));
}

#[test]
fn uip_stuck_high_is_named_after_bounded_polls() {
    let mut fake = Fake::new();
    fake.stuck = true;
    assert_eq!(fake.read(REGISTER), Err(Error::UpdateStuck));
    assert_eq!(fake.waited_us, u64::from(UIP_POLLS * POLL_US));
}

#[test]
fn an_update_in_progress_is_waited_out() {
    let mut fake = Fake::new();
    fake.uip = 30;
    assert!(fake.read(REGISTER).is_ok());
    assert_eq!(fake.waited_us, 30 * u64::from(POLL_US));
}

#[test]
fn reads_that_do_not_agree_are_read_again_a_bounded_number_of_times() {
    // The second ticks over between the first two reads: the third agrees
    // with the second.
    let mut fake = Fake::new();
    fake.ticks = std::vec![(reg::SECONDS, 0x05), (reg::SECONDS, 0x06)];
    let reading = fake.read(REGISTER).unwrap();
    assert_eq!(reading.time.second, 6);
    // A clock that reads differently every time is named.
    let mut fake = Fake::new();
    fake.ticks = (0..2 * MAX_READS as u8)
        .map(|s| (reg::SECONDS, s))
        .collect();
    assert_eq!(fake.read(REGISTER), Err(Error::Unsettled));
    // One read of status A a snapshot, so one tick each: exactly MAX_READS.
    assert_eq!(fake.ticks.len(), MAX_READS as usize);
}

#[test]
fn a_date_before_1970_is_refused() {
    let read = Fake::new()
        .set(reg::YEAR, 0x69)
        .set(CENTURY_AT, 0x19)
        .read(REGISTER);
    assert_eq!(read, Err(Error::BeforeEpoch(1969)));
    let epoch = Fake::new()
        .set(reg::YEAR, 0x70)
        .set(CENTURY_AT, 0x19)
        .set(reg::MONTH, 0x01)
        .set(reg::DAY, 0x01)
        .set(reg::HOURS, 0)
        .set(reg::MINUTES, 0)
        .set(reg::SECONDS, 0)
        .read(REGISTER);
    assert_eq!(epoch.map(|r| r.unix), Ok(0));
}

#[test]
fn every_error_has_a_text() {
    for error in [
        Error::BadBcd(0),
        Error::UpdateStuck,
        Error::Unsettled,
        Error::BadYear(100),
    ] {
        assert!(!error.text().is_empty());
    }
}

#[test]
fn a_rollover_to_2100_mid_read_is_read_again_and_comes_out_whole() {
    // 2099-12-31 23:59:59, then the clock ticks to 2100-01-01 00:00:00
    // during the second snapshot: the year and the century registers change
    // between the reads of that snapshot, which reads torn.
    let mut fake = Fake::new()
        .set(reg::SECONDS, 0x59)
        .set(reg::MINUTES, 0x59)
        .set(reg::HOURS, 0x23)
        .set(reg::DAY, 0x31)
        .set(reg::MONTH, 0x12)
        .set(reg::YEAR, 0x99)
        .set(CENTURY_AT, 0x20);
    // A snapshot is nine reads: status A, six fields, the century, status B.
    // The second's reads are 10 to 18: the fields tick at its 11th, the
    // year just after it is read (16th) and the century as it is (17th), so
    // that snapshot reads 2199-01-01 00:00:00, torn, and is never decoded.
    let tick = [
        (reg::SECONDS, 0x00),
        (reg::MINUTES, 0x00),
        (reg::HOURS, 0x00),
        (reg::DAY, 0x01),
        (reg::MONTH, 0x01),
    ];
    fake.at_read = tick.iter().map(|&(at, value)| (11, at, value)).collect();
    fake.at_read.push((17, reg::YEAR, 0x00));
    fake.at_read.push((17, CENTURY_AT, 0x21));
    let reading = fake.read(REGISTER).unwrap();
    assert_eq!(reading.time, DateTime::date(2100, 1, 1).at(0, 0, 0));
    assert_eq!(reading.unix, utc(2100, 1, 1, 0, 0, 0));
    assert!(fake.reads > 2 * 9, "read again after the torn snapshot");
}

#[test]
fn errors_show_raw_bytes_in_hex_and_fields_decoded() {
    let show = |error: Error| std::format!("{error}");
    assert_eq!(
        show(Error::BadBcd(0x5A)),
        "a BCD byte with a nibble past 9 (0x5a)"
    );
    assert_eq!(show(Error::BadMonth(13)), "a month out of range (month 13)");
    assert_eq!(
        show(Error::BadCentury(18)),
        "a century register out of range (century 18)"
    );
    assert_eq!(
        show(Error::BadCenturyIndex(0x05)),
        "a century register that is not CMOS RAM (CMOS 0x05)"
    );
    assert_eq!(show(Error::UpdateStuck), "update-in-progress never cleared");
}
