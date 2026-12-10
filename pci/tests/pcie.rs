//! The PCI Express capability: an NVMe drive's, a root port with a slot, a
//! version 1 one, one read from configuration space, and every way its
//! bytes can be wrong; each kind of function sized by the registers it has.

use pci::pcie::{
    CAP_PCIE, Link, Pcie, PcieError, PortType, Speed, Two, V1_BYTES, V2_BYTES, Width, decode, read,
};
use pci::{ConfigRegionAccess, PciAddress};
use std::cell::RefCell;

/// A version-`version` capability of `port`, with the link capabilities and
/// status given; everything else as an NVMe drive has it.
fn capability(version: u8, port: u8, link_caps: u32, link_status: u16) -> Vec<u8> {
    let mut b = vec![0u8; V2_BYTES];
    b[0] = CAP_PCIE;
    b[1] = 0x00;
    b[2..4].copy_from_slice(&(u16::from(version) | u16::from(port) << 4).to_le_bytes());
    // Device: 512 B payload supported, FLR; control: 256 B payload, 512 B reads.
    b[4..8].copy_from_slice(&(2u32 | 1 << 28).to_le_bytes());
    b[8..10].copy_from_slice(&(1u16 << 5 | 2 << 12).to_le_bytes());
    b[0x0C..0x10].copy_from_slice(&link_caps.to_le_bytes());
    b[0x12..0x14].copy_from_slice(&link_status.to_le_bytes());
    // Version 2: 2.5 to 16 GT/s supported, target 16 GT/s.
    b[0x2C..0x30].copy_from_slice(&0b1_1110u32.to_le_bytes());
    b[0x30..0x32].copy_from_slice(&4u16.to_le_bytes());
    b
}

/// A version-`version` root port with a slot: the one kind of function that
/// has every register of its version.
fn slotted_root_port(version: u8) -> Vec<u8> {
    let mut b = capability(version, 4, caps(4, 4, 0), status(3, 4));
    b[3] |= 1;
    b
}

/// Link capabilities: `speed` code, `width` lanes, DLL reporting, port `n`.
fn caps(speed: u32, width: u32, n: u32) -> u32 {
    speed | width << 4 | 1 << 20 | n << 24
}

/// Link status: `speed` code, `width` lanes, DLL active.
fn status(speed: u16, width: u16) -> u16 {
    speed | width << 4 | 1 << 13
}

fn link(pcie: &Pcie) -> Link {
    pcie.link.expect("a link")
}

#[test]
fn an_nvme_drive_at_half_speed_reads_and_shows_its_link() {
    // x4 at 8 GT/s on a link that can do x4 at 16 GT/s.
    let pcie = decode(&capability(2, 0, caps(4, 4, 0), status(3, 4))).unwrap();
    assert_eq!((pcie.version, pcie.port), (2, PortType::Endpoint));
    assert_eq!(pcie.device.max_payload_supported, Some(512));
    assert_eq!(pcie.device.max_payload, Some(256));
    assert_eq!(pcie.device.max_read_request, Some(512));
    assert!(pcie.device.flr);
    let link = link(&pcie);
    assert_eq!((link.speed, link.width), (Speed(3), Width(4)));
    assert!(link.dll_active && link.dll_reporting && !link.training);
    assert!(link.degraded() && !link.over_capability());
    assert_eq!(std::format!("{link}"), "x4 at 8 GT/s of x4 at 16 GT/s");
    let two = pcie.two.unwrap();
    assert_eq!(two.target_speed, Speed(4));
    assert!(two.supports(Speed(1)) && two.supports(Speed(4)) && !two.supports(Speed(5)));
    assert!(!two.supports(Speed(0)) && !two.supports(Speed(9)));
    assert_eq!(pcie.slot, None, "an endpoint has no slot");
}

#[test]
fn every_speed_and_width_the_spec_gives_is_named() {
    for (code, text) in [
        (1, "2.5 GT/s"),
        (2, "5 GT/s"),
        (3, "8 GT/s"),
        (4, "16 GT/s"),
        (5, "32 GT/s"),
        (6, "64 GT/s"),
    ] {
        assert_eq!(std::format!("{}", Speed(code)), text);
    }
    for lanes in [1, 2, 4, 8, 12, 16, 32] {
        assert!(Width(lanes).valid());
        assert_eq!(std::format!("{}", Width(lanes)), std::format!("x{lanes}"));
    }
}

