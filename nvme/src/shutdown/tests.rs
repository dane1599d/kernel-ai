//! The shutdown over fake registers: a controller that finishes, one that
//! never does, one that goes fatal, and one already done.

use super::*;
use std::cell::Cell;
use std::rc::Rc;
use std::vec::Vec;

const ENABLED: u32 = 0x0046_0001;

/// A controller's CC and CSTS. A normal shutdown asked for completes after
/// `normal_us` (never when None); an abrupt one after `abrupt_us`. CFS comes
/// up `fatal_us` into a shutdown. Each pause is 100 us.
struct Fake {
    /// Shared, so a FLUSH can change it, as a timeout's disable does.
    cc: Rc<Cell<u32>>,
    /// Bits ORed into every CSTS read, shared so a FLUSH can raise CFS.
    raised: Rc<Cell<u32>>,
    csts: u32,
    now: u64,
    asked: Option<(u32, u64)>,
    normal_us: Option<u64>,
    abrupt_us: Option<u64>,
    fatal_us: Option<u64>,
    /// Every access, in order: (`'r'` or `'w'`, offset, value).
    log: Vec<(char, usize, u32)>,
    polls: u32,
}

impl Fake {
    fn new() -> Self {
        Fake {
            cc: Rc::new(Cell::new(ENABLED)),
            raised: Rc::new(Cell::new(0)),
            csts: regs::CSTS_READY,
            now: 0,
            asked: None,
            normal_us: Some(3_000),
            abrupt_us: Some(1_000),
            fatal_us: None,
            log: Vec::new(),
            polls: 0,
        }
    }

    fn writes(&self) -> Vec<u32> {
        self.log
            .iter()
            .filter(|(kind, offset, _)| *kind == 'w' && *offset == regs::CC)
            .map(|access| access.2)
            .collect()
    }
}

impl Registers for Fake {
    fn read32(&mut self, offset: usize) -> u32 {
        let value = match offset {
            regs::CC => self.cc.get(),
            regs::CSTS => {
                self.polls += 1;
                if let Some((shn, at)) = self.asked {
                    let since = self.now - at;
                    let done = match shn {
                        regs::CC_SHN_NORMAL => self.normal_us,
                        _ => self.abrupt_us,
                    };
                    if done.is_some_and(|after| since >= after) {
                        self.csts = (self.csts & !regs::CSTS_SHST_MASK) | regs::CSTS_SHST_COMPLETE;
                    } else {
                        self.csts = (self.csts & !regs::CSTS_SHST_MASK) | regs::CSTS_SHST_OCCURRING;
                    }
                    if self.fatal_us.is_some_and(|after| since >= after) {
                        self.csts |= regs::CSTS_FATAL;
                    }
                }
                self.csts | self.raised.get()
            }
            _ => 0,
        };
        self.log.push(('r', offset, value));
        value
    }

    fn write32(&mut self, offset: usize, value: u32) {
        self.log.push(('w', offset, value));
        if offset == regs::CC {
            self.cc.set(value);
            self.asked = Some((value & regs::CC_SHN_MASK, self.now));
        }
    }

    fn now_us(&mut self) -> u64 {
        self.now
    }

    fn pause(&mut self) {
        self.now += 100;
    }
}

type Flushed = Option<fn() -> Result<(), &'static str>>;

fn no_flush() -> Flushed {
    None
}

#[test]
fn a_normal_shutdown_keeps_cc_s_other_bits_and_completes() {
    let mut fake = Fake::new();
    let report = shut_down(&mut fake, 0, u64::MAX, no_flush());
    assert_eq!(report.outcome, Outcome::Normal { waited_us: 3_000 });
    assert_eq!(report.flush, Flush::NotNeeded);
    assert!(report.clean());
    assert_eq!(fake.writes(), [ENABLED | regs::CC_SHN_NORMAL]);
    assert_eq!(std::format!("{report}"), "shut down normally in 3 ms");
}

#[test]
fn flush_goes_first_then_the_shutdown() {
    let mut fake = Fake::new();
    let mut order = Vec::new();
    let report = {
        let order = &mut order;
        let flush = Some(move || -> Result<(), &'static str> {
            order.push("flush");
            Ok(())
        });
        shut_down(&mut fake, 0, u64::MAX, flush)
    };
    assert_eq!(order, ["flush"]);
    assert_eq!(report.flush, Flush::Done);
    // CC and CSTS read, the flush, CC and CSTS read again, CC read, and only
    // then CC written.
    let first_write = fake.log.iter().position(|a| a.0 == 'w').unwrap();
    assert_eq!(first_write, 5);
    assert_eq!(
        std::format!("{report}"),
        "flushed; shut down normally in 3 ms"
    );
}

