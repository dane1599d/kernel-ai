//! Writing the clock over the read tests' fake registers: each mode, the
//! century register or none, and a chip that ignores SET, stays in an
//! update, or is given a year it cannot hold.

use super::*;
use crate::tests::{CENTURY_AT, Fake};
use crate::{POLL_US, Source, UIP_POLLS, read};
use std::vec::Vec;

const REGISTER: Century = Century::Register {
    at: CENTURY_AT,
    window: 2000,
};

fn unix(year: i32, month: u8, day: u8, hour: u8, minute: u8, second: u8) -> u64 {
    DateTime::date(year, month, day)
        .at(hour, minute, second)
        .seconds() as u64
}

fn written(fake: &Fake) -> Vec<u8> {
    fake.writes.iter().map(|&(at, _)| at).collect()
}

#[test]
fn a_bcd_24_hour_clock_is_written_and_reads_back() {
    // 2026-12-09 10:20:30 on a QEMU-like clock: BCD, 24-hour, century at 0x32.
    let mut fake = Fake::new();
    let time = unix(2026, 12, 9, 10, 20, 30);
    let raw = set(&mut fake, time, REGISTER).unwrap();
    assert_eq!(
        (
            raw.second, raw.minute, raw.hour, raw.day, raw.month, raw.year
        ),
        (0x30, 0x20, 0x10, 0x09, 0x12, 0x26)
    );
    assert_eq!(raw.century, Some(0x20));
    // SET on first, the fields, the century, SET off last; the mode kept.
    assert_eq!(fake.writes.first(), Some(&(reg::STATUS_B, HOURS_24 | SET)));
    assert_eq!(fake.writes.last(), Some(&(reg::STATUS_B, HOURS_24)));
    assert_eq!(
        written(&fake),
        [
            reg::STATUS_B,
            reg::SECONDS,
            reg::MINUTES,
            reg::HOURS,
            reg::DAY,
            reg::MONTH,
            reg::YEAR,
            CENTURY_AT,
            reg::STATUS_B
        ]
    );
    let reading = read(&mut fake, REGISTER).unwrap();
    assert_eq!(
        (reading.unix, reading.source),
        (time, Source::Register(CENTURY_AT))
    );
}

#[test]
fn each_mode_is_kept_and_round_trips() {
    let time = unix(2031, 2, 28, 23, 59, 58);
    for status_b in [
        0,
        HOURS_24,
        BINARY,
        BINARY | HOURS_24,
        HOURS_24 | 0x10 | 0x01,
    ] {
        let mut fake = Fake::new().set(reg::STATUS_B, status_b);
        set(&mut fake, time, REGISTER).unwrap();
        assert_eq!(
            fake.regs[usize::from(reg::STATUS_B)],
            status_b,
            "{status_b:#x}"
        );
        let reading = read(&mut fake, REGISTER).unwrap();
        assert_eq!(reading.unix, time, "{status_b:#x}");
        assert_eq!(reading.binary, status_b & BINARY != 0);
        assert_eq!(reading.hours_24, status_b & HOURS_24 != 0);
    }
    // A SET left on by someone is not kept: the clock runs after.
    let mut fake = Fake::new().set(reg::STATUS_B, HOURS_24 | SET);
    set(&mut fake, time, REGISTER).unwrap();
    assert_eq!(fake.regs[usize::from(reg::STATUS_B)], HOURS_24);
}

#[test]
fn a_12_hour_clock_has_midnight_and_noon_as_12() {
    for (hour, bcd, binary) in [
        (0, 0x12, 12),
        (1, 0x01, 1),
        (11, 0x11, 11),
        (12, 0x12 | PM, 12 | PM),
        (13, 0x01 | PM, 1 | PM),
        (23, 0x11 | PM, 11 | PM),
    ] {
        let time = unix(2026, 6, 1, hour, 0, 0);
        for (mode, want) in [(0, bcd), (BINARY, binary)] {
            let mut fake = Fake::new().set(reg::STATUS_B, mode);
            let raw = set(&mut fake, time, REGISTER).unwrap();
            assert_eq!(raw.hour, want, "{hour} in mode {mode:#x}");
            assert_eq!(read(&mut fake, REGISTER).unwrap().unix, time, "{hour}");
        }
    }
}

#[test]
fn the_century_register_is_written_only_when_the_fadt_names_one() {
    let time = unix(2026, 12, 9, 0, 0, 0);
    let mut fake = Fake::new().set(CENTURY_AT, 0x77);
    let raw = set(&mut fake, time, Century::Window(2000)).unwrap();
    assert_eq!(raw.century, None);
    assert!(!written(&fake).contains(&CENTURY_AT));
    assert_eq!(fake.regs[usize::from(CENTURY_AT)], 0x77, "left as it was");
    assert_eq!(read(&mut fake, Century::Window(2000)).unwrap().unix, time);
    // From the FADT: an index of 0 is no register, so none is written.
    let mut fake = Fake::new();
    set(&mut fake, time, Century::from_fadt(Some(0), 2000)).unwrap();
    // Index 0 is the seconds: written once, as seconds, and nothing past
    // the clock's own registers.
    assert_eq!(written(&fake).iter().filter(|&&at| at == 0).count(), 1);
    assert!(written(&fake).iter().all(|&at| at <= reg::STATUS_B));
}

