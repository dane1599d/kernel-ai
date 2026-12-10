//! The SMART/Health page and the asynchronous events over a fake controller:
//! a drive that is well, one that warns, pages that are short or say odd
//! things, events of every type, a storm and its end, and failures.

use super::*;
use std::vec;
use std::vec::Vec;

/// A controller's admin queue as the events see it: Asynchronous Event
/// Requests held until an event completes one, and log pages served from
/// `pages`, each read recorded.
struct Fake {
    smart: Vec<u8>,
    /// Bytes of each page served: the whole page when None.
    served: Option<usize>,
    log_fails: bool,
    /// Reads of these log pages fail, as every read does with `log_fails`.
    fail_lids: Vec<u8>,
    aer_fails: bool,
    /// Requests the controller holds.
    held: u32,
    /// Every log read: (LID, NSID, bytes).
    reads: Vec<(u8, u32, usize)>,
    page: Vec<u8>,
}

impl Fake {
    fn new() -> Self {
        Fake {
            smart: well(),
            served: None,
            log_fails: false,
            fail_lids: Vec::new(),
            aer_fails: false,
            held: 0,
            reads: Vec::new(),
            page: Vec::new(),
        }
    }

    /// Completes one held request with event `dword0`: the completion and
    /// its dword 0, as the driver reads them.
    fn event(&mut self, dword0: u32) -> (Completion, u32) {
        assert!(self.held > 0, "no request held");
        self.held -= 1;
        (Completion::parse([dword0, 0, 0, 1 << 16]), dword0)
    }
}

impl Admin for Fake {
    type Error = &'static str;

    fn log_page(&mut self, lid: u8, nsid: u32, bytes: usize) -> Result<&[u8], &'static str> {
        self.reads.push((lid, nsid, bytes));
        if self.log_fails || self.fail_lids.contains(&lid) {
            return Err("get log page failed");
        }
        self.page = match lid {
            SMART_LOG => self.smart.clone(),
            _ => vec![0; bytes],
        };
        let served = self.served.unwrap_or(bytes).min(self.page.len());
        Ok(&self.page[..served])
    }

    fn async_event_request(&mut self) -> Result<(), &'static str> {
        if self.aer_fails {
            return Err("the admin queue is full");
        }
        self.held += 1;
        Ok(())
    }
}

/// A well drive's page: no warning, 308 K (35 C), 100% spare warning below
/// 10%, 3% used, 2 unsafe shutdowns, 41 power cycles, 1234 hours.
fn well() -> Vec<u8> {
    let mut page = vec![0u8; SMART_BYTES];
    page[1..3].copy_from_slice(&308u16.to_le_bytes());
    page[3] = 100;
    page[4] = 10;
    page[5] = 3;
    page[112] = 41;
    page[128..130].copy_from_slice(&1234u16.to_le_bytes());
    page[144] = 2;
    page
}

fn parse(page: &[u8]) -> Result<Health, LogError<()>> {
    Health::parse(page)
}

#[test]
fn a_well_drive_reads_as_one_line() {
    let health = read(&mut Fake::new()).unwrap();
    assert!(!health.critical.any());
    assert_eq!((health.kelvin, health.celsius()), (Some(308), Some(35)));
    assert_eq!((health.available_spare, health.spare_threshold), (100, 10));
    assert_eq!(health.percentage_used, 3);
    assert_eq!((health.unsafe_shutdowns, health.media_errors), (2, 0));
    assert_eq!((health.power_cycles, health.power_on_hours), (41, 1234));
    assert_eq!(
        std::format!("{health}"),
        "critical warning none, 35 C, spare 100% (warns below 10%), 3% used, \
         0 media errors, 2 unsafe shutdowns"
    );
}

#[test]
fn the_smart_page_is_read_for_the_whole_controller_with_rae_clear() {
    let mut fake = Fake::new();
    read(&mut fake).unwrap();
    assert_eq!(fake.reads, [(SMART_LOG, u32::MAX, SMART_BYTES)]);
    let command = crate::Command::get_log_page(1, SMART_LOG, ALL_NAMESPACES, 512, 0, 0);
    assert_eq!(command.dwords[10] & (1 << 15), 0, "RAE clear");
}