#[test]
fn a_speed_code_of_0_or_7_and_a_width_of_0_or_33_are_kept_as_unknown() {
    for speed in [0u16, 7, 15] {
        let pcie = decode(&capability(2, 0, caps(4, 4, 0), status(speed, 4))).unwrap();
        let link = link(&pcie);
        assert_eq!(link.speed.tenths(), None);
        assert!(!link.over_capability(), "unknown is not past it");
        let line = std::format!("{link}");
        assert!(
            line.starts_with(&std::format!("x4 at speed code {speed} of")),
            "{line}"
        );
    }
    for width in [0u16, 33, 63] {
        let pcie = decode(&capability(2, 0, caps(4, 4, 0), status(3, width))).unwrap();
        let link = link(&pcie);
        assert!(!link.width.valid());
        assert!(!link.over_capability());
        assert!(std::format!("{link}").starts_with(&std::format!("width code {width} at")));
    }
    // In the capability too (version 1: no Supported Link Speeds Vector to
    // stand in for it).
    let pcie = decode(&capability(1, 0, caps(7, 0, 0), status(3, 4))).unwrap();
    assert_eq!(
        std::format!("{}", link(&pcie)),
        "x4 at 8 GT/s of width code 0 at speed code 7"
    );
}

#[test]
fn a_link_status_past_its_capability_is_flagged() {
    for (speed, width) in [(5, 4), (4, 8), (6, 16)] {
        let pcie = decode(&capability(2, 0, caps(4, 4, 0), status(speed, width))).unwrap();
        let link = link(&pcie);
        assert!(link.over_capability(), "{speed} {width}");
        assert!(std::format!("{link}").ends_with(", past its capability"));
    }
    let training = decode(&capability(2, 0, caps(4, 4, 0), status(1, 1) | 1 << 11)).unwrap();
    assert!(std::format!("{}", link(&training)).ends_with(", training"));
}

#[test]
fn a_root_port_s_slot_is_read_and_an_endpoint_s_is_not() {
    let mut bytes = capability(2, 4, caps(5, 16, 3), status(5, 16));
    // Slot implemented; hot-plug, surprise, power controller and indicator,
    // slot number 7.
    bytes[3] |= 1;
    let slot_caps: u32 = 1 << 1 | 1 << 4 | 1 << 5 | 1 << 6 | 7 << 19;
    bytes[0x14..0x18].copy_from_slice(&slot_caps.to_le_bytes());
    // Each second register its own value: Link Control 2 (target 16 GT/s,
    // selectable de-emphasis), Link Status 2 (equalization done), Slot
    // Capabilities 2 (in-band presence detect can be disabled).
    bytes[0x30..0x32].copy_from_slice(&0x0024u16.to_le_bytes());
    bytes[0x32..0x34].copy_from_slice(&0x001Fu16.to_le_bytes());
    bytes[0x34..0x38].copy_from_slice(&1u32.to_le_bytes());
    let pcie = decode(&bytes).unwrap();
    assert_eq!(pcie.port, PortType::RootPort);
    assert_eq!(link(&pcie).port_number, 3);
    let slot = pcie.slot.unwrap();
    assert!(slot.hot_plug && slot.hot_plug_surprise && slot.power_controller);
    assert!(slot.power_indicator && !slot.attention_button && !slot.mrl_sensor);
    assert_eq!(slot.number, 7);
    let two = pcie.two.unwrap();
    assert_eq!(
        (two.target_speed, two.link_status, two.slot_capabilities),
        (Speed(4), 0x1F, 1)
    );
    // The same bit on an endpoint means nothing.
    bytes[2..4].copy_from_slice(&(2u16 | 1 << 8).to_le_bytes());
    assert_eq!(decode(&bytes).unwrap().slot, None);
    assert_eq!(decode(&bytes).unwrap().two.unwrap().slot_capabilities, 0);
    // Nor without the bit on a root port.
    bytes[2..4].copy_from_slice(&(2u16 | 4 << 4).to_le_bytes());
    assert_eq!(decode(&bytes).unwrap().slot, None);
    assert_eq!(decode(&bytes).unwrap().two.unwrap().slot_capabilities, 0);
}

