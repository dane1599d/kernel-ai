//! Bug hunt 7's xHCI findings over `fake`'s controller: a HID endpoint that
//! would share a ring is left out (H7-10), a hub port's connect outlives a
//! service cut short by an upstream change that detaches nothing (H7-9), and
//! a hub reached after the boot's hub budget ran out is set up by hot-plug
//! (H7-8).

use super::fake::{Device, Fake};
use super::{Change, Controller, Input};
use crate::hal::Hal;
use std::vec;
use std::vec::Vec;

/// The boot keyboard's interrupt-IN endpoint, 0x81.
const KEYBOARD_DCI: u8 = 3;

const KEY_A: [u8; 8] = [0, 0, 4, 0, 0, 0, 0, 0];

fn keys(controller: &mut Controller<Fake>) -> Vec<Input> {
    let mut inputs = Vec::new();
    controller.poll(|input| inputs.push(input));
    inputs
}

#[test]
fn a_hid_endpoint_another_interface_has_is_not_listened_to_twice() {
    // H7-10: interfaces at 0x81, 0x81 and 0x80. Kept, the second would have
    // its own ring at DCI 3 the controller never reads, and take the first
    // report; the third would be configured in EP0's place.
    let mut keyboard = Device::keyboard();
    keyboard.doubled = true;
    let fake = Fake::new(vec![Some(keyboard)]);
    let mut controller = Controller::start(fake.clone()).expect("the fake controller starts");
    controller.enumerate(|report| assert!(report.outcome.is_ok(), "{report:?}"));
    assert_eq!(controller.listening(), 1);
    let pressed = Input::Key {
        usage: 4,
        pressed: true,
    };
    let released = Input::Key {
        usage: 4,
        pressed: false,
    };
    // Two reports in a row: each is read from the ring that took it.
    assert!(fake.report(1, KEYBOARD_DCI, &KEY_A));
    assert_eq!(keys(&mut controller), [pressed]);
    assert!(fake.report(1, KEYBOARD_DCI, &[0; 8]), "armed again");
    assert_eq!(keys(&mut controller), [released]);
}

/// Services what is marked, waiting between steps on the fake's clock, and
/// returns the changes.
fn run_out(fake: &Fake, controller: &mut Controller<Fake>) -> Vec<Change> {
    let mut changes = Vec::new();
    while let Some(wait) = controller.service_step(&mut |change| changes.push(change)) {
        fake.delay(wait);
    }
    changes
}

/// Starts the controller and services the boot's own port resets.
fn start(fake: &Fake) -> Controller<Fake> {
    let mut controller = Controller::start(fake.clone()).expect("the fake controller starts");
    controller.enumerate(|report| assert!(report.outcome.is_ok(), "{report:?}"));
    controller.poll(|_| {});
    controller.service_ports(|change| panic!("a change at boot: {change:?}"));
    controller
}

fn slot_at(fake: &Fake, route: u32) -> u8 {
    (1..=fake.slots())
        .find(|&s| fake.slot(s).route == route && fake.enabled(s))
        .expect("a device at the route")
}

#[test]
fn a_hub_port_cut_short_by_a_change_above_that_detaches_nothing_is_set_up() {
    // H7-9: hub B on port 2 of hub A, on root port 1. A keyboard is plugged
    // into B's port 1, and its connect change read and cleared; during its
    // debounce A reports port 2 with only C_PORT_SUSPEND, still connected
    // and enabled. That comes first, and detaches nothing.
    let inner = Device::hub(vec![None]);
    let fake = Fake::new(vec![Some(Device::hub(vec![None, Some(inner)]))]);
    let mut controller = start(&fake);
    let (outer, inner) = (slot_at(&fake, 0), slot_at(&fake, 0x2));
    fake.hub(1, 0x2, |hub| hub.plug_port(1, Device::keyboard()));
    assert!(fake.hub_changes(inner));
    controller.poll(|_| {});
    assert!(
        controller.service_step(&mut |_| {}).is_some(),
        "the debounce starts"
    );
    fake.hub(1, 0, |hub| hub.port_event(2, 1 << 2));
    assert!(fake.hub_changes(outer), "A's endpoint is still armed");
    controller.poll(|_| {});
    let changes = run_out(&fake, &mut controller);
    let [Change::Attached(keyboard)] = changes[..] else {
        panic!("{changes:?}");
    };
    assert_eq!((keyboard.port, keyboard.route), (1, 0x12));
    assert!(keyboard.outcome.is_ok(), "{keyboard:?}");
    // And it types.
    assert!(fake.report(slot_at(&fake, 0x12), KEYBOARD_DCI, &KEY_A));
    assert_eq!(
        keys(&mut controller),
        [Input::Key {
            usage: 4,
            pressed: true
        }]
    );
}

#[test]
fn a_hub_reached_after_the_budget_ran_out_is_set_up_after_the_boot() {
    // H7-8: a broken hub on root port 1 whose resets never finish uses up
    // the boot's hub budget; a healthy hub with a keyboard is on root port 2.
    let stuck = (0..10)
        .map(|_| {
            let mut stuck = Device::keyboard();
            stuck.stuck = true;
            Some(stuck)
        })
        .collect();
    let healthy = Device::hub(vec![Some(Device::keyboard())]);
    let fake = Fake::new(vec![Some(Device::hub(stuck)), Some(healthy)]);
    let mut controller = Controller::start(fake.clone()).expect("the fake controller starts");
    let mut reports = Vec::new();
    controller.enumerate(|report| reports.push(report));
    assert!(
        !reports.iter().any(|r| r.port == 2 && r.route == 1),
        "the keyboard is not reset and given up on: {reports:?}"
    );
    controller.poll(|_| {});
    let changes = run_out(&fake, &mut controller);
    let keyboard = changes
        .iter()
        .find_map(|change| match change {
            Change::Attached(r) if r.port == 2 && r.route == 1 => Some(*r),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{changes:?}"));
    assert!(keyboard.outcome.is_ok(), "{keyboard:?}");
    // And it types.
    let slot = (1..=fake.slots())
        .find(|&s| fake.slot(s).root_port == 2 && fake.slot(s).route == 1)
        .expect("the keyboard's slot");
    assert!(fake.report(slot, KEYBOARD_DCI, &KEY_A));
    assert_eq!(
        keys(&mut controller),
        [Input::Key {
            usage: 4,
            pressed: true
        }]
    );
}
