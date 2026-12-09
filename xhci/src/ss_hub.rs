//! What a SuperSpeed hub (USB 3.2 chapter 10) says and is asked, apart from
//! a USB 2 hub's: its descriptor (type 0x2A), SET_HUB_DEPTH, which it needs
//! before the first port request, and its ports' status and change bits,
//! which carry a link state and a warm (BH) reset of their own.

use crate::Error;
use crate::descriptor::{self, PortStatus, Request};

/// The SuperSpeed hub descriptor's type (USB 3.2 table 10-3).
pub const SS_HUB: u8 = 0x2A;
/// Its length: twelve bytes, with one DeviceRemovable word for 15 ports.
pub const SS_HUB_DESCRIPTOR_BYTES: u16 = 12;
/// A SuperSpeed hub has 15 ports at most (USB 3.2 10.15.2.1).
pub const MAX_SS_HUB_PORTS: u8 = 15;
/// SET_HUB_DEPTH's request number (USB 3.2 table 10-8).
pub const SET_HUB_DEPTH: u8 = 12;

/// SuperSpeed port features (USB 3.2 table 10-9), with the USB 2 ones they
/// share ([`descriptor::PORT_RESET`], [`descriptor::PORT_POWER`],
/// [`descriptor::C_PORT_CONNECTION`], [`descriptor::C_PORT_RESET`]).
pub const C_PORT_OVER_CURRENT: u16 = 19;
pub const C_PORT_LINK_STATE: u16 = 25;
pub const C_PORT_CONFIG_ERROR: u16 = 26;
pub const BH_PORT_RESET: u16 = 28;
pub const C_BH_PORT_RESET: u16 = 29;

/// The change bits of a SuperSpeed port (USB 3.2 table 10-11) and the
/// feature that clears each.
pub const SS_CHANGES: [(u16, u16); 6] = [
    (0, descriptor::C_PORT_CONNECTION),
    (3, C_PORT_OVER_CURRENT),
    (4, descriptor::C_PORT_RESET),
    (5, C_BH_PORT_RESET),
    (6, C_PORT_LINK_STATE),
    (7, C_PORT_CONFIG_ERROR),
];

/// The change bits of a USB 2 hub's port (USB 2.0 table 11-22) and the
/// feature that clears each: C_PORT_CONNECTION up to C_PORT_RESET.
pub const USB2_CHANGES: [(u16, u16); 5] = [
    (0, descriptor::C_PORT_CONNECTION),
    (1, descriptor::C_PORT_CONNECTION + 1),
    (2, descriptor::C_PORT_CONNECTION + 2),
    (3, descriptor::C_PORT_CONNECTION + 3),
    (4, descriptor::C_PORT_RESET),
];

/// The change bits of a port of a hub, SuperSpeed or not.
pub fn changes(super_speed: bool) -> &'static [(u16, u16)] {
    match super_speed {
        true => &SS_CHANGES,
        false => &USB2_CHANGES,
    }
}

/// Link states (USB 3.2 table 10-10, PORT_LINK_STATE).
pub mod link {
    pub const U0: u8 = 0;
    pub const U3: u8 = 3;
    pub const DISABLED: u8 = 4;
    pub const RX_DETECT: u8 = 5;
    pub const INACTIVE: u8 = 6;
    pub const POLLING: u8 = 7;
    pub const RECOVERY: u8 = 8;
    pub const HOT_RESET: u8 = 9;
    pub const COMPLIANCE: u8 = 0xA;
    pub const LOOPBACK: u8 = 0xB;
}

/// GET_DESCRIPTOR(SuperSpeed Hub) from a hub.
pub fn get_ss_hub_descriptor() -> Request {
    let mut setup = descriptor::get_hub_descriptor(SS_HUB_DESCRIPTOR_BYTES);
    setup[3] = SS_HUB;
    setup
}

/// SET_HUB_DEPTH: `depth` hubs above this one (0 on a root port, at most 4).
pub fn set_hub_depth(depth: u8) -> Request {
    [0x20, SET_HUB_DEPTH, depth, 0, 0, 0, 0, 0]
}

/// What the driver takes from a SuperSpeed hub descriptor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SsHubDescriptor {
    pub ports: u8,
    /// Time from a port's power-on to its power being good, in ms.
    pub power_good_ms: u16,
}

impl SsHubDescriptor {
    /// Twelve bytes of type 0x2A, with 1 to 15 ports. A USB 2 hub descriptor
    /// (0x29) from a SuperSpeed hub is refused: its bytes mean other things.
    pub fn parse(bytes: &[u8]) -> Result<Self, Error> {
        let whole = usize::from(SS_HUB_DESCRIPTOR_BYTES);
        if bytes.len() < whole || usize::from(bytes[0]) < whole || bytes[1] != SS_HUB {
            return Err(Error::BadDescriptor);
        }
        if bytes[2] == 0 || bytes[2] > MAX_SS_HUB_PORTS {
            return Err(Error::BadDescriptor);
        }
        Ok(Self {
            ports: bytes[2],
            power_good_ms: u16::from(bytes[5]) * 2,
        })
    }
}