#[test]
fn port_types_and_reserved_ones() {
    for (code, port, linked) in [
        (0, PortType::Endpoint, true),
        (1, PortType::LegacyEndpoint, true),
        (4, PortType::RootPort, true),
        (5, PortType::UpstreamSwitch, true),
        (6, PortType::DownstreamSwitch, true),
        (7, PortType::PcieToPciBridge, true),
        (8, PortType::PciToPcieBridge, true),
        (9, PortType::RootComplexEndpoint, false),
        (10, PortType::RootComplexEventCollector, false),
    ] {
        let pcie = decode(&capability(2, code, caps(1, 1, 0), status(1, 1))).unwrap();
        assert_eq!(pcie.port, port);
        assert_eq!(pcie.link.is_some(), linked, "{port:?}");
    }
    for code in [2u8, 3, 11, 15] {
        let pcie = decode(&capability(2, code, caps(1, 1, 0), status(1, 1))).unwrap();
        assert_eq!(pcie.port, PortType::Reserved(code));
        assert!(pcie.link.is_some() && pcie.slot.is_none());
    }
}

#[test]
fn a_version_1_capability_has_no_second_registers() {
    let bytes = capability(1, 0, caps(1, 1, 0), status(1, 1));
    let pcie = decode(&bytes[..V1_BYTES]).unwrap();
    assert_eq!((pcie.version, pcie.two), (1, None));
    // Its whole 0x3C bytes, if given, change nothing.
    assert_eq!(decode(&bytes).unwrap(), pcie);
    // A later version is read as 2.
    let later = decode(&capability(3, 0, caps(1, 1, 0), status(1, 1))).unwrap();
    assert_eq!(later.version, 2);
    assert!(later.two.is_some());
}

#[test]
fn a_capability_too_short_for_its_version_is_refused() {
    let v2 = slotted_root_port(2);
    for len in [4, V1_BYTES, V2_BYTES - 1] {
        assert_eq!(
            decode(&v2[..len]),
            Err(PcieError::Short {
                have: len,
                need: V2_BYTES
            }),
            "{len}"
        );
    }
    let v1 = slotted_root_port(1);
    assert_eq!(
        decode(&v1[..V1_BYTES - 1]),
        Err(PcieError::Short {
            have: V1_BYTES - 1,
            need: V1_BYTES
        })
    );
    assert_eq!(decode(&[]), Err(PcieError::Short { have: 0, need: 4 }));
    assert_eq!(decode(&v2[..3]), Err(PcieError::Short { have: 3, need: 4 }));
    let mut other = v2.clone();
    other[0] = 0x11;
    assert_eq!(decode(&other), Err(PcieError::NotPcie(0x11)));
    let mut zero = v2;
    zero[2] &= 0xF0;
    assert_eq!(decode(&zero), Err(PcieError::BadVersion(0)));
}

#[test]
fn reserved_payload_and_read_request_codes_are_none() {
    let mut bytes = capability(2, 0, caps(1, 1, 0), status(1, 1));
    bytes[4] = 7;
    bytes[8..10].copy_from_slice(&(6u16 << 5 | 7 << 12).to_le_bytes());
    let device = decode(&bytes).unwrap().device;
    assert_eq!(
        (
            device.max_payload_supported,
            device.max_payload,
            device.max_read_request
        ),
        (None, None, None)
    );
    bytes[8..10].copy_from_slice(&(5u16 << 5 | 5 << 12).to_le_bytes());
    let device = decode(&bytes).unwrap().device;
    assert_eq!(
        (device.max_payload, device.max_read_request),
        (Some(4096), Some(4096))
    );
}

#[test]
fn every_byte_value_at_every_offset_decodes_or_is_refused() {
    let base = capability(2, 4, caps(4, 4, 0), status(3, 4));
    for at in 0..V2_BYTES {
        for value in 0..=255u8 {
            let mut bytes = base.clone();
            bytes[at] = value;
            if let Ok(pcie) = decode(&bytes) {
                let _ = std::format!("{:?}", pcie);
                if let Some(link) = pcie.link {
                    let _ = std::format!("{link}");
                }
            }
        }
    }
}

/// Configuration space as 64 dwords; reads counted by offset.
struct Space {
    dwords: [u32; 64],
    reads: RefCell<Vec<u16>>,
}

impl ConfigRegionAccess for Space {
    unsafe fn read(&self, _: PciAddress, offset: u16) -> u32 {
        self.reads.borrow_mut().push(offset);
        self.dwords[usize::from(offset / 4)]
    }

