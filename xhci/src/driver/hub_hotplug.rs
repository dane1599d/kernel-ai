//! Hot-plug behind hubs over `fake`'s controller (#1715's review): a hub's
//! reports with nothing behind its ports to service, changes on one port
//! leaving its siblings and other hubs alone, and a hub port's service ended
//! by a change on the way to it.

use super::fake::{Device, Fake};
use super::{Change, Controller};
use crate::hal::Hal;
use std::string::ToString;
use std::vec;
use std::vec::Vec;

/// The hub's status-change endpoint, 0x81.
const STATUS_DCI: u8 = 3;

fn start(fake: &Fake) -> Controller<Fake> {
    let mut controller = Controller::start(fake.clone()).expect("the fake controller starts");
    controller.enumerate(|report| assert!(report.outcome.is_ok(), "{report:?}"));
    // The boot's own port reset events: nothing to do.
    controller.poll(|_| {});
    controller.service_ports(|change| panic!("a change at boot: {change:?}"));
    controller
}

fn service(controller: &mut Controller<Fake>) -> Vec<Change> {
    controller.poll(|_| {});
    let mut changes = Vec::new();
    controller.service_ports(|change| changes.push(change));
    assert!(!controller.ports_changed(), "every change was serviced");
    changes
}

/// Steps until the service is done, with the waits each step asks for.
fn run_out(fake: &Fake, controller: &mut Controller<Fake>) -> Vec<Change> {
    let mut changes = Vec::new();
    while let Some(wait) = controller.service_step(&mut |change| changes.push(change)) {
        fake.delay(wait);
    }
    changes
}

#[test]
fn a_hub_s_own_change_is_cleared_and_it_listens_again() {
    let fake = Fake::new(vec![Some(Device::hub(vec![Some(Device::keyboard())]))]);
    let mut controller = start(&fake);
    // Bit 0 only: its local power source changed.
    fake.hub(1, 0, |hub| hub.hub_event(1));
    assert!(fake.hub_changes(1));
    controller.poll(|_| {});
    assert!(controller.ports_changed(), "the hub is marked for service");
    assert_eq!(service(&mut controller), []);
    let mut left = u16::MAX;
    fake.hub(1, 0, |hub| left = hub.hub_change());
    assert_eq!(left, 0, "cleared with CLEAR_FEATURE(C_HUB_LOCAL_POWER)");
    assert_eq!(controller.listening(), 1, "its keyboard stays");
    // Over-current next: it was heard, so the endpoint is armed again.
    fake.hub(1, 0, |hub| hub.hub_event(2));
    assert!(fake.hub_changes(1), "the hub listens again");
    assert_eq!(service(&mut controller), []);
    fake.hub(1, 0, |hub| left = hub.hub_change());
    assert_eq!(left, 0);
}

#[test]
fn a_report_with_nothing_to_service_arms_the_hub_again_at_once() {
    let fake = Fake::new(vec![Some(Device::hub(vec![None, None]))]);
    let mut controller = start(&fake);
    // An empty report, and one with only bits past the hub's two ports.
    for report in [&[][..], &[0b1111_1000, 0xFF]] {
        assert!(fake.report(1, STATUS_DCI, report), "{report:?}");
        controller.poll(|_| {});
        assert!(
            !controller.ports_changed(),
            "{report:?}: nothing to service"
        );
        assert!(fake.report(1, STATUS_DCI, &[0]), "{report:?}: armed again");
        controller.poll(|_| {});
    }
}

#[test]
fn a_port_s_change_leaves_its_siblings_and_other_hubs_alone() {
    // Two hubs, each with a keyboard at route 1, the first with a mouse too.
    let first = Device::hub(vec![Some(Device::keyboard()), Some(Device::mouse())]);
    let second = Device::hub(vec![Some(Device::keyboard())]);
    let fake = Fake::new(vec![Some(first), Some(second)]);
    let mut controller = start(&fake);
    assert_eq!(controller.listening(), 3);
    fake.hub(1, 0, |hub| hub.unplug_port(1));
    assert!(fake.hub_changes(1));
    let changes = service(&mut controller);
    assert_eq!(changes, [Change::Detached { port: 1, route: 1 }]);
    // Logged where the keyboard was set up: port 1 of the hub on root port 1.
    assert_eq!(changes[0].place().to_string(), "1.1");
    assert_eq!(
        controller.listening(),
        2,
        "the sibling mouse and the other hub's keyboard"
    );
    // The other hub's keyboard, at the same route on root port 2, still types.
    let (other, mouse) = (
        (1..=fake.slots()).find(|&s| fake.slot(s).root_port == 2 && fake.slot(s).route == 1),
        (1..=fake.slots()).find(|&s| fake.slot(s).route == 2),
    );
    assert!(other.is_some_and(|slot| fake.enabled(slot)));
    assert!(mouse.is_some_and(|slot| fake.enabled(slot)));
}

#[test]
fn a_hub_replaced_during_a_debounce_does_not_get_the_old_setup() {
    let fake = Fake::new(vec![Some(Device::hub(vec![None]))]);
    let mut controller = start(&fake);
    fake.hub(1, 0, |hub| hub.plug_port(1, Device::keyboard()));
    assert!(fake.hub_changes(1));
    controller.poll(|_| {});
    assert!(
        controller.service_step(&mut |_| {}).is_some(),
        "the debounce starts"
    );
    // Another hub on the same root port: it takes the same device entry and,
    // the old one disabled, the same slot.
    fake.unplug(1);
    fake.plug(1, Device::hub(vec![None]));
    controller.poll(|_| {});
    let changes = run_out(&fake, &mut controller);
    assert_eq!(changes.len(), 2, "{changes:?}");
    assert_eq!(changes[0], Change::Detached { port: 1, route: 0 });
    let Change::Attached(hub) = changes[1] else {
        panic!("{changes:?}");
    };
    assert_eq!(
        (hub.route, hub.outcome.map(|h| h.hub_ports)),
        (0, Ok(Some(1)))
    );
    assert_eq!(
        fake.slots(),
        1,
        "the slot was used again, and only by the hub"
    );
}

#[test]
fn a_change_on_the_port_above_a_hub_ends_its_port_s_service() {
    let inner = Device::hub(vec![None]);
    let fake = Fake::new(vec![Some(Device::hub(vec![None, Some(inner)]))]);
    let mut controller = start(&fake);
    // A keyboard on the inner hub (slot 2) starts its debounce...
    fake.hub(1, 0x2, |hub| hub.plug_port(1, Device::keyboard()));
    assert!(fake.hub_changes(2));
    controller.poll(|_| {});
    assert!(controller.service_step(&mut |_| {}).is_some());
    // ...and the inner hub is unplugged from the outer one meanwhile.
    fake.hub(1, 0, |hub| hub.unplug_port(2));
    assert!(fake.hub_changes(1));
    controller.poll(|_| {});
    let changes = run_out(&fake, &mut controller);
    assert_eq!(
        changes,
        [Change::Detached {
            port: 1,
            route: 0x2
        }]
    );
    assert_eq!(fake.slots(), 2, "no slot for the keyboard");
}
