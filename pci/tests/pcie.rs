//! The PCI Express capability: an NVMe drive's, a root port with a slot, a
//! version 1 one, one read from configuration space, and every way its
//! bytes can be wrong.

use pci::pcie::{
    CAP_PCIE, Link, Pcie, PcieError, PortType, Speed, V1_BYTES, V2_BYTES, Width, decode, read,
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
    // In the capability too.
    let pcie = decode(&capability(2, 0, caps(7, 0, 0), status(3, 4))).unwrap();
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
    let pcie = decode(&bytes).unwrap();
    assert_eq!(pcie.port, PortType::RootPort);
    assert_eq!(link(&pcie).port_number, 3);
    let slot = pcie.slot.unwrap();
    assert!(slot.hot_plug && slot.hot_plug_surprise && slot.power_controller);
    assert!(slot.power_indicator && !slot.attention_button && !slot.mrl_sensor);
    assert_eq!(slot.number, 7);
    // The same bit on an endpoint means nothing.
    bytes[2..4].copy_from_slice(&(2u16 | 1 << 8).to_le_bytes());
    assert_eq!(decode(&bytes).unwrap().slot, None);
    // Nor without the bit on a root port.
    bytes[2..4].copy_from_slice(&(2u16 | 4 << 4).to_le_bytes());
    assert_eq!(decode(&bytes).unwrap().slot, None);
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
    let v2 = capability(2, 0, caps(4, 4, 0), status(3, 4));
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
    let v1 = capability(1, 0, caps(1, 1, 0), status(1, 1));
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
    // 2 capability there is short.
    let space = space_with(0xE0, &bytes);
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