    unsafe fn write(&self, _: PciAddress, _: u16, _: u32) {
        panic!("decoding never writes");
    }
}

fn space_with(at: usize, capability: &[u8]) -> Space {
    let mut bytes = [0u8; 256];
    let end = (at + capability.len()).min(256);
    bytes[at..end].copy_from_slice(&capability[..end - at]);
    let mut dwords = [0u32; 64];
    for (i, dword) in dwords.iter_mut().enumerate() {
        *dword = u32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap());
    }
    Space {
        dwords,
        reads: RefCell::new(Vec::new()),
    }
}

#[test]
fn read_takes_the_capability_from_configuration_space() {
    let at = PciAddress::new(0, 1, 0, 0);
    let bytes = capability(2, 0, caps(4, 4, 0), status(3, 4));
    let space = space_with(0x70, &bytes);
    assert_eq!(read(&space, at, 0x70), decode(&bytes));
    assert_eq!(space.reads.borrow().len(), V2_BYTES / 4);
    // Near the end of the space only what is below 0x100 is read: a version
    // 2 root port with a slot there is short.
    let space = space_with(0xE0, &slotted_root_port(2));
    assert_eq!(
        read(&space, at, 0xE0),
        Err(PcieError::Short {
            have: 0x20,
            need: V2_BYTES
        })
    );
    assert!(space.reads.borrow().iter().all(|&o| o < 0x100));
    // A version 1 capability ending at 0x100 fits.
    let v1 = capability(1, 0, caps(1, 1, 0), status(1, 1));
    let space = space_with(0xDC, &v1[..V1_BYTES]);
    assert_eq!(read(&space, at, 0xDC).unwrap().version, 1);
}

#[test]
fn read_refuses_an_offset_at_or_past_0x100_and_reads_nothing() {
    let at = PciAddress::new(0, 1, 0, 0);
    let bytes = capability(2, 0, caps(4, 4, 0), status(3, 4));
    // A capability where the masked offset would land: 0x100 would read the
    // header at 0, and 0x140 the capability at 0x40.
    for offset in [0x100u16, 0x140, 0x1FC, 0xFFFF] {
        let space = space_with(usize::from(offset & 0xFC), &bytes);
        assert_eq!(
            read(&space, at, offset),
            Err(PcieError::BadOffset(offset)),
            "{offset:#x}"
        );
        assert!(space.reads.borrow().is_empty(), "{offset:#x}");
    }
    // 0xFF is still inside: its dword at 0xFC is read, and is short.
    let space = space_with(0xFC, &bytes);
    assert!(matches!(
        read(&space, at, 0xFF),
        Err(PcieError::Short { have: 4, .. })
    ));
    assert_eq!(*space.reads.borrow(), [0xFC]);
}

#[test]
fn each_kind_of_function_needs_only_its_own_registers() {
    // (version, port type, slot bit, the bytes it needs): the device
    // registers for all, the link ones with a link, the slot ones with a
    // slot, the root ones for a root port or event collector; from version
    // 2 the second device, link and slot ones. A reserved type needs all.
    for (version, port, slot, need) in [
        (1, 9, false, 0x0C),
        (1, 0, false, 0x14),
        (1, 1, false, 0x14),
        (1, 5, false, 0x14),
        (1, 6, false, 0x14),
        (1, 7, false, 0x14),
        (1, 0, true, 0x14),
        (1, 6, true, 0x1C),
        (1, 4, false, V1_BYTES),
        (1, 10, false, V1_BYTES),
        (1, 2, false, V1_BYTES),
        (2, 9, false, 0x2C),
        (2, 10, false, 0x2C),
        (2, 0, false, 0x34),
        (2, 5, false, 0x34),
        (2, 0, true, 0x34),
        (2, 4, false, 0x34),
        (2, 6, true, V2_BYTES),
        (2, 4, true, V2_BYTES),
        (2, 11, false, V2_BYTES),
    ] {
        let mut bytes = capability(version, port, caps(4, 4, 0), status(3, 4));
        if slot {
            bytes[3] |= 1;
        }
        let case = std::format!("v{version} type {port} slot {slot}");
        assert_eq!(decode(&bytes[..need]), decode(&bytes), "{case}");
        assert!(decode(&bytes[..need]).is_ok(), "{case}");
        assert_eq!(
            decode(&bytes[..need - 1]),
            Err(PcieError::Short {
                have: need - 1,
                need
            }),
            "{case}"
        );
    }
}