#[test]
fn each_critical_warning_bit_is_named() {
    let mut page = well();
    for (bit, name) in [
        (Critical::SPARE, "spare low"),
        (Critical::TEMPERATURE, "temperature"),
        (Critical::RELIABILITY, "reliability degraded"),
        (Critical::READ_ONLY, "read-only"),
        (Critical::VOLATILE_BACKUP, "volatile backup failed"),
        (Critical::PMR_READ_ONLY, "PMR read-only or unreliable"),
    ] {
        page[0] = bit;
        let health = parse(&page).unwrap();
        assert!(health.critical.has(bit) && health.critical.any());
        assert_eq!(std::format!("{}", health.critical), name);
    }
    page[0] = 0xFF;
    let all = std::format!("{}", parse(&page).unwrap().critical);
    assert_eq!(
        all,
        "spare low, temperature, reliability degraded, read-only, \
         volatile backup failed, PMR read-only or unreliable, bits 0xc0"
    );
    // Bit 5 has a name now; the reserved bits past it are shown as they are.
    page[0] = 0x40;
    assert_eq!(
        std::format!("{}", parse(&page).unwrap().critical),
        "bits 0x40"
    );
}

#[test]
fn big_counters_are_read_whole() {
    let mut page = well();
    page[144..160].copy_from_slice(&u128::MAX.to_le_bytes());
    page[160..176].copy_from_slice(&(1u128 << 100).to_le_bytes());
    let health = parse(&page).unwrap();
    assert_eq!(health.unsafe_shutdowns, u128::MAX);
    assert_eq!(health.media_errors, 1 << 100);
}

#[test]
fn a_page_shorter_than_asked_is_refused() {
    for len in [0, 1, 5, 160, SMART_BYTES - 1] {
        assert_eq!(parse(&well()[..len]), Err(LogError::Short(len)), "{len}");
    }
    let mut fake = Fake::new();
    fake.served = Some(100);
    assert_eq!(read(&mut fake), Err(LogError::Short(100)));
    // Longer is fine: only the fields are read.
    let mut long = well();
    long.extend([0xFF; 64]);
    assert!(parse(&long).is_ok());
}

#[test]
fn a_temperature_of_0_or_ffff_is_no_reading() {
    let mut page = well();
    for (raw, kelvin) in [
        (0u16, None),
        (0xFFFF, None),
        (1, Some(1)),
        (0xFFFE, Some(0xFFFE)),
    ] {
        page[1..3].copy_from_slice(&raw.to_le_bytes());
        assert_eq!(parse(&page).unwrap().kelvin, kelvin, "{raw:#x}");
    }
    page[1..3].copy_from_slice(&0u16.to_le_bytes());
    let line = std::format!("{}", parse(&page).unwrap());
    assert!(line.contains("no temperature"), "{line}");
    // Below freezing, and far above anything real: kept as given.
    page[1..3].copy_from_slice(&263u16.to_le_bytes());
    assert_eq!(parse(&page).unwrap().celsius(), Some(-10));
    page[1..3].copy_from_slice(&0xFFFEu16.to_le_bytes());
    assert_eq!(parse(&page).unwrap().celsius(), Some(65261));
}

#[test]
fn percentage_used_past_100_is_kept_and_shown_as_100_plus() {
    let mut page = well();
    for (used, shown) in [
        (100u8, "100% used"),
        (101, "100+% used"),
        (255, "100+% used"),
    ] {
        page[5] = used;
        let health = parse(&page).unwrap();
        assert_eq!(health.percentage_used, used, "kept");
        let line = std::format!("{health}");
        assert!(line.contains(shown), "{line}");
    }
}

#[test]
fn a_get_log_page_that_fails_is_reported() {
    let mut fake = Fake::new();
    fake.log_fails = true;
    assert_eq!(
        read(&mut fake),
        Err(LogError::Failed("get log page failed"))
    );
}

#[test]
fn requests_are_kept_outstanding_up_to_aerl_plus_one() {
    for (aerl, limit) in [(0u8, 1u8), (2, 3), (3, 4), (4, 4), (255, MAX_OUTSTANDING)] {
        let mut fake = Fake::new();
        let mut events = Events::new(aerl);
        assert_eq!(events.limit(), limit, "{aerl}");
        assert_eq!(events.arm(&mut fake), Ok(limit));
        assert_eq!((events.outstanding(), fake.held), (limit, u32::from(limit)));
        assert_eq!(events.arm(&mut fake), Ok(0), "already full");
    }
}

