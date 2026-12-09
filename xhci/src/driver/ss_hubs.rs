//! SuperSpeed hubs over `fake`'s controller: the 0x2A descriptor, the depth
//! set before the first port request (the fake stalls port requests until
//! then), the slot context's hub fields and route, five tiers and no more,
//! ports whose link is stuck, change bits that never clear, and hot-plug.

use super::fake::{Device, Fake};
use super::ss_ports::WARM_RESETS;
use super::{Change, Controller, PortReport};
use crate::Error;
use crate::hal::Hal;
use crate::regs::speed;
use crate::ss_hub::link;
use std::vec;
use std::vec::Vec;

fn enumerate(fake: &Fake) -> (Controller<Fake>, Vec<PortReport>) {
    let mut controller = Controller::start(fake.clone()).expect("the fake controller starts");
    let mut reports = Vec::new();
    controller.enumerate(|report| reports.push(report));
    (controller, reports)
}

fn stick() -> Device {
    Device::stick(speed::SUPER, 64)
}

fn depth(fake: &Fake, route: u32) -> Option<u16> {
    let mut depth = None;
    fake.hub(1, route, |hub| depth = hub.depth());
    depth
}

#[test]
fn a_stick_and_a_hub_behind_a_super_speed_hub_are_set_up() {
    let inner = Device::super_hub(vec![None, Some(stick())]);
    let outer = Device::super_hub(vec![Some(stick()), None, Some(inner)]);
    let fake = Fake::new(vec![Some(outer)]);
    let (_controller, reports) = enumerate(&fake);
    assert!(reports.iter().all(|r| r.outcome.is_ok()), "{reports:?}");
    let routes: Vec<_> = reports.iter().map(|r| r.route).collect();
    assert_eq!(routes, [0x1, 0x23, 0x3, 0]);
    // The outer hub is at depth 0, the inner at 1: each was told before its
    // first port request, which the fake stalls until then.
    assert_eq!((depth(&fake, 0), depth(&fake, 0x3)), (Some(0), Some(1)));
    // The hubs' slot contexts: hub, their ports, SuperSpeed, no think time.
    let outer = fake.slot(1);
    assert!(outer.hub);
    assert_eq!(
        (outer.hub_ports, outer.speed, outer.think_time, outer.route),
        (3, speed::SUPER, 0, 0)
    );
    let behind: Vec<_> = (2..=fake.slots()).map(|s| fake.slot(s)).collect();
    let inner = behind.iter().find(|s| s.hub).expect("the inner hub");
    assert_eq!(
        (inner.hub_ports, inner.route, inner.speed),
        (2, 0x3, speed::SUPER)
    );
    // Each stick: SuperSpeed at its route, with no transaction translator.
    for route in [0x1, 0x23] {
        let slot = behind.iter().find(|s| s.route == route).expect("a stick");
        assert_eq!(
            (slot.speed, slot.root_port, slot.hub),
            (speed::SUPER, 1, false)
        );
        assert_eq!((slot.parent_slot, slot.parent_port), (0, 0));
    }
}

#[test]
fn super_speed_hubs_nest_five_deep_and_no_further() {
    for (hubs, deepest_ok) in [(5, true), (6, false)] {
        let mut chain = Device::super_hub(vec![Some(stick())]);
        for _ in 1..hubs {
            chain = Device::super_hub(vec![Some(chain)]);
        }
        let fake = Fake::new(vec![Some(chain)]);
        let (_controller, reports) = enumerate(&fake);
        assert_eq!(reports.len(), 6, "{hubs}: {reports:?}");
        assert_eq!(reports[0].route, 0x11111);
        assert_eq!(
            reports[0].outcome.is_ok(),
            deepest_ok,
            "{hubs}: {reports:?}"
        );
        if !deepest_ok {
            // The sixth hub: its depth would be 5, past SET_HUB_DEPTH's 4.
            assert_eq!(reports[0].outcome, Err(Error::TooMany));
        }
        assert!(
            reports[1..].iter().all(|r| r.outcome.is_ok()),
            "{reports:?}"
        );
        assert_eq!(depth(&fake, 0x1111), Some(4), "the fifth hub");
    }
}