#[test]
fn an_endpoint_near_the_end_of_configuration_space_is_read() {
    let at = PciAddress::new(0, 1, 0, 0);
    let mut bytes = capability(2, 0, caps(4, 4, 0), status(3, 4));
    // Its own registers end at 0x34; what follows is not its own.
    bytes[0x34..0x3C].fill(0xFF);
    let space = space_with(0xCC, &bytes);
    let pcie = read(&space, at, 0xCC).unwrap();
    assert_eq!(Ok(pcie), decode(&bytes[..0x34]));
    assert_eq!(pcie.two.unwrap().slot_capabilities, 0);
    assert_eq!(decode(&bytes), Ok(pcie));
    // A version 1 one needs only 0x14 bytes: at 0xEC it fits.
    let v1 = capability(1, 0, caps(4, 4, 0), status(3, 4));
    let space = space_with(0xEC, &v1);
    assert_eq!(read(&space, at, 0xEC), decode(&v1[..0x14]));
    assert!(read(&space, at, 0xEC).is_ok());
}

#[test]
fn a_function_with_no_link_has_no_second_link_registers() {
    for port in [9u8, 10] {
        let mut bytes = capability(2, port, caps(4, 4, 0), status(3, 4));
        // Link Status 2 too; none of it is the function's.
        bytes[0x32..0x34].copy_from_slice(&0x1Fu16.to_le_bytes());
        let pcie = decode(&bytes).unwrap();
        assert_eq!(pcie.link, None);
        let two = pcie.two.unwrap();
        assert_eq!(
            (two.supported_speeds, two.target_speed, two.link_status),
            (0, Speed(0), 0),
            "type {port}"
        );
        assert!((1..=7).all(|code| !two.supports(Speed(code))));
        // Its own 0x2C bytes decode the same.
        assert_eq!(decode(&bytes[..0x2C]), Ok(pcie));
    }
}

#[test]
fn only_the_widths_the_spec_encodes_are_widths() {
    for lanes in 0..=63u8 {
        let valid = [1, 2, 4, 8, 12, 16, 32].contains(&lanes);
        assert_eq!(Width(lanes).valid(), valid, "{lanes}");
        if !valid {
            assert_eq!(
                std::format!("{}", Width(lanes)),
                std::format!("width code {lanes}")
            );
        }
    }
    // x3 on an x2 link is not a width, so not past the capability.
    let pcie = decode(&capability(2, 0, caps(4, 2, 0), status(4, 3))).unwrap();
    let link = link(&pcie);
    assert!(!link.over_capability());
    assert_eq!(
        std::format!("{link}"),
        "width code 3 at 16 GT/s of x2 at 16 GT/s"
    );
}

#[test]
fn a_link_is_degraded_only_when_up_and_its_codes_are_known() {
    // Version 1, so Link Capabilities' maximum speed is the one used.
    let degraded = |link_caps: u32, link_status: u16| {
        link(&decode(&capability(1, 0, link_caps, link_status)).unwrap()).degraded()
    };
    // Up and slower, or narrower: degraded.
    assert!(degraded(caps(4, 4, 0), status(3, 4)));
    assert!(degraded(caps(4, 4, 0), status(4, 2)));
    // A port that does not report its data link layer counts as up.
    assert!(degraded(
        caps(4, 4, 0) & !(1 << 20),
        status(3, 4) & !(1 << 13)
    ));
    // A code the spec does not give, on either side.
    assert!(!degraded(caps(4, 4, 0), status(0, 4)));
    assert!(!degraded(caps(4, 4, 0), status(4, 0)));
    assert!(!degraded(caps(4, 4, 0), status(4, 3)));
    assert!(!degraded(caps(7, 4, 0), status(3, 4)));
    assert!(!degraded(caps(4, 63, 0), status(4, 4)));
    // A link that is down, or training.
    assert!(!degraded(caps(4, 4, 0), status(3, 4) & !(1 << 13)));
    assert!(!degraded(caps(4, 4, 0), status(3, 4) | 1 << 11));
    // Faster or wider than it can is past it, not degraded.
    assert!(!degraded(caps(4, 4, 0), status(5, 8)));
}

