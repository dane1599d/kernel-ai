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
//! On a SuperSpeed hub the change bits are cleared with its own features
//! ([`crate::ss_hub::SS_CHANGES`]), a port whose link is stuck gets one warm
//! reset (BH_PORT_RESET, until C_BH_PORT_RESET) instead of the hot one, and
//! the device behind it is set up at SuperSpeed.
//!
//! A report of the hub's own change (bit 0: its local power or over-current)
//! is cleared with GET_STATUS and CLEAR_FEATURE on the hub; a report with
//! nothing to service arms the endpoint again at once.
//!
//! A hub port's service ends early when its hub goes (its slot is freed), the
//! hub's root port changes, or the port of a hub above it that leads to it
//! does: that change is serviced first. If it detaches the hub, everything
//! behind it goes too; if not (a suspend or over-current change, say), the
//! port is serviced again afterwards as a connect change.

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
use crate::regs::speed;
use crate::ss_hub;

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
        if number == 0 {
            self.clear_hub_change(hub);
            return Some(0);
        }
        let Ok(status) = self.port_status(hub, number) else {
            self.errors += 1;
            return Some(0);
        };
        // Each change bit is cleared with its feature.
        let super_speed = self.super_hub(hub);
        for &(bit, feature) in ss_hub::changes(super_speed) {
            if status.change & (1 << bit) != 0
                && self
                    .control(hub, descriptor::clear_port_feature(number, feature))
                    .is_err()
            {
                self.errors += 1;
            }
        }
        let pending = self.devices[hub].as_mut().is_some_and(|d| {
            let was = d.hub_connects & (1 << number) != 0;
            d.hub_connects &= !(1 << number);
            was
        });
        let connect_change = status.change & 1 != 0 || pending;
        if connect_change || !(status.connected() && status.enabled()) {
            self.detach_behind(hub, number, report);
        }
        let stuck = super_speed && ss_hub::needs_warm_reset(&status);
        if (connect_change && status.connected()) || stuck {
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
        let Some(root) = self.devices[hub]
            .as_ref()
            .filter(|d| d.slot == slot)
            .map(|d| d.root_port)
        else {
            // The hub is gone, and the port with it.
            self.service = Service::Idle;
            return Some(0);
        };
        if self.root_marked(root) || self.above_changed(hub) {
            // The way to the hub changed: that comes first. The port is
            // serviced again after it as a connect change, its own already
            // cleared, unless that change detaches the hub with its marks.
            self.service = Service::Idle;
            if let Some(device) = self.devices[hub].as_mut() {
                device.hub_changed |= 1 << port;
                device.hub_connects |= 1 << port;
            }
            return Some(0);
        }
        if stage != HubStage::Resetting && now < until {
            return Some(until - now);
        }
        let status = self.port_status(hub, port);
        let super_speed = self.super_hub(hub);
        match (stage, status) {
            (HubStage::Debounce, Ok(status))
                if status.connected() || (super_speed && ss_hub::needs_warm_reset(&status)) =>
            {
                // A stuck link takes a warm reset, once; else a hot one.
                let feature = match super_speed && ss_hub::needs_warm_reset(&status) {
                    true => ss_hub::BH_PORT_RESET,
                    false => descriptor::PORT_RESET,
                };
                let reset = descriptor::set_port_feature(port, feature);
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
            (HubStage::Resetting, Ok(status))
                if status.reset_done() || (super_speed && ss_hub::warm_reset_done(&status)) =>
            {
                // Only the resets' changes (and a SuperSpeed link's, which
                // a reset sets): a connect change since is the next report's,
                // for a device that came and went meanwhile.
                for (bit, feature) in [
                    (4, descriptor::C_PORT_RESET),
                    (5, ss_hub::C_BH_PORT_RESET),
                    (6, ss_hub::C_PORT_LINK_STATE),
                ] {
                    let ours = bit == 4 || super_speed;
                    if ours && status.change & (1 << bit) != 0 {
                        let clear = descriptor::clear_port_feature(port, feature);
                        if self.control(hub, clear).is_err() {
                            self.errors += 1;
                        }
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
            (HubStage::Recovering, Ok(status))
                if status.connected()
                    && status.enabled()
                    && (!super_speed || ss_hub::ready(&status)) =>
            {
                self.service = Service::Idle;
                let child_speed = match super_speed {
                    true => speed::SUPER,
                    false => status.speed(),
                };
                self.set_up_behind(hub, port, child_speed, report);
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

    /// Whether the hub in device `hub` is a SuperSpeed one.
    fn super_hub(&self, hub: usize) -> bool {
        self.devices[hub]
            .as_ref()
            .is_some_and(|d| d.speed >= speed::SUPER)
    }

    /// The hub's own change: read with GET_STATUS on the hub, and each bit
    /// cleared with its feature.
    fn clear_hub_change(&mut self, hub: usize) {
        let status = self
            .read(hub, descriptor::get_hub_status())
            .and_then(|back| descriptor::PortStatus::parse(&back));
        let Ok(status) = status else {
            self.errors += 1;
            return;
        };
        for (bit, feature) in [
            (0, descriptor::C_HUB_LOCAL_POWER),
            (1, descriptor::C_HUB_OVER_CURRENT),
        ] {
            if status.change & (1 << bit) != 0
                && self
                    .control(hub, descriptor::clear_hub_feature(feature))
                    .is_err()
            {
                self.errors += 1;
            }
        }
    }

    /// Whether a hub above the one in device `hub` has a change marked on
    /// the port that leads to it.
    fn above_changed(&self, hub: usize) -> bool {
        let Some(below) = self.devices[hub].as_ref() else {
            return false;
        };
        self.devices.iter().flatten().any(|above| {
            let tier = tier_of(above.route);
            let mask = (1u32 << (4 * u32::from(tier))) - 1;
            let port = (below.route >> (4 * u32::from(tier))) & 0xF;
            above.root_port == below.root_port
                && tier < tier_of(below.route)
                && below.route & mask == above.route
                && port != 0
                && above.hub_changed & (1 << port) != 0
        })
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