fn with_descriptor(bytes: &[u8]) -> Result<super::Attached, Error> {
    let mut hub = Device::super_hub(vec![Some(stick())]);
    hub.hub_descriptor = Some(bytes.to_vec());
    let fake = Fake::new(vec![Some(hub)]);
    let (_controller, reports) = enumerate(&fake);
    // The hub's report is the last; a hub refused has nothing behind it
    // looked for.
    let hub = reports.last().expect("the hub's report").outcome;
    assert_eq!(
        reports.len(),
        if hub.is_ok() { 2 } else { 1 },
        "{reports:?}"
    );
    hub
}

#[test]
fn a_short_empty_or_too_wide_hub_descriptor_is_refused() {
    let good = [12, 0x2A, 1, 0x09, 0, 50, 0, 0, 0, 0, 0, 0];
    assert!(with_descriptor(&good).is_ok());
    assert_eq!(with_descriptor(&good[..11]), Err(Error::BadDescriptor));
    for ports in [0, 16, 255] {
        let mut bad = good;
        bad[2] = ports;
        assert_eq!(with_descriptor(&bad), Err(Error::BadDescriptor), "{ports}");
    }
}

#[test]
fn a_usb_2_descriptor_from_a_super_speed_hub_is_refused() {
    // QEMU's usb-hub descriptor, sent for the 0x2A one.
    let usb2 = [10, 0x29, 1, 0x0A, 0, 1, 0, 0xFF, 0xFF, 0xFF];
    assert_eq!(with_descriptor(&usb2), Err(Error::BadDescriptor));
    // A hub on a SuperSpeed port whose bcdUSB says 2.0 is asked for its
    // SuperSpeed descriptor, and its USB 2 one does not pass either.
    let mut hub = Device::hub(vec![Some(Device::keyboard())]);
    hub.speed = speed::SUPER;
    let (_controller, reports) = enumerate(&Fake::new(vec![Some(hub)]));
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].outcome, Err(Error::BadDescriptor));
}

#[test]
fn a_usb_3_hub_descriptor_on_a_usb_2_port_is_left_alone() {
    let mut hub = Device::super_hub(vec![Some(stick())]);
    hub.speed = speed::HIGH;
    let (_controller, reports) = enumerate(&Fake::new(vec![Some(hub)]));
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].outcome, Err(Error::Unsupported));
}

fn stuck_in(state: u8, cures: u8) -> Device {
    let mut device = stick();
    device.link = Some(state);
    device.warm_cures = cures;
    device
}

fn warm_resets(fake: &Fake, port: usize) -> u8 {
    let mut resets = 0;
    fake.hub(1, 0, |hub| resets = hub.warm_resets_on(port));
    resets
}

#[test]
fn a_port_stuck_in_polling_is_brought_back_by_a_warm_reset() {
    let hub = Device::super_hub(vec![Some(stuck_in(link::POLLING, 1)), Some(stick())]);
    let fake = Fake::new(vec![Some(hub)]);
    let (_controller, reports) = enumerate(&fake);
    assert!(reports.iter().all(|r| r.outcome.is_ok()), "{reports:?}");
    assert_eq!(reports[0].route, 1);
    assert_eq!(warm_resets(&fake, 1), 1);
    assert_eq!(warm_resets(&fake, 2), 0, "a port in U0 takes a hot reset");
}