#[test]
fn a_health_event_reads_the_smart_page_and_re_arms() {
    let mut fake = Fake::new();
    fake.smart[0] = Critical::TEMPERATURE;
    let mut events = Events::new(3);
    events.arm(&mut fake).unwrap();
    // Type 1 (SMART/Health), information 1 (temperature), log page 02h.
    let (completion, dword0) = fake.event(0x0002_0101);
    let handled = events.completed(&mut fake, &completion, dword0, 0);
    let event = handled.event.unwrap();
    assert_eq!(
        (event.kind, event.info, event.log),
        (Kind::Health, 1, SMART_LOG)
    );
    let health = handled.health.unwrap().unwrap();
    assert!(health.critical.has(Critical::TEMPERATURE));
    assert_eq!(
        fake.reads,
        [(SMART_LOG, u32::MAX, SMART_BYTES)],
        "read to clear"
    );
    assert!(handled.rearmed && !handled.storm);
    assert_eq!(
        (events.outstanding(), fake.held),
        (4, 4),
        "back to the limit"
    );
}

#[test]
fn each_known_type_reads_its_log_page_to_clear_it() {
    for (dword0, kind, read) in [
        (0x0001_0000u32, Kind::Error, (0x01, 64)),
        (0x0004_0002, Kind::Notice, (0x04, 4096)),
        (0x0003_0102, Kind::Notice, (0x03, SMART_BYTES)),
        (0x00C0_0006, Kind::CommandSet, (0xC0, SMART_BYTES)),
        (0x00D0_0007, Kind::Vendor, (0xD0, SMART_BYTES)),
    ] {
        let mut fake = Fake::new();
        let mut events = Events::new(0);
        events.arm(&mut fake).unwrap();
        let (completion, dword0) = fake.event(dword0);
        let handled = events.completed(&mut fake, &completion, dword0, 0);
        assert_eq!(handled.event.unwrap().kind, kind);
        assert_eq!(fake.reads, [(read.0, u32::MAX, read.1)], "{kind:?}");
        assert!(handled.health.is_none(), "only the SMART page is parsed");
        assert!(handled.rearmed);
    }
}

#[test]
fn an_event_of_an_unknown_type_reads_the_log_it_names_and_is_re_armed() {
    for kind in [3u32, 4, 5] {
        for (log, read) in [
            (0x02u32, Some((SMART_LOG, u32::MAX, SMART_BYTES))),
            (0x20, Some((0x20, u32::MAX, SMART_BYTES))),
            (0x00, None),
        ] {
            let mut fake = Fake::new();
            fake.smart[0] = Critical::RELIABILITY;
            let mut events = Events::new(0);
            events.arm(&mut fake).unwrap();
            let (completion, dword0) = fake.event((log << 16) | kind);
            let handled = events.completed(&mut fake, &completion, dword0, 0);
            assert_eq!(handled.event.unwrap().kind, Kind::Unknown(kind as u8));
            // Read to clear it, or the controller masks its type for good.
            assert_eq!(
                fake.reads,
                read.into_iter().collect::<Vec<_>>(),
                "{kind} {log}"
            );
            // The SMART page read is parsed, whatever the type: its warning
            // is not dropped.
            assert_eq!(
                handled.health.map(|health| health.unwrap().critical),
                (log == 0x02).then_some(Critical(Critical::RELIABILITY)),
                "{kind} {log}"
            );
            assert!(handled.rearmed);
            assert_eq!(fake.held, 1);
        }
    }
}

#[test]
fn an_event_that_names_log_0_reads_nothing() {
    for dword0 in [0x0000_0002u32, 0x0000_0101, 0x0000_0006, 0x0000_0007] {
        let mut fake = Fake::new();
        let mut events = Events::new(0);
        events.arm(&mut fake).unwrap();
        let (completion, dword0) = fake.event(dword0);
        let handled = events.completed(&mut fake, &completion, dword0, 0);
        assert!(!handled.event.unwrap().has_log());
        assert!(fake.reads.is_empty(), "no Get Log Page 0: {dword0:#x}");
        assert!(handled.log_failed.is_none() && handled.health.is_none());
        assert!(handled.rearmed);
        assert!(
            events.retry_log(&mut fake).is_none(),
            "nothing to read again"
        );
    }
}