#[test]
fn a_link_with_any_unknown_code_is_degraded_in_neither_dimension() {
    let degraded = |link_caps: u32, link_status: u16| {
        link(&decode(&capability(1, 0, link_caps, link_status)).unwrap()).degraded()
    };
    // Slower, but a width the spec does not give, running or capable: the
    // speed does not count alone.
    assert!(!degraded(caps(4, 4, 0), status(3, 0)));
    assert!(!degraded(caps(4, 4, 0), status(3, 3)));
    assert!(!degraded(caps(4, 63, 0), status(3, 4)));
    // Narrower, but a speed the spec does not give: nor the width.
    assert!(!degraded(caps(4, 4, 0), status(0, 2)));
    assert!(!degraded(caps(7, 4, 0), status(4, 2)));
}

#[test]
fn an_empty_gen2_root_port_with_its_link_down_is_not_degraded() {
    // Version 2 from before PCIe 3.0, so no Supported Link Speeds Vector:
    // x4 at 5 GT/s, and no data link layer reporting (allowed at 5 GT/s or
    // slower without hot-plug). Down, its status reads 2.5 GT/s at width 0.
    let mut bytes = capability(2, 4, caps(2, 4, 0) & !(1 << 20), status(1, 0) & !(1 << 13));
    bytes[0x2C..0x34].fill(0);
    let link = link(&decode(&bytes).unwrap());
    assert!(!link.training && !link.dll_reporting);
    assert_eq!(
        std::format!("{link}"),
        "width code 0 at 2.5 GT/s of x4 at 5 GT/s"
    );
    assert!(!link.degraded());
}

#[test]
fn version_2_takes_the_maximum_speed_from_the_supported_speeds() {
    // Link Capabilities says 8 GT/s; the vector goes to 16 GT/s.
    let mut bytes = capability(2, 0, caps(3, 4, 0), status(3, 4));
    let link_of = |bytes: &[u8]| link(&decode(bytes).unwrap());
    assert_eq!(link_of(&bytes).max_speed, Speed(4));
    assert!(link_of(&bytes).degraded());
    assert_eq!(
        std::format!("{}", link_of(&bytes)),
        "x4 at 8 GT/s of x4 at 16 GT/s"
    );
    // Says 32 GT/s, the vector to 16: running at 32 is past it.
    let past = capability(2, 0, caps(5, 4, 0), status(5, 4));
    assert_eq!(link_of(&past).max_speed, Speed(4));
    assert!(link_of(&past).over_capability());
    // An empty vector (before PCIe 3.0), or only its reserved bit 0: Link
    // Capabilities' speed.
    for vector in [0u8, 1] {
        bytes[0x2C] = vector;
        assert_eq!(link_of(&bytes).max_speed, Speed(3), "{vector:#x}");
    }
    // Bit 7, past 64 GT/s: a code the spec does not give.
    bytes[0x2C] = 0x80 | 0x1E;
    assert_eq!(link_of(&bytes).max_speed, Speed(7));
    assert!(!link_of(&bytes).over_capability() && !link_of(&bytes).degraded());
    // Version 1 has no vector.
    let v1 = capability(1, 0, caps(3, 4, 0), status(3, 4));
    assert_eq!(link_of(&v1).max_speed, Speed(3));
}

#[test]
fn the_supported_speeds_reserved_bit_0_is_never_the_fastest() {
    // Built by hand, past decode's mask.
    let two = |supported_speeds| Two {
        device_capabilities: 0,
        device_control: 0,
        supported_speeds,
        target_speed: Speed(0),
        link_status: 0,
        slot_capabilities: 0,
    };
    assert_eq!(two(1).max_speed(), None);
    assert_eq!(two(0).max_speed(), None);
    assert_eq!(two(0b11).max_speed(), Some(Speed(1)));
    assert_eq!(two(0x1F).max_speed(), Some(Speed(4)));
    assert_eq!(two(0xFF).max_speed(), Some(Speed(7)));
}

#[test]
fn every_kind_at_every_length_decodes_as_from_all_its_bytes_or_is_refused() {
    for version in 0..=3 {
        for port in 0..16 {
            for slot in [false, true] {
                let mut bytes = capability(version, port, caps(4, 4, 0), status(3, 4));
                if slot {
                    bytes[3] |= 1;
                }
                for len in 0..=V2_BYTES {
                    if let Ok(pcie) = decode(&bytes[..len]) {
                        assert_eq!(decode(&bytes), Ok(pcie), "v{version} {port} {len}");
                    }
                }
            }
        }
    }
}