#[test]
fn a_flush_that_fails_is_reported_and_the_shutdown_goes_ahead() {
    let mut fake = Fake::new();
    let report = shut_down(
        &mut fake,
        0,
        u64::MAX,
        Some(|| Err("nvme: a command failed")),
    );
    assert_eq!(report.flush, Flush::Failed("nvme: a command failed"));
    assert_eq!(report.outcome, Outcome::Normal { waited_us: 3_000 });
    assert!(!report.clean());
    assert_eq!(fake.writes(), [ENABLED | regs::CC_SHN_NORMAL]);
    assert_eq!(
        std::format!("{report}"),
        "FLUSH failed (nvme: a command failed), shutting down anyway; shut down normally in 3 ms"
    );
}

#[test]
fn shst_never_completing_ends_in_an_abrupt_shutdown_in_bounded_time() {
    for (abrupt, completed) in [(Some(1_000), true), (None, false)] {
        let mut fake = Fake::new();
        fake.normal_us = None;
        fake.abrupt_us = abrupt;
        let report = shut_down(&mut fake, 0, u64::MAX, no_flush());
        let Outcome::Abrupt {
            waited_us,
            fatal: false,
            completed: done,
        } = report.outcome
        else {
            panic!("{report:?}");
        };
        assert_eq!(waited_us, DEFAULT_WAIT_US);
        assert_eq!(done, completed);
        assert_eq!(
            fake.writes(),
            [ENABLED | regs::CC_SHN_NORMAL, ENABLED | regs::CC_SHN_ABRUPT]
        );
        let most = DEFAULT_WAIT_US + ABRUPT_WAIT_US;
        assert!(fake.now <= most + 200, "waited {} us", fake.now);
        assert!(std::format!("{report}").starts_with("no shutdown after 10000 ms; abrupt"));
    }
}

#[test]
fn cfs_during_the_shutdown_ends_it_abruptly() {
    let mut fake = Fake::new();
    fake.normal_us = None;
    fake.fatal_us = Some(500);
    let report = shut_down(&mut fake, 0, u64::MAX, no_flush());
    assert_eq!(
        report.outcome,
        Outcome::Abrupt {
            waited_us: 500,
            fatal: true,
            completed: false
        }
    );
    assert!(fake.now < ABRUPT_WAIT_US + 1_000, "CFS ends each wait");
    assert_eq!(
        std::format!("{report}"),
        "fatal status during the shutdown; abrupt shutdown did not complete either"
    );
}

#[test]
fn rtd3e_huge_or_0_or_tiny_bounds_the_wait() {
    assert_eq!(normal_wait_us(0), DEFAULT_WAIT_US);
    assert_eq!(normal_wait_us(u32::MAX), MAX_WAIT_US);
    assert_eq!(normal_wait_us(1), MIN_WAIT_US);
    assert_eq!(MIN_WAIT_US, 5_000_000);
    assert_eq!(
        normal_wait_us(2_000_000),
        5_000_000,
        "twice 2 s is under the floor"
    );
    assert_eq!(normal_wait_us(8_000_000), 16_000_000, "twice RTD3E");
    assert_eq!(normal_wait_us(40_000_000), MAX_WAIT_US, "capped");
    // A controller that says 71 minutes and never finishes is waited on for
    // the cap, then shut down abruptly.
    let mut fake = Fake::new();
    fake.normal_us = None;
    let report = shut_down(&mut fake, u32::MAX, u64::MAX, no_flush());
    assert!(matches!(
        report.outcome,
        Outcome::Abrupt {
            waited_us: MAX_WAIT_US,
            ..
        }
    ));
    assert!(fake.now <= MAX_WAIT_US + ABRUPT_WAIT_US + 200);
    // One that says 2 s finishes in 3 ms all the same.
    let mut fake = Fake::new();
    let report = shut_down(&mut fake, 2_000_000, u64::MAX, no_flush());
    assert_eq!(report.outcome, Outcome::Normal { waited_us: 3_000 });
}

#[test]
fn a_controller_already_shut_down_or_disabled_or_fatal_is_left_alone() {
    let mut done = Fake::new();
    done.csts |= regs::CSTS_SHST_COMPLETE;
    let mut flushed = false;
    let report = shut_down(
        &mut done,
        0,
        u64::MAX,
        Some(|| -> Result<(), &str> {
            flushed = true;
            Ok(())
        }),
    );
    assert_eq!(report.outcome, Outcome::AlreadyShutDown);
    assert!(!flushed, "nothing is asked of it");
    assert!(done.writes().is_empty());
    assert_eq!(std::format!("{report}"), "already shut down; left alone");
    let mut off = Fake::new();
    off.cc.set(0);
    assert_eq!(
        shut_down(&mut off, 0, u64::MAX, no_flush()).outcome,
        Outcome::NotEnabled
    );
    assert!(off.writes().is_empty());
    let mut fatal = Fake::new();
    fatal.csts |= regs::CSTS_FATAL;
    assert_eq!(
        shut_down(&mut fatal, 0, u64::MAX, no_flush()).outcome,
        Outcome::FatalBefore
    );
    assert!(fatal.writes().is_empty());
}