#[test]
fn the_reservation_notification_page_is_read_at_64_bytes() {
    let mut fake = Fake::new();
    let mut events = Events::new(0);
    events.arm(&mut fake).unwrap();
    // I/O command set specific (type 6), reservation log page available
    // (information 0), log page 80h.
    let (completion, dword0) = fake.event(0x0080_0006);
    let handled = events.completed(&mut fake, &completion, dword0, 0);
    assert_eq!(handled.event.unwrap().log_bytes(), 64);
    assert_eq!(fake.reads, [(0x80, u32::MAX, 64)]);
    assert!(handled.rearmed);
}

#[test]
fn a_failed_log_read_is_reported_and_the_request_still_re_armed() {
    let mut fake = Fake::new();
    let mut events = Events::new(0);
    events.arm(&mut fake).unwrap();
    fake.log_fails = true;
    let (completion, dword0) = fake.event(0x0002_0101);
    let handled = events.completed(&mut fake, &completion, dword0, 0);
    assert_eq!(handled.log_failed, Some("get log page failed"));
    assert!(handled.health.is_none());
    assert!(handled.rearmed);
    // A short SMART page from an event is reported as short.
    fake.log_fails = false;
    fake.served = Some(10);
    let (completion, dword0) = fake.event(0x0002_0101);
    let handled = events.completed(&mut fake, &completion, dword0, 1);
    assert_eq!(handled.health, Some(Err(LogError::Short(10))));
}

#[test]
fn a_failed_request_is_not_re_armed() {
    let mut fake = Fake::new();
    let mut events = Events::new(1);
    events.arm(&mut fake).unwrap();
    // Aborted as its queue went (SCT 0, SC 08h).
    fake.held -= 1;
    let aborted = Completion::parse([0, 0, 0, (0x08 << 17) | (1 << 16)]);
    let handled = events.completed(&mut fake, &aborted, 0, 0);
    assert_eq!(handled.failed, Some(0x08));
    assert!(handled.event.is_none() && !handled.rearmed);
    assert!(fake.reads.is_empty());
    assert_eq!((events.outstanding(), fake.held), (1, 1));
    // A re-arm the queue refuses leaves one fewer outstanding.
    fake.aer_fails = true;
    let (completion, dword0) = fake.event(0x0002_0101);
    let handled = events.completed(&mut fake, &completion, dword0, 0);
    assert!(!handled.rearmed);
    assert_eq!(events.outstanding(), 0);
}

#[test]
fn a_failed_request_says_why() {
    for (status, failure) in [
        // Abort Requested, and aborted as its queue went.
        (0x007u16, Failure::Aborted),
        (0x008, Failure::Aborted),
        // AER Limit Exceeded is command specific: SCT 1, SC 05h.
        (0x105, Failure::LimitExceeded),
        (0x005, Failure::Other(0x005)),
        (0x006, Failure::Other(0x006)),
        (0x205, Failure::Other(0x205)),
        (0x7FF, Failure::Other(0x7FF)),
    ] {
        let mut fake = Fake::new();
        let mut events = Events::new(0);
        events.arm(&mut fake).unwrap();
        fake.held -= 1;
        let completion = Completion::parse([0, 0, 0, (u32::from(status) << 17) | (1 << 16)]);
        let handled = events.completed(&mut fake, &completion, 0x0002_0101, 0);
        assert_eq!(handled.failed, Some(status));
        assert_eq!(handled.failure(), Some(failure), "{status:#x}");
        assert!(handled.event.is_none() && fake.reads.is_empty());
        assert!(!handled.rearmed && handled.rearm_failed.is_none());
        assert_eq!((events.outstanding(), fake.held), (0, 0));
    }
}

#[test]
fn an_aborted_request_is_made_up_by_arm_on_the_same_events() {
    let mut fake = Fake::new();
    let mut events = Events::new(3);
    events.arm(&mut fake).unwrap();
    // The host aborts one (SCT 0, SC 07h); the controller holds the rest.
    fake.held -= 1;
    let aborted = Completion::parse([0, 0, 0, (0x07 << 17) | (1 << 16)]);
    let handled = events.completed(&mut fake, &aborted, 0, 0);
    assert_eq!(handled.failure(), Some(Failure::Aborted));
    assert_eq!((events.outstanding(), fake.held), (3, 3));
    // As Failure::Aborted says: arm here sends the one missing, no more.
    assert_eq!(events.arm(&mut fake), Ok(1));
    assert_eq!((events.outstanding(), fake.held), (4, 4));
}

