//! Hot-plug behind hubs (P7 row 5). Each hub's status-change endpoint reports
//! a bitmap of its ports that changed; [`Controller::poll`] marks those ports
//! on the hub and leaves the endpoint quiet. [`Controller::service_step`] then
//! services them as it does a root port, in short steps: the port's status
//! and change bits are read and cleared with hub class requests, what was
//! behind the port is detached, and a device connected there is set up once
//! the debounce, the port reset (SET_FEATURE(PORT_RESET), until C_PORT_RESET)
//! and its recovery are over. With nothing left to service, every hub's
//! endpoint is armed again: until its ports' changes are cleared, a hub would
//! answer at once with the same bits.
//!
//! A hub port's service ends early when its hub goes (its slot is freed) or
//! the hub's root port changes: that change is serviced first, and detaches
//! the hub with everything behind it.

use super::enumerate::{
    HUB_BUDGET_NS, HUB_RESET_TIMEOUT_NS, RESET_RECOVERY_NS, SETTLE_NS, child_path, child_route,
    tier_of,
};
use super::ports::{Change, RESET_POLL_NS, Service};
use super::{Controller, Decode, PortReport};
use crate::Error;
use crate::context::Path;
use crate::descriptor;
use crate::hal::Hal;

/// Where a hub port's service stands between two steps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HubStage {
    /// Something was connected: it is set up if still there at the deadline.
    Debounce,
    /// The port is being reset; given up after the deadline.
    Resetting,
    /// The reset is done; its recovery time ends at the deadline.
    Recovering,
}

impl<H: Hal> Controller<H> {
    /// Whether a hub reported a port change not serviced yet.
    pub(super) fn hubs_changed(&self) -> bool {
        self.devices.iter().flatten().any(|d| d.hub_changed != 0)
    }

    fn take_hub_changed(&mut self) -> Option<(usize, u8)> {
        let (index, device) = self
            .devices
            .iter_mut()
            .enumerate()
            .find_map(|(at, d)| d.as_mut().filter(|d| d.hub_changed != 0).map(|d| (at, d)))?;
        let port = device.hub_changed.trailing_zeros() as u8;
        device.hub_changed &= !(1 << port);
        Some((index, port))
    }

    /// The first step on the next hub port marked as changed; with none, every
    /// hub's status-change endpoint is armed again and the service is done.
    pub(super) fn next_hub_port(&mut self, report: &mut impl FnMut(Change)) -> Option<u64> {
        let Some((hub, number)) = self.take_hub_changed() else {
            self.arm_hubs();
            return None;
        };
        let Ok(status) = self.port_status(hub, number) else {
            self.errors += 1;
            return Some(0);
        };
        // Each change bit is cleared with its feature, C_PORT_CONNECTION up.
        for bit in 0..5 {
            if status.change & (1 << bit) != 0 {
                let feature = descriptor::C_PORT_CONNECTION + bit;
                if self
                    .control(hub, descriptor::clear_port_feature(number, feature))
                    .is_err()
                {
                    self.errors += 1;
                }
            }
        }
        let connect_change = status.change & 1 != 0;
        if connect_change || !(status.connected() && status.enabled()) {
            self.detach_behind(hub, number, report);
        }
        if connect_change && status.connected() {
            let slot = self.devices[hub].as_ref().map_or(0, |d| d.slot);
            self.service = Service::Hub {
                stage: HubStage::Debounce,
                hub,
                slot,
                port: number,
                until: self.hal.now_ns().saturating_add(SETTLE_NS),
            };
            return Some(SETTLE_NS);
        }
        Some(0)
    }