#[test]
fn nothing_is_touched_once_the_report_is_made() {
    // The report is made at the last access: the fake's log ends with the
    // poll that saw SHST complete.
    let mut fake = Fake::new();
    shut_down(&mut fake, 0, u64::MAX, no_flush());
    let last = *fake.log.last().unwrap();
    assert_eq!((last.0, last.1), ('r', regs::CSTS));
    assert_eq!(last.2 & regs::CSTS_SHST_MASK, regs::CSTS_SHST_COMPLETE);
}

#[test]
fn shn_bits_already_set_are_replaced_not_ored() {
    let mut fake = Fake::new();
    fake.cc.set(ENABLED | regs::CC_SHN_ABRUPT);
    let report = shut_down(&mut fake, 0, u64::MAX, no_flush());
    assert_eq!(report.outcome, Outcome::Normal { waited_us: 3_000 });
    assert_eq!(fake.writes(), [ENABLED | regs::CC_SHN_NORMAL]);
    let mut fake = Fake::new();
    fake.cc.set(ENABLED | regs::CC_SHN_MASK);
    fake.normal_us = None;
    shut_down(&mut fake, 0, u64::MAX, no_flush());
    assert_eq!(
        fake.writes(),
        [ENABLED | regs::CC_SHN_NORMAL, ENABLED | regs::CC_SHN_ABRUPT]
    );
}

#[test]
fn a_flush_that_disables_the_controller_leaves_it_disabled() {
    // A FLUSH that timed out: the host cleared CC.EN to stop it. Nothing is
    // written after, so EN stays clear.
    let mut fake = Fake::new();
    let cc = fake.cc.clone();
    let report = shut_down(
        &mut fake,
        0,
        u64::MAX,
        Some(move || {
            cc.set(cc.get() & !regs::CC_ENABLE);
            Err("nvme: a command timed out")
        }),
    );
    assert_eq!(report.flush, Flush::Failed("nvme: a command timed out"));
    assert_eq!(report.outcome, Outcome::NotEnabled);
    assert_eq!(
        std::format!("{report}"),
        "FLUSH failed (nvme: a command timed out); not enabled, so not shut down",
        "no shutdown followed, so none is claimed"
    );
    assert!(fake.writes().is_empty(), "EN is not set again");
    assert_eq!(fake.cc.get() & regs::CC_ENABLE, 0);
}

#[test]
fn cfs_during_the_flush_leaves_the_controller_alone() {
    let mut fake = Fake::new();
    let raised = fake.raised.clone();
    let report = shut_down(
        &mut fake,
        0,
        u64::MAX,
        Some(move || -> Result<(), &str> {
            raised.set(regs::CSTS_FATAL);
            Ok(())
        }),
    );
    assert_eq!(
        (report.flush, report.outcome),
        (Flush::Done, Outcome::FatalBefore)
    );
    assert!(fake.writes().is_empty());
    // Fatal before anything: no FLUSH either.
    let mut fake = Fake::new();
    fake.csts |= regs::CSTS_FATAL;
    let report = shut_down(
        &mut fake,
        0,
        u64::MAX,
        Some(|| -> Result<(), &str> { Ok(()) }),
    );
    assert_eq!(report.outcome, Outcome::FatalBefore);
    assert_eq!(
        report.flush,
        Flush::NotNeeded,
        "a fatal controller gets no FLUSH"
    );
}

#[test]
fn complete_and_cfs_read_together_count_as_complete() {
    let mut fake = Fake::new();
    fake.fatal_us = Some(3_000);
    let report = shut_down(&mut fake, 0, u64::MAX, no_flush());
    assert_eq!(report.outcome, Outcome::Normal { waited_us: 3_000 });
    let last = fake.log.last().unwrap().2;
    assert_eq!(last & regs::CSTS_SHST_MASK, regs::CSTS_SHST_COMPLETE);
    assert_ne!(last & regs::CSTS_FATAL, 0, "CFS was read with it");
}

#[test]
fn the_caller_s_deadline_cuts_each_wait_to_the_time_left_but_the_floor() {
    // 1 s left: the normal wait is cut to it, the abrupt one to the floor.
    let mut fake = Fake::new();
    fake.normal_us = None;
    fake.abrupt_us = None;
    let report = shut_down(&mut fake, 0, 1_000_000, no_flush());
    let Outcome::Abrupt { waited_us, .. } = report.outcome else {
        panic!("{report:?}");
    };
    assert_eq!(waited_us, 1_000_000);
    assert!(
        fake.now <= 1_000_000 + FLOOR_WAIT_US + 200,
        "waited {}",
        fake.now
    );
    // A deadline already past: each wait is the floor.
    let mut fake = Fake::new();
    fake.now = 50_000_000;
    fake.normal_us = None;
    fake.abrupt_us = None;
    shut_down(&mut fake, 0, 10, no_flush());
    assert!(fake.now - 50_000_000 <= 2 * FLOOR_WAIT_US + 200);
    // Time enough: a controller that finishes in 3 ms is not hurried.
    let mut fake = Fake::new();
    let report = shut_down(&mut fake, 0, 4_000, no_flush());
    assert_eq!(report.outcome, Outcome::Normal { waited_us: 3_000 });
}