#[test]
fn a_refused_re_arm_is_reported_and_arm_sends_it_later() {
    let mut fake = Fake::new();
    let mut events = Events::new(1);
    events.arm(&mut fake).unwrap();
    fake.aer_fails = true;
    let (completion, dword0) = fake.event(0x0002_0101);
    let handled = events.completed(&mut fake, &completion, dword0, 0);
    assert_eq!(handled.rearm_failed, Some("the admin queue is full"));
    assert!(!handled.rearmed && handled.failure().is_none());
    assert_eq!((events.outstanding(), fake.held), (1, 1));
    // Once the queue has room, arm sends the one that is missing.
    fake.aer_fails = false;
    assert_eq!(events.arm(&mut fake), Ok(1));
    let (completion, dword0) = fake.event(0x0002_0101);
    let handled = events.completed(&mut fake, &completion, dword0, 1);
    assert!(handled.rearmed && handled.rearm_failed.is_none());
    assert_eq!((events.outstanding(), fake.held), (2, 2));
}

#[test]
fn a_failed_log_read_is_kept_and_read_again() {
    let mut fake = Fake::new();
    fake.smart[0] = Critical::SPARE;
    let mut events = Events::new(1);
    events.arm(&mut fake).unwrap();
    assert!(events.retry_log(&mut fake).is_none(), "nothing pending");
    // A health event's read and an error event's read both fail.
    fake.log_fails = true;
    for dword0 in [0x0002_0101u32, 0x0001_0000] {
        let (completion, dword0) = fake.event(dword0);
        let handled = events.completed(&mut fake, &completion, dword0, 0);
        assert_eq!(handled.log_failed, Some("get log page failed"));
        assert!(handled.rearmed);
    }
    // Still failing: reported again, and kept.
    let again = events.retry_log(&mut fake).unwrap();
    assert_eq!(again.event.unwrap().kind, Kind::Error);
    assert_eq!(again.log_failed, Some("get log page failed"));
    assert!(!again.rearmed && !again.storm);
    // Then each read succeeds once, the health event's parsed. It comes
    // first: the next try starts past the error event's type, tried last.
    fake.log_fails = false;
    fake.reads.clear();
    let health = events.retry_log(&mut fake).unwrap();
    assert_eq!(health.event.unwrap().kind, Kind::Health);
    let health = health.health.unwrap().unwrap();
    assert!(health.critical.has(Critical::SPARE));
    let error = events.retry_log(&mut fake).unwrap();
    assert_eq!(error.event.unwrap().kind, Kind::Error);
    assert!(error.log_failed.is_none());
    assert!(events.retry_log(&mut fake).is_none(), "both read");
    assert_eq!(
        fake.reads,
        [(SMART_LOG, u32::MAX, SMART_BYTES), (0x01, u32::MAX, 64)]
    );
    // Reading again sent no request.
    assert_eq!((events.outstanding(), fake.held), (2, 2));
    // A later event of the type that reads clears it as well.
    fake.log_fails = true;
    let (completion, dword0) = fake.event(0x0002_0101);
    events.completed(&mut fake, &completion, dword0, 1);
    fake.log_fails = false;
    let (completion, dword0) = fake.event(0x0002_0101);
    assert!(
        events
            .completed(&mut fake, &completion, dword0, 2)
            .log_failed
            .is_none()
    );
    assert!(events.retry_log(&mut fake).is_none());
}

/// As `retry_log` says: until None, or until a read fails again.
fn retry_round(events: &mut Events, fake: &mut Fake) {
    while let Some(handled) = events.retry_log(fake) {
        if handled.log_failed.is_some() {
            return;
        }
    }
}

