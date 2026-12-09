//! Slot and endpoint contexts, and the input context the driver hands the
//! controller with Address Device, Evaluate Context and Configure Endpoint.
//! Each context's fields fit in its first eight dwords; with CSZ set a context is
//! 64 bytes and the rest is padding.

/// The eight meaningful dwords of one context.
pub type Dwords = [u32; 8];

/// Endpoint types in an endpoint context.
pub const BULK_OUT: u8 = 2;
pub const CONTROL: u8 = 4;
pub const BULK_IN: u8 = 6;
pub const INTERRUPT_IN: u8 = 7;
/// The Average TRB Length xHCI 4.14.1.1 suggests for a bulk endpoint.
const BULK_AVERAGE: u32 = 3072;

/// Byte offset of the context for device context index `dci` (0 is the slot)
/// inside an input context, which starts with the input control context.
pub fn input_offset(dci: u8, context_bytes: usize) -> usize {
    (usize::from(dci) + 1) * context_bytes
}

/// Byte offset of `dci`'s context in the output device context.
pub fn output_offset(dci: u8, context_bytes: usize) -> usize {
    usize::from(dci) * context_bytes
}

/// The Device Context Index of an endpoint: 1 for the control endpoint,
/// `2n + 1` for IN endpoint n and `2n` for OUT endpoint n.
pub fn dci(endpoint_address: u8) -> u8 {
    let number = endpoint_address & 0xF;
    match number {
        0 => 1,
        _ => number * 2 + u8::from(endpoint_address & 0x80 != 0),
    }
}

/// The address of the endpoint at a non-control `dci`: [`dci`] undone.
pub fn endpoint_address(dci: u8) -> u8 {
    (dci >> 1) | ((dci & 1) << 7)
}

/// The input control context: which contexts the command adds (bit `dci`;
/// bit 0 is the slot).
pub fn input_control(add: u32) -> Dwords {
    [0, add, 0, 0, 0, 0, 0, 0]
}

/// A slot context for a device on root port `port` at `speed` whose highest
/// context is `last_dci`.
pub fn slot(speed: u8, port: u8, last_dci: u8) -> Dwords {
    let path = Path {
        root_port: port,
        ..Path::default()
    };
    slot_at(speed, &path, last_dci, None)
}

/// Where a device sits: on a root port, or behind hubs (xHCI 4.3.3, 6.2.2).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Path {
    /// The root port the chain of hubs starts at, or the device is on.
    pub root_port: u8,
    /// The route string: one nibble for the port on each hub on the way, the
    /// tier-1 hub's first. 0 for a device on a root port.
    pub route: u32,
    /// For a low- or full-speed device behind a high-speed hub: that hub's slot
    /// and the port the device is on, which name its transaction translator.
    pub translator: Option<(u8, u8)>,
}

/// What a hub's slot context adds (xHCI 6.2.2): it is a hub, with `ports`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hub {
    pub ports: u8,
    /// The hub's transaction translator think time, from its descriptor.
    pub think_time: u8,
}

/// The slot context of a device at `path` and `speed`, highest context
/// `last_dci`; `hub` is set once the device is known to be a hub.
pub fn slot_at(speed: u8, path: &Path, last_dci: u8, hub: Option<Hub>) -> Dwords {
    let mut slot = [0; 8];
    slot[0] = (path.route & 0xF_FFFF) | (u32::from(speed) << 20) | (u32::from(last_dci) << 27);
    slot[1] = u32::from(path.root_port) << 16;
    if let Some(hub) = hub {
        // Hub; MTT stays 0, as a single transaction translator is all the
        // driver's hubs use.
        slot[0] |= 1 << 26;
        slot[1] |= u32::from(hub.ports) << 24;
        slot[2] |= u32::from(hub.think_time & 0x3) << 16;
    }
    if let Some((hub_slot, port)) = path.translator {
        slot[2] |= u32::from(hub_slot) | (u32::from(port) << 8);
    }
    slot
}

/// The device address the controller gave the slot, from its output slot
/// context's fourth dword.
pub fn device_address(slot_dword3: u32) -> u8 {
    slot_dword3 as u8
}

/// What an endpoint context says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub kind: u8,
    pub max_packet: u16,
    /// The service interval as 125 us times 2 to this power; 0 for control.
    pub interval: u8,
    /// The transfer ring's physical address.
    pub ring: u64,
    /// The ring's first cycle state.
    pub cycle: bool,
    /// For a SuperSpeed bulk endpoint, the packets in a burst less one.
    pub burst: u8,
}

impl Endpoint {
    pub fn control(max_packet: u16, ring: u64) -> Self {
        Self {
            kind: CONTROL,
            max_packet,
            interval: 0,
            ring,
            cycle: true,
            burst: 0,
        }
    }

    /// A bulk endpoint, IN or OUT, with its ring at `ring`.
    pub fn bulk(input: bool, max_packet: u16, burst: u8, ring: u64) -> Self {
        Self {
            kind: if input { BULK_IN } else { BULK_OUT },
            max_packet,
            interval: 0,
            ring,
            cycle: true,
            burst,
        }
    }

    pub fn interrupt_in(max_packet: u16, interval: u8, ring: u64) -> Self {
        Self {
            kind: INTERRUPT_IN,
            max_packet,
            interval,
            ring,
            cycle: true,
            burst: 0,
        }
    }