    /// The next step on the hub port `service_step` is at.
    pub(super) fn hub_step(&mut self, report: &mut impl FnMut(Change), now: u64) -> Option<u64> {
        let Service::Hub {
            stage,
            hub,
            slot,
            port,
            until,
        } = self.service
        else {
            return Some(0);
        };
        let root = self.devices[hub]
            .as_ref()
            .filter(|d| d.slot == slot)
            .map(|d| d.root_port);
        let Some(root) = root.filter(|&root| !self.root_marked(root)) else {
            // The hub is gone, or its root port changed: that comes first.
            self.service = Service::Idle;
            return Some(0);
        };
        if stage != HubStage::Resetting && now < until {
            return Some(until - now);
        }
        let status = self.port_status(hub, port);
        match (stage, status) {
            (HubStage::Debounce, Ok(status)) if status.connected() => {
                let reset = descriptor::set_port_feature(port, descriptor::PORT_RESET);
                if self.control(hub, reset).is_err() {
                    self.errors += 1;
                    self.service = Service::Idle;
                    return Some(0);
                }
                self.service = Service::Hub {
                    stage: HubStage::Resetting,
                    hub,
                    slot,
                    port,
                    until: now.saturating_add(HUB_RESET_TIMEOUT_NS),
                };
                Some(RESET_POLL_NS)
            }
            (HubStage::Resetting, Ok(status)) if status.reset_done() => {
                for feature in [descriptor::C_PORT_RESET, descriptor::C_PORT_CONNECTION] {
                    let clear = descriptor::clear_port_feature(port, feature);
                    if self.control(hub, clear).is_err() {
                        self.errors += 1;
                    }
                }
                self.service = Service::Hub {
                    stage: HubStage::Recovering,
                    hub,
                    slot,
                    port,
                    until: now.saturating_add(RESET_RECOVERY_NS),
                };
                Some(RESET_RECOVERY_NS)
            }
            (HubStage::Resetting, Ok(_)) if now <= until => Some(RESET_POLL_NS),
            (HubStage::Recovering, Ok(status)) if status.connected() && status.enabled() => {
                self.service = Service::Idle;
                self.set_up_behind(hub, port, status.speed(), report);
                Some(0)
            }
            // Gone before its debounce was over: nothing to set up.
            (HubStage::Debounce, Ok(_)) => {
                self.service = Service::Idle;
                Some(0)
            }
            (_, status) => {
                self.service = Service::Idle;
                let route = self.devices[hub]
                    .as_ref()
                    .map_or(0, |d| child_route(d.route, tier_of(d.route), port));
                report(Change::Attached(PortReport {
                    port: root,
                    route,
                    outcome: Err(status.err().unwrap_or(Error::Timeout)),
                }));
                Some(0)
            }
        }
    }

    /// Sets up the device on port `port` of the hub in device `hub`, reset
    /// and enabled at `speed`, and arms its endpoints.
    fn set_up_behind(&mut self, hub: usize, port: u8, speed: u8, report: &mut impl FnMut(Change)) {
        let Some(device) = self.devices[hub].as_ref() else {
            return;
        };
        let path = Path {
            root_port: device.root_port,
            route: device.route,
            translator: device.translator,
        };
        let tier = tier_of(device.route);
        let child = child_path(&path, device.speed, device.slot, tier, port, speed);
        let before = self.endpoints.each_ref().map(Option::is_some);
        self.hub_deadline = self.hal.now_ns().saturating_add(HUB_BUDGET_NS);
        let mut attached = |r| report(Change::Attached(r));
        let outcome = self.attach(child, speed, tier + 1, &mut attached);
        attached(PortReport {
            port: child.root_port,
            route: child.route,
            outcome,
        });
        for (index, was) in before.into_iter().enumerate() {
            if !was {
                self.arm(index);
            }
        }
    }

    /// Detaches everything behind port `port` of the hub in device `hub`: the
    /// device on it, and, if that is a hub, all behind it.
    fn detach_behind(&mut self, hub: usize, port: u8, report: &mut impl FnMut(Change)) {
        let Some(device) = self.devices[hub].as_ref() else {
            return;
        };
        let (root, tier) = (device.root_port, tier_of(device.route));
        let child = child_route(device.route, tier, port);
        let mask = (1u32 << (4 * (u32::from(tier) + 1))) - 1;
        for index in 0..self.devices.len() {
            let Some(behind) = self.devices[index].as_ref() else {
                continue;
            };
            if behind.root_port != root || behind.route & mask != child {
                continue;
            }
            let route = behind.route;
            self.detach(index);
            report(Change::Detached { port: root, route });
        }
    }

    /// Arms each hub's status-change endpoint that is quiet and not being
    /// recovered, once its hub has no port change left to service.
    fn arm_hubs(&mut self) {
        for index in 0..self.endpoints.len() {
            let quiet = self.endpoints[index].as_ref().is_some_and(|e| {
                matches!(e.decode, Decode::HubStatus)
                    && !e.armed
                    && e.failures == 0
                    && e.recovery == super::Recovery::Idle
                    && self.devices[e.device]
                        .as_ref()
                        .is_some_and(|d| d.hub_changed == 0)
            });
            if quiet {
                self.arm(index);
            }
        }
    }
}