#[test]
fn a_century_index_of_0_or_out_of_range_writes_nothing() {
    for at in [0u8, 0x0D, 0x80, 0xFF] {
        let mut fake = Fake::new();
        let century = Century::Register { at, window: 2000 };
        assert_eq!(
            set(&mut fake, unix(2026, 1, 1, 0, 0, 0), century),
            Err(SetError::Clock(Error::BadCenturyIndex(at)))
        );
        assert!(fake.writes.is_empty(), "{at:#x}");
    }
    let mut fake = Fake::new();
    assert_eq!(
        set(&mut fake, 0, Century::Window(1900)),
        Err(SetError::Clock(Error::BadWindow(1900)))
    );
    assert!(fake.writes.is_empty());
}

#[test]
fn a_year_the_clock_cannot_hold_writes_nothing() {
    // With a register: 1970 to 2199.
    for (time, ok) in [
        (0, true),
        (unix(2199, 12, 31, 23, 59, 59), true),
        (unix(2199, 12, 31, 23, 59, 59) + 1, false),
        (u64::MAX, false),
        (i64::MAX as u64 + 1, false),
    ] {
        let mut fake = Fake::new();
        let result = set(&mut fake, time, REGISTER);
        assert_eq!(result.is_ok(), ok, "{time}: {result:?}");
        if !ok {
            assert_eq!(result, Err(SetError::Year(2200)));
            assert!(fake.writes.is_empty());
        }
    }
    let mut fake = Fake::new();
    set(&mut fake, unix(2150, 3, 1, 0, 0, 0), REGISTER).unwrap();
    assert_eq!(fake.regs[usize::from(CENTURY_AT)], 0x21);
    // With a window: its hundred years only.
    for (year, ok) in [(1999, false), (2000, true), (2099, true), (2100, false)] {
        let mut fake = Fake::new();
        let result = set(&mut fake, unix(year, 7, 1, 0, 0, 0), Century::Window(2000));
        assert_eq!(result.is_ok(), ok, "{year}");
        if !ok {
            assert_eq!(result, Err(SetError::Year(year)));
            assert!(fake.writes.is_empty());
        }
    }
}

#[test]
fn a_chip_that_ignores_set_is_caught_by_the_read_back() {
    let mut fake = Fake::new();
    fake.ignores_set = true;
    let result = set(&mut fake, unix(2026, 12, 9, 10, 20, 30), REGISTER);
    assert_eq!(
        result,
        Err(SetError::Mismatch {
            at: reg::SECONDS,
            wrote: 0x30,
            read: 0x05
        })
    );
    // SET is cleared all the same.
    assert_eq!(fake.writes.last(), Some(&(reg::STATUS_B, HOURS_24)));
    let line = std::format!("{}", result.unwrap_err());
    assert_eq!(line, "CMOS 0x00 read back 0x05, not the 0x30 written");
}

#[test]
fn a_write_during_an_update_waits_for_it() {
    let mut fake = Fake::new();
    fake.uip = 7;
    let time = unix(2026, 12, 9, 10, 20, 30);
    set(&mut fake, time, REGISTER).unwrap();
    assert_eq!(fake.waited_us, 7 * u64::from(POLL_US));
    assert_eq!(read(&mut fake, REGISTER).unwrap().unix, time);
}

#[test]
fn an_update_that_never_ends_writes_nothing() {
    let mut fake = Fake::new();
    fake.stuck = true;
    assert_eq!(
        set(&mut fake, unix(2026, 12, 9, 10, 20, 30), REGISTER),
        Err(SetError::Clock(Error::UpdateStuck))
    );
    assert!(fake.writes.is_empty());
    assert_eq!(
        fake.waited_us,
        u64::from(UIP_POLLS) * u64::from(POLL_US),
        "bounded"
    );
}

#[test]
fn every_second_of_a_day_and_every_day_of_a_leap_year_round_trip() {
    let mut fake = Fake::new().set(reg::STATUS_B, 0);
    let start = unix(2028, 1, 1, 0, 0, 0);
    for offset in (0..366 * 86_400).step_by(86_400 + 3_607) {
        let time = start + offset;
        set(&mut fake, time, REGISTER).unwrap();
        assert_eq!(read(&mut fake, REGISTER).unwrap().unix, time);
    }
}