#[test]
fn a_read_that_keeps_failing_holds_up_no_other() {
    let mut fake = Fake::new();
    let mut events = Events::new(3);
    events.arm(&mut fake).unwrap();
    // A notice naming log 0Ch (ANA change), whose reads fail for good, and
    // a reservation event naming log 80h, whose read fails once.
    fake.fail_lids = vec![0x0C, 0x80];
    for (dword0, now) in [(0x000C_0302u32, 0), (0x0080_0006, 1)] {
        let (completion, dword0) = fake.event(dword0);
        let handled = events.completed(&mut fake, &completion, dword0, now);
        assert_eq!(handled.log_failed, Some("get log page failed"));
    }
    fake.fail_lids = vec![0x0C];
    fake.reads.clear();
    // The next try takes the type past the one that failed, so the second
    // round reads 80h, though 0Ch fails first in each.
    retry_round(&mut events, &mut fake);
    retry_round(&mut events, &mut fake);
    assert_eq!(
        fake.reads,
        [
            (0x0C, u32::MAX, SMART_BYTES),
            (0x80, u32::MAX, 64),
            (0x0C, u32::MAX, SMART_BYTES)
        ]
    );
    // Only 0Ch's is left, tried each time.
    for _ in 0..3 {
        let again = events.retry_log(&mut fake).unwrap();
        assert_eq!(again.event.unwrap().log, 0x0C);
        assert!(again.log_failed.is_some());
    }
}

#[test]
fn the_newest_failed_read_of_a_type_is_the_one_kept() {
    let mut fake = Fake::new();
    let mut events = Events::new(3);
    events.arm(&mut fake).unwrap();
    // Two notices fail in turn, on different logs: the first read failed
    // after the controller cleared it, so it reported the second, which
    // is the one it waits on now.
    fake.log_fails = true;
    for (dword0, now) in [(0x0004_0002u32, 0), (0x0003_0102, 1)] {
        let (completion, dword0) = fake.event(dword0);
        events.completed(&mut fake, &completion, dword0, now);
    }
    fake.log_fails = false;
    fake.reads.clear();
    let again = events.retry_log(&mut fake).unwrap();
    assert_eq!(again.event.unwrap().log, 0x03);
    assert!(again.log_failed.is_none());
    assert!(events.retry_log(&mut fake).is_none(), "one kept per type");
    assert_eq!(fake.reads, [(0x03, u32::MAX, SMART_BYTES)]);
}

#[test]
fn a_storm_stops_re_arming_and_is_reported_once() {
    let mut fake = Fake::new();
    let mut events = Events::new(3);
    events.arm(&mut fake).unwrap();
    let mut storms = 0;
    let mut handled_count = 0;
    // The controller completes every request at once, again and again.
    while fake.held > 0 {
        let (completion, dword0) = fake.event(0x0002_0101);
        let handled = events.completed(&mut fake, &completion, dword0, 10);
        storms += u32::from(handled.storm);
        handled_count += 1;
        assert!(handled_count < 100, "bounded");
    }
    assert_eq!(storms, 1);
    assert!(events.stormed());
    // The limit's worth re-armed, then the ones already out drain.
    assert_eq!(handled_count, STORM_LIMIT + u32::from(events.limit()));
    assert_eq!((events.outstanding(), fake.held), (0, 0));
    assert_eq!(
        events.arm(&mut fake),
        Ok(0),
        "nothing is armed after a storm"
    );
}

#[test]
fn a_completion_long_after_a_storm_is_still_not_re_armed() {
    let mut fake = Fake::new();
    let mut events = Events::new(3);
    events.arm(&mut fake).unwrap();
    for _ in 0..=STORM_LIMIT {
        let (completion, dword0) = fake.event(0x0002_0101);
        events.completed(&mut fake, &completion, dword0, 10);
    }
    assert!(events.stormed());
    assert_eq!((events.outstanding(), fake.held), (3, 3));
    // The rest complete each more than a window after the one before.
    let mut now = 10;
    while fake.held > 0 {
        now += STORM_WINDOW_US + 1;
        let (completion, dword0) = fake.event(0x0002_0101);
        let handled = events.completed(&mut fake, &completion, dword0, now);
        assert!(!handled.rearmed && !handled.storm, "{now}");
        assert_eq!(
            fake.reads.last(),
            Some(&(SMART_LOG, u32::MAX, SMART_BYTES)),
            "still read to clear"
        );
    }
    assert_eq!((events.outstanding(), fake.held), (0, 0));
    assert!(events.stormed());
    assert_eq!(events.arm(&mut fake), Ok(0));
}

