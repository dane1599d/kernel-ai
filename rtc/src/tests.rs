//! The clock read from fake registers, and every way they can be wrong.

use super::*;
use std::vec::Vec;

const CENTURY_AT: u8 = 0x32;

/// CMOS registers: `uip` reads of status A that show an update first (all of
/// them when `stuck`), and `ticks`, register writes applied one at a time
/// after each read of status A.
struct Fake {
    regs: [u8; 128],
    uip: u32,
    stuck: bool,
    ticks: Vec<(u8, u8)>,
    waited_us: u64,
}

impl Fake {
    /// 2026-12-08 23:10:05 in BCD, 24-hour, century 20 at 0x32.
    fn new() -> Self {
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
            waited_us: 0,
        }
    }

    fn set(mut self, index: u8, value: u8) -> Self {
        self.regs[usize::from(index)] = value;
        self
    }

    fn read(&mut self, century: Century) -> Result<Reading, Error> {
        read(self, century)
    }
}

impl Cmos for Fake {
    fn read(&mut self, index: u8) -> u8 {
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
    let reading = Fake::new().read(Century::Register(CENTURY_AT)).unwrap();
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
            .read(Century::Register(CENTURY_AT))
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
        let read = Fake::new()
            .set(at, byte)
            .read(Century::Register(CENTURY_AT));
        assert_eq!(read, Err(Error::BadBcd(byte)), "register {at:#x}");
    }
}

#[test]
fn fields_out_of_range_are_refused() {
    let century = Century::Register(CENTURY_AT);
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
    let century = Century::Register(CENTURY_AT);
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
        twelve
            .set(reg::HOURS, 0x00)
            .read(Century::Register(CENTURY_AT)),
        Err(Error::BadHour(0))
    );
    let twelve = Fake::new().set(reg::STATUS_B, 0);
    assert_eq!(
        twelve
            .set(reg::HOURS, PM)
            .read(Century::Register(CENTURY_AT)),
        Err(Error::BadHour(0))
    );
    let twelve = Fake::new().set(reg::STATUS_B, 0);
    assert_eq!(
        twelve
            .set(reg::HOURS, 0x13)
            .read(Century::Register(CENTURY_AT)),
        Err(Error::BadHour(13))
    );
    // A PM bit on a 24-hour clock is no hour either.
    let mut day = Fake::new().set(reg::HOURS, PM | 0x01);
    assert_eq!(
        day.read(Century::Register(CENTURY_AT)),
        Err(Error::BadHour(81))
    );
}

#[test]
fn a_century_register_out_of_range_is_refused() {
    for (byte, error) in [
        (0x18, Error::BadCentury(0x18)),
        (0x22, Error::BadCentury(0x22)),
        (0x00, Error::BadCentury(0x00)),
        (0xFF, Error::BadBcd(0xFF)),
    ] {
        let read = Fake::new()
            .set(CENTURY_AT, byte)
            .read(Century::Register(CENTURY_AT));
        assert_eq!(read, Err(error));
    }
    // 19 is a century, but 1926 is before the epoch.
    let read = Fake::new()
        .set(CENTURY_AT, 0x19)
        .read(Century::Register(CENTURY_AT));
    assert_eq!(read, Err(Error::BeforeEpoch(1926)));
}

#[test]
fn a_century_index_that_is_not_cmos_ram_is_refused_or_left_for_the_window() {
    for at in [0x00, 0x05, reg::STATUS_B, 0x0D, 0x80, 0xFF] {
        assert_eq!(
            Fake::new().read(Century::Register(at)),
            Err(Error::BadCenturyIndex(at))
        );
        assert_eq!(Century::from_fadt(Some(at), 2000), Century::Window(2000));
    }
    assert_eq!(Century::from_fadt(None, 2000), Century::Window(2000));
    assert_eq!(
        Century::from_fadt(Some(0x32), 2000),
        Century::Register(0x32)
    );
    assert_eq!(
        Century::from_fadt(Some(0x0E), 2000),
        Century::Register(0x0E)
    );
    assert_eq!(
        Century::from_fadt(Some(0x7F), 2000),
        Century::Register(0x7F)
    );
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
fn uip_stuck_high_is_named_after_bounded_polls() {
    let mut fake = Fake::new();
    fake.stuck = true;
    assert_eq!(
        fake.read(Century::Register(CENTURY_AT)),
        Err(Error::UpdateStuck)
    );
    assert_eq!(fake.waited_us, u64::from(UIP_POLLS * POLL_US));
}

#[test]
fn an_update_in_progress_is_waited_out() {
    let mut fake = Fake::new();
    fake.uip = 30;
    assert!(fake.read(Century::Register(CENTURY_AT)).is_ok());
    assert_eq!(fake.waited_us, 30 * u64::from(POLL_US));
}

#[test]
fn reads_that_do_not_agree_are_read_again_a_bounded_number_of_times() {
    // The second ticks over between the first two reads: the third agrees
    // with the second.
    let mut fake = Fake::new();
    fake.ticks = std::vec![(reg::SECONDS, 0x05), (reg::SECONDS, 0x06)];
    let reading = fake.read(Century::Register(CENTURY_AT)).unwrap();
    assert_eq!(reading.time.second, 6);
    // A clock that reads differently every time is named.
    let mut fake = Fake::new();
    fake.ticks = (0..2 * MAX_READS as u8)
        .map(|s| (reg::SECONDS, s))
        .collect();
    assert_eq!(
        fake.read(Century::Register(CENTURY_AT)),
        Err(Error::Unsettled)
    );
}

#[test]
fn a_date_before_1970_is_refused() {
    let read = Fake::new()
        .set(reg::YEAR, 0x69)
        .set(CENTURY_AT, 0x19)
        .read(Century::Register(CENTURY_AT));
    assert_eq!(read, Err(Error::BeforeEpoch(1969)));
    let epoch = Fake::new()
        .set(reg::YEAR, 0x70)
        .set(CENTURY_AT, 0x19)
        .set(reg::MONTH, 0x01)
        .set(reg::DAY, 0x01)
        .set(reg::HOURS, 0)
        .set(reg::MINUTES, 0)
        .set(reg::SECONDS, 0)
        .read(Century::Register(CENTURY_AT));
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