/// A SuperSpeed port's link state (wPortStatus bits 5 to 8).
pub fn link_state(status: &PortStatus) -> u8 {
    ((status.status >> 5) & 0xF) as u8
}

/// Whether a connected port's link is where only a warm reset brings it
/// back: stuck in Polling, in Compliance, or SS.Inactive (USB 3.2 10.14.2.6).
pub fn needs_warm_reset(status: &PortStatus) -> bool {
    matches!(
        link_state(status),
        link::POLLING | link::COMPLIANCE | link::INACTIVE
    )
}

/// Whether a warm reset finished (C_BH_PORT_RESET).
pub fn warm_reset_done(status: &PortStatus) -> bool {
    status.change & (1 << 5) != 0
}

/// Whether a port is in U0 and enabled: a SuperSpeed device to set up.
pub fn ready(status: &PortStatus) -> bool {
    status.connected() && status.enabled() && link_state(status) == link::U0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A four-port hub as USB 3.2 table 10-3 lays it out: 100 ms to power
    /// good, no removable ports.
    const FOUR: [u8; 12] = [12, 0x2A, 4, 0x09, 0, 50, 0, 0, 0, 0, 0, 0];

    #[test]
    fn a_super_speed_hub_descriptor_parses() {
        let hub = SsHubDescriptor::parse(&FOUR).unwrap();
        assert_eq!((hub.ports, hub.power_good_ms), (4, 100));
        let mut fifteen = FOUR;
        fifteen[2] = 15;
        assert_eq!(SsHubDescriptor::parse(&fifteen).unwrap().ports, 15);
        // Bytes past the twelve are not read.
        let mut long = FOUR.to_vec();
        long.extend([0xFF; 4]);
        assert!(SsHubDescriptor::parse(&long).is_ok());
    }

    #[test]
    fn a_short_empty_too_wide_or_usb_2_descriptor_is_refused() {
        for cut in 0..12 {
            assert_eq!(
                SsHubDescriptor::parse(&FOUR[..cut]),
                Err(Error::BadDescriptor),
                "{cut}"
            );
        }
        let mut short_length = FOUR;
        short_length[0] = 9;
        assert_eq!(
            SsHubDescriptor::parse(&short_length),
            Err(Error::BadDescriptor)
        );
        for ports in [0u8, 16, 255] {
            let mut bad = FOUR;
            bad[2] = ports;
            assert_eq!(
                SsHubDescriptor::parse(&bad),
                Err(Error::BadDescriptor),
                "{ports}"
            );
        }
        // A USB 2 hub descriptor, padded to twelve bytes.
        let usb2 = [12, 0x29, 4, 0x0A, 0, 1, 0, 0xFF, 0xFF, 0, 0, 0];
        assert_eq!(SsHubDescriptor::parse(&usb2), Err(Error::BadDescriptor));
    }

    #[test]
    fn super_speed_hub_requests_encode() {
        assert_eq!(get_ss_hub_descriptor(), [0xA0, 6, 0, 0x2A, 0, 0, 12, 0]);
        assert_eq!(set_hub_depth(0), [0x20, 12, 0, 0, 0, 0, 0, 0]);
        assert_eq!(set_hub_depth(4), [0x20, 12, 4, 0, 0, 0, 0, 0]);
        assert_eq!(
            descriptor::set_port_feature(3, BH_PORT_RESET),
            [0x23, 3, 28, 0, 3, 0, 0, 0]
        );
    }

    #[test]
    fn a_super_speed_port_status_reads_its_link_and_resets() {
        // Connected, enabled, U0, powered (bit 9).
        let up = PortStatus::parse(&[0x03, 0x02, 0, 0]).unwrap();
        assert_eq!(link_state(&up), link::U0);
        assert!(ready(&up) && !needs_warm_reset(&up));
        for (state, warm) in [
            (link::POLLING, true),
            (link::COMPLIANCE, true),
            (link::INACTIVE, true),
            (link::RX_DETECT, false),
            (link::U3, false),
            (link::RECOVERY, false),
        ] {
            let status = PortStatus {
                status: 0x0201 | (u16::from(state) << 5),
                change: 0,
            };
            assert_eq!(link_state(&status), state);
            assert_eq!(needs_warm_reset(&status), warm, "{state:#x}");
            assert!(!ready(&status));
        }
        let warm = PortStatus {
            status: 0,
            change: 1 << 5,
        };
        assert!(warm_reset_done(&warm) && !warm.reset_done());
    }

    #[test]
    fn each_kind_of_hub_clears_its_own_change_bits() {
        let features = |ss| {
            changes(ss)
                .iter()
                .map(|&(_, f)| f)
                .collect::<std::vec::Vec<_>>()
        };
        assert_eq!(features(true), [16, 19, 20, 29, 25, 26]);
        assert_eq!(features(false), [16, 17, 18, 19, 20]);
        // Each bit is cleared by its own feature, in bit order.
        assert!(changes(true).windows(2).all(|w| w[0].0 < w[1].0));
    }
}