#[test]
fn ending_a_storm_re_arms_and_a_new_storm_is_reported_again() {
    let mut fake = Fake::new();
    let mut events = Events::new(1);
    events.arm(&mut fake).unwrap();
    for now in [10, 6 * STORM_WINDOW_US] {
        let mut storms = 0;
        while fake.held > 0 {
            let (completion, dword0) = fake.event(0x0002_0101);
            storms += u32::from(events.completed(&mut fake, &completion, dword0, now).storm);
        }
        assert_eq!(storms, 1, "{now}");
        assert!(events.stormed());
        assert_eq!(events.arm(&mut fake), Ok(0));
        events.end_storm();
        assert!(!events.stormed());
        assert_eq!(events.arm(&mut fake), Ok(2));
        // Spread out again: each re-armed.
        for n in 1..=3 {
            let (completion, dword0) = fake.event(0x0002_0101);
            let at = now + n * STORM_WINDOW_US / 4;
            let handled = events.completed(&mut fake, &completion, dword0, at);
            assert!(handled.rearmed && !handled.storm);
        }
    }
}

#[test]
fn ending_a_storm_with_requests_held_arms_only_those_missing() {
    let mut fake = Fake::new();
    let mut events = Events::new(3);
    events.arm(&mut fake).unwrap();
    for _ in 0..=STORM_LIMIT {
        let (completion, dword0) = fake.event(0x0002_0101);
        events.completed(&mut fake, &completion, dword0, 10);
    }
    assert!(events.stormed());
    assert_eq!((events.outstanding(), fake.held), (3, 3));
    // The three the controller still holds stay counted.
    events.end_storm();
    assert_eq!(events.arm(&mut fake), Ok(1));
    assert_eq!((events.outstanding(), fake.held), (4, 4));
}

#[test]
fn end_storm_with_no_storm_leaves_the_count() {
    let mut fake = Fake::new();
    let mut events = Events::new(0);
    events.arm(&mut fake).unwrap();
    // A timer calls end_storm in the middle of a burst: the burst is still
    // a storm at the same completion.
    for n in 1..=STORM_LIMIT + 1 {
        if n == STORM_LIMIT / 2 {
            events.end_storm();
            assert!(!events.stormed());
        }
        let (completion, dword0) = fake.event(0x0002_0101);
        let handled = events.completed(&mut fake, &completion, dword0, 10);
        assert_eq!(handled.storm, n == STORM_LIMIT + 1, "{n}");
    }
    assert!(events.stormed());
}

#[test]
fn events_spread_out_are_no_storm() {
    let mut fake = Fake::new();
    let mut events = Events::new(0);
    events.arm(&mut fake).unwrap();
    let gap = STORM_WINDOW_US / u64::from(STORM_LIMIT) + 1;
    for n in 0..10 * u64::from(STORM_LIMIT) {
        let (completion, dword0) = fake.event(0x0002_0101);
        let handled = events.completed(&mut fake, &completion, dword0, n * gap);
        assert!(handled.rearmed && !handled.storm, "{n}");
    }
    assert!(!events.stormed());
    // A clock that goes back starts a new window.
    let (completion, dword0) = fake.event(0x0002_0101);
    assert!(events.completed(&mut fake, &completion, dword0, 0).rearmed);
}

#[test]
fn any_page_parses_or_is_short_and_never_panics() {
    // Every length up to past a page, and bytes that cycle through every
    // value at every offset.
    let mut state = 0x9E37_79B9u32;
    for len in 0..=SMART_BYTES + 16 {
        let page: Vec<u8> = (0..len)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state as u8
            })
            .collect();
        match parse(&page) {
            Ok(health) => {
                assert!(len >= SMART_BYTES);
                let _ = std::format!("{health}");
                assert!(health.kelvin.is_none_or(|k| k != 0 && k != u16::MAX));
            }
            Err(error) => assert_eq!(error, LogError::Short(len)),
        }
    }
    // Every dword 0 decodes.
    for dword0 in (0..=u32::MAX).step_by(0x0001_0101) {
        let event = Event::decode(dword0);
        assert!(matches!(event.log_bytes(), 64 | 512 | 4096));
    }
}