    pub fn dwords(&self) -> Dwords {
        // Three retries on errors (CErr), as every driver does.
        const ERROR_COUNT: u32 = 3 << 1;
        let mut ep = [0; 8];
        let periodic = self.kind == INTERRUPT_IN;
        // Max ESIT Payload: one packet per interval for an interrupt endpoint.
        let esit = if periodic {
            u32::from(self.max_packet)
        } else {
            0
        };
        ep[0] = u32::from(self.interval) << 16;
        ep[1] = ERROR_COUNT
            | (u32::from(self.kind) << 3)
            | (u32::from(self.burst) << 8)
            | (u32::from(self.max_packet) << 16);
        let pointer = self.ring | u64::from(self.cycle);
        ep[2] = pointer as u32;
        ep[3] = (pointer >> 32) as u32;
        // Average TRB length: 8 bytes for control, a packet for interrupt,
        // 3 KiB for bulk.
        let average = match self.kind {
            CONTROL => 8,
            BULK_IN | BULK_OUT => BULK_AVERAGE,
            _ => esit,
        };
        ep[4] = average | (esit << 16);
        ep
    }
}

/// The endpoint context's Interval for an interrupt endpoint's `bInterval` at
/// `speed`: full and low speed give milliseconds (1 to 255), high and super
/// speed give 2 to the power `bInterval - 1` microframes.
pub fn interrupt_interval(speed: u8, b_interval: u8) -> u8 {
    use crate::regs::speed::{FULL, LOW};
    match speed {
        FULL | LOW => {
            // Eight 125 us units per millisecond; the largest power of two that
            // does not exceed the interval, between 1 ms (3) and 128 ms (10).
            let frames = u32::from(b_interval.max(1)) * 8;
            (31 - frames.leading_zeros()).clamp(3, 10) as u8
        }
        _ => b_interval.clamp(1, 16) - 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::regs::speed;

    #[test]
    fn device_context_indexes_follow_the_endpoint_address() {
        assert_eq!(dci(0x00), 1);
        assert_eq!(dci(0x81), 3);
        assert_eq!(dci(0x01), 2);
        assert_eq!(dci(0x82), 5);
        assert_eq!(dci(0x8F), 31);
        for address in [0x01, 0x81, 0x82, 0x0F, 0x8F] {
            assert_eq!(endpoint_address(dci(address)), address);
        }
    }

    #[test]
    fn contexts_sit_at_their_index_in_both_sizes() {
        assert_eq!(input_offset(0, 32), 32);
        assert_eq!(input_offset(1, 32), 64);
        assert_eq!(input_offset(3, 64), 256);
        assert_eq!(output_offset(0, 32), 0);
        assert_eq!(output_offset(3, 32), 96);
    }

    #[test]
    fn slot_contexts_carry_speed_port_and_entries() {
        let slot = slot(speed::FULL, 5, 3);
        assert_eq!(slot[0], (1 << 20) | (3 << 27));
        assert_eq!(slot[1], 5 << 16);
        assert_eq!(device_address(0x0800_0002), 2);
    }

    #[test]
    fn a_control_endpoint_context() {
        let ep = Endpoint::control(8, 0x4000).dwords();
        assert_eq!(ep[0], 0);
        assert_eq!(ep[1], (3 << 1) | (4 << 3) | (8 << 16));
        assert_eq!(ep[2], 0x4001);
        assert_eq!(ep[3], 0);
        assert_eq!(ep[4], 8);
    }

    #[test]
    fn an_interrupt_endpoint_context() {
        let ep = Endpoint::interrupt_in(4, 6, 0x1_0000_5000).dwords();
        assert_eq!(ep[0], 6 << 16);
        assert_eq!(ep[1], (3 << 1) | (7 << 3) | (4 << 16));
        assert_eq!(ep[2], 0x5001);
        assert_eq!(ep[3], 1);
        assert_eq!(ep[4], 4 | (4 << 16));
    }

    #[test]
    fn interrupt_intervals_convert_per_speed() {
        // Full speed, 10 ms: 80 units, so 64 (2^6) = 8 ms.
        assert_eq!(interrupt_interval(speed::FULL, 10), 6);
        assert_eq!(interrupt_interval(speed::LOW, 1), 3);
        assert_eq!(interrupt_interval(speed::FULL, 255), 10);
        assert_eq!(interrupt_interval(speed::FULL, 0), 3);
        // High speed: 2^(4-1) microframes.
        assert_eq!(interrupt_interval(speed::HIGH, 4), 3);
        assert_eq!(interrupt_interval(speed::SUPER, 0), 0);
        assert_eq!(interrupt_interval(speed::HIGH, 20), 15);
    }

    #[test]
    fn a_slot_context_behind_a_hub_has_its_route_and_translator() {
        let path = Path {
            root_port: 2,
            route: 0x12,
            translator: Some((5, 3)),
        };
        let dwords = slot_at(speed::FULL, &path, 3, None);
        assert_eq!(dwords[0], 0x12 | (1 << 20) | (3 << 27));
        assert_eq!(dwords[1], 2 << 16);
        assert_eq!(dwords[2], 5 | (3 << 8));
        // The hub's own context: the Hub bit, its ports and think time.
        let hub = slot_at(
            speed::HIGH,
            &Path {
                root_port: 1,
                ..Path::default()
            },
            1,
            Some(Hub {
                ports: 4,
                think_time: 1,
            }),
        );
        assert_eq!(hub[0], (3 << 20) | (1 << 26) | (1 << 27));
        assert_eq!(hub[1], (1 << 16) | (4 << 24));
        assert_eq!(hub[2], 1 << 16);
        // A device on a root port is what `slot` always made.
        assert_eq!(
            slot(speed::HIGH, 1, 1),
            slot_at(
                speed::HIGH,
                &Path {
                    root_port: 1,
                    ..Path::default()
                },
                1,
                None
            )
        );
    }
}
