//! USB mass storage, the xHCI side (plan 6.4 H-3): finding a Bulk-Only
//! interface in a configuration, sizing its bulk endpoints by speed, cutting a
//! transfer into TRBs at 64 KiB boundaries, and [`BulkOnly`], the bytes-in,
//! bytes-out face a stick shows a protocol layer. The protocol itself (the
//! CBW, CSW and SCSI commands, reset recovery) is not here: a sans-IO machine
//! such as `kaiscsi` builds and checks the bytes and drives a `BulkOnly`, so
//! this crate does not depend on it.
//!
//! Written from the USB Mass Storage Class Bulk-Only Transport 1.0, USB 2.0
//! chapter 9 and USB 3.2 section 9.6.7 (the SuperSpeed endpoint companion).

use crate::Error;
use crate::descriptor::{CONFIGURATION_BYTES, ENDPOINT, INTERFACE, configuration_length};
use crate::regs::speed;

/// The mass storage class, its SCSI transparent subclass and its Bulk-Only
/// protocol: the one kind of stick the driver binds.
pub const CLASS: u8 = 8;
pub const SUBCLASS_SCSI: u8 = 6;
pub const PROTOCOL_BULK_ONLY: u8 = 0x50;
/// The SuperSpeed endpoint companion descriptor, which follows each endpoint
/// of a SuperSpeed device and gives its burst.
pub const SS_COMPANION: u8 = 0x30;

/// No Normal TRB's buffer may cross a 64 KiB boundary (xHCI 6.4.1).
pub const TRB_SPAN: u64 = 64 * 1024;
/// The most bursts an endpoint context takes (bMaxBurst is 0 to 15).
pub const MAX_BURST: u8 = 15;

/// One bulk endpoint as the device describes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BulkEndpoint {
    pub address: u8,
    /// wMaxPacketSize as described; [`packet_size`] gives what is used.
    pub max_packet: u16,
    /// Packets in a burst less one, from the SuperSpeed companion; 0 without.
    pub burst: u8,
}

/// A Bulk-Only mass storage interface with its two bulk endpoints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Interface {
    pub number: u8,
    pub bulk_in: BulkEndpoint,
    pub bulk_out: BulkEndpoint,
}

/// The first Bulk-Only interface (alternate setting 0) with a bulk IN and a
/// bulk OUT endpoint in the configuration `bytes`, or None. A walk that runs
/// past the end, or a descriptor shorter than its kind, ends with None: a
/// device that describes itself badly is not bound.
pub fn find(bytes: &[u8]) -> Option<Interface> {
    let total = usize::from(configuration_length(bytes).ok()?).min(bytes.len());
    if total < usize::from(CONFIGURATION_BYTES) {
        return None;
    }
    let mut current: Option<(u8, Option<BulkEndpoint>, Option<BulkEndpoint>)> = None;
    // The endpoint a SuperSpeed companion right after it belongs to.
    let mut last: Option<u8> = None;
    let mut at = 0;
    while at + 2 <= total {
        let len = usize::from(bytes[at]);
        if len < 2 || at + len > total {
            return None;
        }
        let body = &bytes[at..at + len];
        match body[1] {
            INTERFACE if len >= 9 => {
                if let Some(found) = whole(current) {
                    return Some(found);
                }
                let bot = body[3] == 0
                    && body[5] == CLASS
                    && body[6] == SUBCLASS_SCSI
                    && body[7] == PROTOCOL_BULK_ONLY;
                current = bot.then_some((body[2], None, None));
                last = None;
            }
            ENDPOINT if len >= 7 => {
                last = None;
                let address = body[2];
                // A max packet of 0 moves nothing: such an endpoint is no
                // bulk endpoint to use.
                let packet = u16::from_le_bytes([body[4], body[5]]) & 0x7FF;
                // Bits 6:4 of an endpoint address are reserved: an address
                // with them set is no endpoint (and would reach
                // CLEAR_FEATURE's wIndex).
                let bulk =
                    body[3] & 0x3 == 2 && address & 0xF != 0 && address & 0x70 == 0 && packet != 0;
                if let Some((_, bulk_in, bulk_out)) = current.as_mut().filter(|_| bulk) {
                    let endpoint = BulkEndpoint {
                        address,
                        max_packet: packet,
                        burst: 0,
                    };
                    let side = match address & 0x80 != 0 {
                        true => bulk_in,
                        false => bulk_out,
                    };
                    if side.is_none() {
                        *side = Some(endpoint);
                        last = Some(address);
                    }
                }
            }
            SS_COMPANION if len >= 6 => {
                if let (Some(address), Some((_, bulk_in, bulk_out))) = (last, current.as_mut()) {
                    let burst = body[2].min(MAX_BURST);
                    for endpoint in [bulk_in, bulk_out].into_iter().flatten() {
                        if endpoint.address == address {
                            endpoint.burst = burst;
                        }
                    }
                }
                last = None;
            }
            _ => {}
        }
        at += len;
    }
    whole(current)
}

