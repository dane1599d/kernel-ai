//! A SuperSpeed hub's setup (USB 3.2 chapter 10), where it differs from a
//! USB 2 hub's: its descriptor is the 0x2A one, its ports' change bits are
//! cleared with their own features, and a port whose link is stuck (in
//! Polling, Compliance or SS.Inactive) is brought back with a warm reset
//! (BH_PORT_RESET), at most [`WARM_RESETS`] times, before its hot reset. A
//! port still stuck after them is given up: its report says it timed out.
//! Each wait is bounded by the hub port's reset timeout and the hub budget.

use super::Controller;
use super::enumerate::{HUB_RESET_TIMEOUT_NS, POLL_NS, RESET_RECOVERY_NS};
use crate::Error;
use crate::context::Hub;
use crate::descriptor::{self, PortStatus};
use crate::hal::Hal;
use crate::ss_hub::{self, BH_PORT_RESET, SsHubDescriptor};

/// Warm resets tried on a port whose link is stuck.
pub(super) const WARM_RESETS: u8 = 2;
/// Times a port's change bits are cleared and read again: a bit that is
/// still set after that is left set, and counted as an error.
pub(super) const CLEAR_TRIES: u8 = 3;

impl<H: Hal> Controller<H> {
    /// The hub's SuperSpeed descriptor: its slot context's hub fields (no
    /// transaction translator, so no think time) and its power-good time.
    pub(super) fn ss_hub_descriptor(&mut self, index: usize) -> Result<(Hub, u16), Error> {
        let bytes = self.read(index, ss_hub::get_ss_hub_descriptor())?;
        let hub = SsHubDescriptor::parse(&bytes)?;
        let info = Hub {
            ports: hub.ports,
            think_time: 0,
        };
        Ok((info, hub.power_good_ms))
    }

    /// Clears every change bit set on port `port`, reading the status again
    /// after each round, [`CLEAR_TRIES`] rounds at most.
    pub(super) fn clear_ss_changes(&mut self, index: usize, port: u8) -> Result<PortStatus, Error> {
        let mut status = self.port_status(index, port)?;
        for _ in 0..CLEAR_TRIES {
            let mut cleared = false;
            for &(bit, feature) in &ss_hub::SS_CHANGES {
                if status.change & (1 << bit) != 0 {
                    self.control(index, descriptor::clear_port_feature(port, feature))?;
                    cleared = true;
                }
            }
            if !cleared {
                return Ok(status);
            }
            status = self.port_status(index, port)?;
        }
        if ss_hub::SS_CHANGES
            .iter()
            .any(|&(bit, _)| status.change & (1 << bit) != 0)
        {
            self.errors += 1;
        }
        Ok(status)
    }

    /// Resets SuperSpeed port `port`: warm resets while its link is stuck,
    /// [`WARM_RESETS`] at most, then a hot reset unless a warm one left it
    /// ready. The status once the port is enabled in U0.
    pub(super) fn reset_ss_port(&mut self, index: usize, port: u8) -> Result<PortStatus, Error> {
        let mut warm = 0;
        loop {
            let status = self.port_status(index, port)?;
            if !ss_hub::needs_warm_reset(&status) {
                break;
            }
            if warm == WARM_RESETS {
                return Err(Error::Timeout);
            }
            warm += 1;
            if let Some(status) = self.warm_reset(index, port)? {
                return Ok(status);
            }
        }
        let status = self.reset_hub_port(index, port)?;
        match ss_hub::ready(&status) {
            true => Ok(status),
            false => Err(Error::Timeout),
        }
    }

    /// One warm reset of port `port`, waited for (C_BH_PORT_RESET), its
    /// changes cleared and its recovery time kept; the status if the port is
    /// ready after it.
    fn warm_reset(&mut self, index: usize, port: u8) -> Result<Option<PortStatus>, Error> {
        self.control(index, descriptor::set_port_feature(port, BH_PORT_RESET))?;
        let start = self.hal.now_ns();
        if start > self.hub_deadline {
            return Err(Error::Timeout);
        }
        loop {
            self.hal.delay(POLL_NS);
            if ss_hub::warm_reset_done(&self.port_status(index, port)?) {
                break;
            }
            let now = self.hal.now_ns();
            if now.wrapping_sub(start) > HUB_RESET_TIMEOUT_NS || now > self.hub_deadline {
                return Err(Error::Timeout);
            }
        }
        self.clear_ss_changes(index, port)?;
        self.hal.delay(RESET_RECOVERY_NS);
        let status = self.port_status(index, port)?;
        Ok(ss_hub::ready(&status).then_some(status))
    }
}