#[test]
fn a_port_stuck_in_compliance_is_given_up_after_its_warm_resets() {
    let hub = Device::super_hub(vec![Some(stuck_in(link::COMPLIANCE, 0)), Some(stick())]);
    let fake = Fake::new(vec![Some(hub)]);
    let (_controller, reports) = enumerate(&fake);
    assert_eq!(
        (reports[0].route, reports[0].outcome),
        (1, Err(Error::Timeout))
    );
    assert_eq!(warm_resets(&fake, 1), WARM_RESETS, "bounded");
    // The sibling and the hub are set up all the same.
    assert_eq!(reports[1].route, 2);
    assert!(
        reports[1].outcome.is_ok() && reports[2].outcome.is_ok(),
        "{reports:?}"
    );
    // A warm reset needing more tries than are given is given up too.
    let hub = Device::super_hub(vec![Some(stuck_in(link::POLLING, WARM_RESETS + 1))]);
    let fake = Fake::new(vec![Some(hub)]);
    let (_controller, reports) = enumerate(&fake);
    assert_eq!(reports[0].outcome, Err(Error::Timeout));
    assert_eq!(warm_resets(&fake, 1), WARM_RESETS);
}

#[test]
fn change_bits_that_never_clear_cost_a_bounded_time() {
    // Every SuperSpeed change bit sticks on port 1, the link state's among
    // them; the port is still set up, and its neighbour.
    let mut sticky = stick();
    sticky.sticky = 0xFF;
    let hub = Device::super_hub(vec![Some(sticky), Some(stick())]);
    let fake = Fake::new(vec![Some(hub)]);
    let (controller, reports) = enumerate(&fake);
    assert!(reports.iter().all(|r| r.outcome.is_ok()), "{reports:?}");
    assert!(controller.errors() > 0, "the bits left set are counted");
    assert!(fake.now() < 3_000_000_000, "{} ns", fake.now());
}

/// Steps until the service is done, with the waits each step asks for.
fn run_out(fake: &Fake, controller: &mut Controller<Fake>) -> Vec<Change> {
    let mut changes = Vec::new();
    let mut steps = 0;
    while let Some(wait) = controller.service_step(&mut |change| changes.push(change)) {
        fake.delay(wait);
        steps += 1;
        assert!(steps < 1000, "the service ends");
    }
    changes
}

fn attached_at(changes: &[Change], route: u32) -> bool {
    changes.iter().any(|c| match c {
        Change::Attached(report) => report.route == route && report.outcome.is_ok(),
        _ => false,
    })
}

#[test]
fn a_stick_plugged_into_a_super_speed_hub_is_set_up_and_one_stuck_is_warm_reset() {
    let fake = Fake::new(vec![Some(Device::super_hub(vec![None, None]))]);
    let (mut controller, reports) = enumerate(&fake);
    assert!(reports.iter().all(|r| r.outcome.is_ok()), "{reports:?}");
    controller.poll(|_| {});
    controller.service_ports(|change| panic!("a change at boot: {change:?}"));

    fake.hub(1, 0, |hub| hub.plug_port(1, stick()));
    assert!(fake.hub_changes(1));
    controller.poll(|_| {});
    let changes = run_out(&fake, &mut controller);
    assert!(attached_at(&changes, 1), "{changes:?}");
    let slot = (1..=fake.slots())
        .find(|&s| fake.slot(s).route == 1)
        .unwrap();
    assert_eq!(fake.slot(slot).speed, speed::SUPER);

    // On port 2, a stick whose link is stuck in Polling: one warm reset.
    fake.hub(1, 0, |hub| hub.plug_port(2, stuck_in(link::POLLING, 1)));
    assert!(fake.hub_changes(1));
    controller.poll(|_| {});
    let changes = run_out(&fake, &mut controller);
    assert!(attached_at(&changes, 2), "{changes:?}");
    assert_eq!(warm_resets(&fake, 2), 1);

    // Unplugged: detached, with its SuperSpeed change cleared.
    fake.hub(1, 0, |hub| hub.unplug_port(1));
    assert!(fake.hub_changes(1));
    controller.poll(|_| {});
    let changes = run_out(&fake, &mut controller);
    assert_eq!(changes, [Change::Detached { port: 1, route: 1 }]);
}