fn whole(found: Option<(u8, Option<BulkEndpoint>, Option<BulkEndpoint>)>) -> Option<Interface> {
    match found {
        Some((number, Some(bulk_in), Some(bulk_out))) => Some(Interface {
            number,
            bulk_in,
            bulk_out,
        }),
        _ => None,
    }
}

/// The packet size a bulk endpoint gets at `speed` (USB 2.0 5.8.3, USB 3.2
/// 9.6.6): what it describes when that is a power of two from 8 up to the
/// speed's size (64 at full speed, 512 at high speed, 1024 at SuperSpeed),
/// else the speed's size. A smaller packet a device describes is the one it
/// sends, so it is the one the controller must expect. A low-speed device
/// has no bulk endpoints: None.
pub fn packet_size(speed: u8, described: u16) -> Option<u16> {
    let most = match speed {
        speed::LOW => return None,
        speed::FULL => 64,
        speed::HIGH => 512,
        _ => 1024,
    };
    Some(match described {
        8..=1024 if described.is_power_of_two() && described <= most => described,
        _ => most,
    })
}

/// The pieces a transfer of `len` bytes at `phys` is cut into: none crosses
/// a 64 KiB boundary, and each is at most 64 KiB.
pub fn pieces(phys: u64, len: usize) -> impl Iterator<Item = (u64, u32)> {
    let end = phys + len as u64;
    let mut at = phys;
    core::iter::from_fn(move || {
        if at >= end {
            return None;
        }
        let boundary = (at / TRB_SPAN + 1) * TRB_SPAN;
        let next = boundary.min(end);
        let piece = (at, (next - at) as u32);
        at = next;
        Some(piece)
    })
}

/// The TD Size of a TRB (xHCI 4.11.2.4): packets left in the TD after it, at
/// most 31; 0 for the last.
pub fn td_size(after: usize, max_packet: u16) -> u32 {
    (after.div_ceil(usize::from(max_packet.max(1)))).min(31) as u32
}

/// Which bulk endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pipe {
    /// Device to host.
    In,
    /// Host to device.
    Out,
}

/// How a bulk transfer or a class request ended, short of an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Moved {
    /// The bytes that moved before it ended.
    pub bytes: usize,
    /// The device stalled it. For a bulk pipe the halt is already cleared,
    /// on the host and on the device, so the next transfer can go.
    pub stalled: bool,
}

/// A Bulk-Only stick as a protocol layer drives it: bytes out, bytes in,
/// the class requests, and clearing a halt. Each call waits for what it
/// moves. The bulk timeout (10 s, or the host's
/// [`crate::Controller::set_bulk_timeout`]) bounds each TD: a send or receive
/// longer than the driver's 256 KiB bounce buffer is several TDs, each with
/// its own. A class request and the commands a recovery runs are bounded by
/// the controller's command timeout (1 s each).
///
/// Errors are named: [`Error::Timeout`] (the transfer was abandoned and the
/// endpoint can be used again), [`Error::Completion`] (babble, a transaction
/// error and the like; the endpoint was reset and is usable again),
/// [`Error::BadEvent`] (the controller reported something not asked for; the
/// transfer was abandoned), [`Error::Detached`] (the stick is gone: stop).
pub trait BulkOnly {
    /// The interface number, for the class requests' wIndex.
    fn interface(&self) -> u8;

    /// Sends `data` on the bulk OUT endpoint.
    fn send(&mut self, data: &[u8]) -> Result<Moved, Error>;

    /// Reads up to `buffer.len()` bytes from the bulk IN endpoint; a short
    /// packet ends the read.
    fn receive(&mut self, buffer: &mut [u8]) -> Result<Moved, Error>;

    /// A class request to the interface on the control endpoint, such as
    /// Bulk-Only Mass Storage Reset or Get Max LUN. A read lands in `data`
    /// (as much as fits). Any other kind of request is refused with
    /// [`Error::Unsupported`].
    fn class(&mut self, setup: [u8; 8], data: &mut [u8]) -> Result<Moved, Error>;

    /// Clears `pipe`'s halt on the host (Reset Endpoint and Set TR Dequeue
    /// for a halted endpoint; otherwise a fresh endpoint context, so its data
    /// toggle starts over) and on the device (CLEAR_FEATURE(ENDPOINT_HALT)).
    fn clear_halt(&mut self, pipe: Pipe) -> Result<(), Error>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    /// A stick as a SuperSpeed one describes itself: an interface, then each
    /// bulk endpoint with its companion.
    fn stick(speed_bytes: [u8; 2], companion: bool) -> Vec<u8> {
        let mut bytes = std::vec![9, 2, 0, 0, 1, 1, 0, 0x80, 50];
        bytes.extend([9, 4, 0, 0, 2, CLASS, SUBCLASS_SCSI, PROTOCOL_BULK_ONLY, 0]);
        for address in [0x81, 0x02] {
            bytes.extend([7, 5, address, 2, speed_bytes[0], speed_bytes[1], 0]);
            if companion {
                bytes.extend([6, SS_COMPANION, 3 + u8::from(address == 0x02), 0, 0, 0]);
            }
        }
        let total = bytes.len() as u16;
        bytes[2..4].copy_from_slice(&total.to_le_bytes());
        bytes
    }

    #[test]
    fn a_bulk_only_interface_and_its_endpoints_are_found() {
        let found = find(&stick([0, 2], false)).expect("a stick");
        assert_eq!(found.number, 0);
        assert_eq!(found.bulk_in.address, 0x81);
        assert_eq!(found.bulk_out.address, 0x02);
        assert_eq!((found.bulk_in.max_packet, found.bulk_in.burst), (512, 0));
    }

    #[test]
    fn the_superspeed_companion_gives_each_endpoint_its_burst() {
        let found = find(&stick([0, 4], true)).expect("a stick");
        assert_eq!((found.bulk_in.burst, found.bulk_out.burst), (3, 4));
        let mut bytes = stick([0, 4], true);
        // A companion asking for more than the context takes is capped.
        bytes[27] = 200;
        assert_eq!(find(&bytes).unwrap().bulk_in.burst, MAX_BURST);
    }

    #[test]
    fn the_descriptor_fixture_with_only_bulk_in_is_not_bound() {
        // descriptor.rs's fixture: a mass storage interface with a bulk IN
        // and no bulk OUT, then a HID interface.
        let bytes = [
            9, 2, 57, 0, 2, 1, 0, 0x80, 50, //
            9, 4, 0, 0, 1, 8, 6, 0x50, 0, //
            7, 5, 0x81, 2, 0, 2, 0, //
            9, 4, 1, 0, 2, 3, 0, 0, 0, //
            9, 0x21, 0x11, 0x01, 0, 1, 0x22, 74, 0, //
            7, 5, 0x02, 3, 8, 0, 10, //
            7, 5, 0x83, 3, 6, 0, 10,
        ];
        assert_eq!(find(&bytes), None);
    }

    #[test]
    fn other_protocols_alternate_settings_and_broken_walks_are_not_bound() {
        let mut bytes = stick([0, 2], false);
        bytes[16] = 0x62; // UAS, not Bulk-Only
        assert_eq!(find(&bytes), None);
        let mut bytes = stick([0, 2], false);
        bytes[12] = 1; // alternate setting 1
        assert_eq!(find(&bytes), None);
        let mut bytes = stick([0, 2], false);
        bytes[18] = 40; // an endpoint running past the end
        assert_eq!(find(&bytes), None);
        let mut bytes = stick([0, 2], false);
        bytes[18] = 0; // a descriptor of length 0
        assert_eq!(find(&bytes), None);
        // A bulk IN of max packet 0 is passed over.
        assert_eq!(find(&stick([0, 0], false)), None);
        // So is an address with its reserved bits set.
        let mut bytes = stick([0, 2], false);
        bytes[20] = 0x91;
        assert_eq!(find(&bytes), None);
        assert_eq!(find(&[9, 2, 9, 0, 0, 1, 0, 0, 0]), None);
        assert_eq!(find(&[]), None);
    }

    #[test]
    fn packet_sizes_follow_the_speed_not_the_device() {
        assert_eq!(packet_size(speed::FULL, 32), Some(32));
        assert_eq!(packet_size(speed::FULL, 512), Some(64));
        assert_eq!(packet_size(speed::FULL, 0), Some(64));
        assert_eq!(packet_size(speed::HIGH, 64), Some(64), "smaller and valid");
        assert_eq!(
            packet_size(speed::HIGH, 1024),
            Some(512),
            "past high speed's"
        );
        assert_eq!(packet_size(speed::HIGH, 500), Some(512), "no power of two");
        assert_eq!(packet_size(speed::HIGH, 4), Some(512), "under 8");
        assert_eq!(packet_size(speed::SUPER, 512), Some(512));
        assert_eq!(packet_size(speed::SUPER, 1024), Some(1024));
        assert_eq!(packet_size(5, 0), Some(1024));
        assert_eq!(packet_size(speed::LOW, 8), None);
    }

    #[test]
    fn pieces_never_cross_64k() {
        let start = 0x1_0000_F000u64;
        let all: Vec<_> = pieces(start, 200 * 1024).collect();
        assert_eq!(all[0], (start, 0x1000));
        assert!(all.iter().all(|&(at, len)| {
            len > 0 && len as u64 <= TRB_SPAN && at / TRB_SPAN == (at + len as u64 - 1) / TRB_SPAN
        }));
        assert_eq!(all.iter().map(|p| p.1 as usize).sum::<usize>(), 200 * 1024);
        assert_eq!(all.len(), 5);
        assert_eq!(pieces(0x2_0000, 64 * 1024).count(), 1);
        assert_eq!(pieces(0x2_0000, 0).count(), 0);
    }

    #[test]
    fn td_size_counts_the_packets_left() {
        assert_eq!(td_size(0, 512), 0);
        assert_eq!(td_size(1, 512), 1);
        assert_eq!(td_size(1024, 512), 2);
        assert_eq!(td_size(1 << 20, 512), 31);
        assert_eq!(td_size(100, 0), 31);
    }
}
