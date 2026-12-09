//! The parts of the Identify Controller and Identify Namespace pages the driver
//! uses, and the active namespace list.

/// Identify data is one 4 KiB page.
pub const IDENTIFY_BYTES: usize = 4096;

/// From Identify Controller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Controller {
    /// The serial number, trailing spaces trimmed (QEMU's `serial=`).
    pub serial: [u8; 20],
    pub serial_len: usize,
    /// The model number, trimmed the same way.
    pub model: [u8; 40],
    pub model_len: usize,
    /// Largest transfer as a power of two of the minimum page size; 0 is no limit.
    pub mdts: u8,
    /// Namespaces the controller may have (NN).
    pub namespaces: u32,
    /// A volatile write cache is present (VWC bit 0): writes need FLUSH to be
    /// durable.
    pub volatile_cache: bool,
    /// Logical blocks a write lands whole across a power failure (AWUPF + 1).
    pub atomic_blocks: u32,
    /// RTD3 Entry Latency: how long a normal shutdown typically takes, in
    /// microseconds; 0 when the controller does not say.
    pub rtd3e_us: u32,
    /// AERL: Asynchronous Event Requests the controller takes at once, less
    /// one.
    pub aer_limit: u8,
}

/// Why an Identify page cannot be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdentifyError {
    Short,
    /// FLBAS names a format the namespace does not list.
    NoFormat,
}

fn trimmed<const N: usize>(bytes: &[u8]) -> ([u8; N], usize) {
    let mut out = [0u8; N];
    out.copy_from_slice(&bytes[..N]);
    let len = out
        .iter()
        .rposition(|&b| b != b' ' && b != 0)
        .map_or(0, |last| last + 1);
    (out, len)
}

fn u32_at(page: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([page[at], page[at + 1], page[at + 2], page[at + 3]])
}

fn u64_at(page: &[u8], at: usize) -> u64 {
    u64::from(u32_at(page, at)) | (u64::from(u32_at(page, at + 4)) << 32)
}

impl Controller {
    pub fn parse(page: &[u8]) -> Result<Self, IdentifyError> {
        if page.len() < IDENTIFY_BYTES {
            return Err(IdentifyError::Short);
        }
        let (serial, serial_len) = trimmed::<20>(&page[4..24]);
        let (model, model_len) = trimmed::<40>(&page[24..64]);
        Ok(Self {
            serial,
            serial_len,
            model,
            model_len,
            mdts: page[77],
            namespaces: u32_at(page, 516),
            volatile_cache: page[525] & 1 == 1,
            atomic_blocks: u32::from(u16::from_le_bytes([page[528], page[529]])) + 1,
            rtd3e_us: u32_at(page, 88),
            aer_limit: page[259],
        })
    }

    pub fn serial(&self) -> &[u8] {
        &self.serial[..self.serial_len]
    }

    pub fn model(&self) -> &[u8] {
        &self.model[..self.model_len]
    }

    /// The most bytes one command may move, for pages of `1 << page_shift`
    /// bytes, capped at `cap`.
    pub fn max_transfer(&self, page_shift: u32, cap: u64) -> u64 {
        match self.mdts {
            0 => cap,
            mdts => (1u64 << (page_shift + u32::from(mdts).min(31))).min(cap),
        }
    }
}

/// From Identify Namespace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Namespace {
    /// Size in logical blocks (NSZE).
    pub blocks: u64,
    /// Bytes in a logical block of the format in use.
    pub block_bytes: u32,
    /// Bytes of metadata a block carries in the format in use (MS), separate or
    /// extended (FLBAS bit 4). The driver sends no metadata pointer and its
    /// PRPs cover `block_bytes` a block, so a namespace with any is not one it
    /// can read or write.
    pub metadata_bytes: u16,
    /// The namespace is write-protected (NSATTR bit 0).
    pub write_protected: bool,
}

impl Namespace {
    /// Whether an Identify Namespace page is for an active namespace: one
    /// that is not reads as zeros, NSZE included.
    pub fn active(page: &[u8]) -> bool {
        page.len() >= 8 && u64_at(page, 0) != 0
    }

    pub fn parse(page: &[u8]) -> Result<Self, IdentifyError> {
        if page.len() < IDENTIFY_BYTES {
            return Err(IdentifyError::Short);
        }
        let formats = usize::from(page[25]) + 1;
        // FLBAS bits 0..4, and bits 5..6 for formats past 16.
        let flbas = page[26];
        let format = usize::from(flbas & 0xF) | (usize::from((flbas >> 5) & 0x3) << 4);
        if format >= formats {
            return Err(IdentifyError::NoFormat);
        }
        let lbaf = u32_at(page, 128 + 4 * format);
        let lbads = (lbaf >> 16) & 0xFF;
        if !(9..=16).contains(&lbads) {
            return Err(IdentifyError::NoFormat);
        }
        Ok(Self {
            blocks: u64_at(page, 0),
            block_bytes: 1 << lbads,
            metadata_bytes: (lbaf & 0xFFFF) as u16,
            write_protected: page[99] & 1 == 1,
        })
    }
}

/// Whether a controller of version `vs` (the VS register) lists its active
/// namespaces with CNS 02h, which came in NVMe 1.1. Before it, each NSID up
/// to NN is identified in turn ([`scanned_namespaces`]).
pub fn lists_namespaces(vs: u32) -> bool {
    let (major, minor, _) = crate::regs::version(vs);
    (major, minor) >= (1, 1)
}

/// The NSIDs to identify one by one, at most `max`, on a controller of NN
/// `namespaces` without the active namespace list. One that is not active
/// identifies with a size of 0 ([`Namespace::active`]).
pub fn scanned_namespaces(namespaces: u32, max: usize) -> core::ops::RangeInclusive<u32> {
    1..=namespaces.min(u32::try_from(max).unwrap_or(u32::MAX))
}

/// The active namespace IDs in a CNS 2 page: ascending, ended by the first zero.
pub fn active_namespaces(page: &[u8]) -> impl Iterator<Item = u32> + '_ {
    page.as_chunks::<4>()
        .0
        .iter()
        .take(IDENTIFY_BYTES / 4)
        .map(|id| u32::from_le_bytes(*id))
        .take_while(|&id| id != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page() -> [u8; IDENTIFY_BYTES] {
        [0; IDENTIFY_BYTES]
    }

    #[test]
    fn a_controller_page_gives_serial_model_mdts_and_nn() {
        let mut id = page();
        id[4..24].copy_from_slice(b"kai-model           ");
        id[24..64].copy_from_slice(b"QEMU NVMe Ctrl                          ");
        id[77] = 7;
        id[516..520].copy_from_slice(&256u32.to_le_bytes());
        let controller = Controller::parse(&id).unwrap();
        assert_eq!(controller.serial(), b"kai-model");
        assert_eq!(controller.model(), b"QEMU NVMe Ctrl");
        assert_eq!(controller.namespaces, 256);
        assert!(!controller.volatile_cache);
        assert_eq!(controller.atomic_blocks, 1);
        assert_eq!(controller.rtd3e_us, 0, "no RTD3E given");
        let mut timed = id;
        timed[88..92].copy_from_slice(&2_000_000u32.to_le_bytes());
        assert_eq!(Controller::parse(&timed).unwrap().rtd3e_us, 2_000_000);
        assert_eq!(controller.aer_limit, 0);
        let mut aerl = id;
        aerl[259] = 3;
        assert_eq!(
            Controller::parse(&aerl).unwrap().aer_limit,
            3,
            "AERL, byte 259"
        );
        let mut cached = id;
        cached[525] = 1;
        cached[528..530].copy_from_slice(&7u16.to_le_bytes());
        let cached = Controller::parse(&cached).unwrap();
        assert!(cached.volatile_cache);
        assert_eq!(cached.atomic_blocks, 8);
        assert_eq!(controller.max_transfer(12, 1 << 20), 512 * 1024);
        assert_eq!(controller.max_transfer(12, 128 * 1024), 128 * 1024);
        id[77] = 0;
        let unlimited = Controller::parse(&id).unwrap();
        assert_eq!(unlimited.max_transfer(12, 1 << 20), 1 << 20);
        assert_eq!(Controller::parse(&id[..100]), Err(IdentifyError::Short));
    }

    #[test]
    fn a_namespace_page_gives_size_and_block_size() {
        let mut id = page();
        id[0..8].copy_from_slice(&6145u64.to_le_bytes());
        id[25] = 1; // two formats
        id[26] = 1; // the second in use
        id[128..132].copy_from_slice(&(9u32 << 16).to_le_bytes());
        id[132..136].copy_from_slice(&(12u32 << 16).to_le_bytes());
        let ns = Namespace::parse(&id).unwrap();
        assert_eq!(ns.blocks, 6145);
        assert_eq!(ns.block_bytes, 4096);
        assert!(!ns.write_protected);
        id[26] = 0;
        id[99] = 1;
        let ns = Namespace::parse(&id).unwrap();
        assert_eq!(ns.block_bytes, 512);
        assert!(ns.write_protected);
        id[26] = 2;
        assert_eq!(Namespace::parse(&id), Err(IdentifyError::NoFormat));
    }

    #[test]
    fn a_namespace_with_metadata_is_not_a_plain_512_byte_disk() {
        let mut id = page();
        id[0..8].copy_from_slice(&100u64.to_le_bytes());
        id[25] = 0;
        id[26] = 0;
        id[128..132].copy_from_slice(&(9u32 << 16).to_le_bytes());
        let plain = Namespace::parse(&id).unwrap();
        assert_eq!((plain.block_bytes, plain.metadata_bytes), (512, 0));
        // 512 bytes of data and 8 of metadata, separate then extended (FLBAS
        // bit 4): neither is something the driver's PRPs describe.
        id[128..132].copy_from_slice(&((9u32 << 16) | 8).to_le_bytes());
        for flbas in [0, 0x10] {
            id[26] = flbas;
            let ns = Namespace::parse(&id).unwrap();
            assert_eq!(
                (ns.block_bytes, ns.metadata_bytes),
                (512, 8),
                "flbas {flbas:#x}"
            );
        }
    }

    #[test]
    fn nvme_1_0_identifies_each_namespace_in_turn() {
        // H7-7: CNS 02h does not exist before 1.1, so a 1.0 controller's
        // namespaces are found by identifying NSID 1 up to NN.
        assert!(!lists_namespaces(0x0001_0000));
        assert!(scanned_namespaces(1, 8).eq([1]));
        assert!(lists_namespaces(0x0001_0100));
        assert!(lists_namespaces(0x0001_0400));
        assert!(lists_namespaces(0x0002_0000));
        assert!(scanned_namespaces(256, 8).eq(1..=8));
        assert_eq!(scanned_namespaces(0, 8).count(), 0);
        // An NSID that is not active identifies as zeros; an active one has a size.
        let mut id = page();
        assert!(!Namespace::active(&id));
        id[0..8].copy_from_slice(&1u64.to_le_bytes());
        assert!(Namespace::active(&id));
    }

    #[test]
    fn the_active_list_stops_at_zero() {
        let mut id = page();
        id[0..4].copy_from_slice(&1u32.to_le_bytes());
        id[4..8].copy_from_slice(&2u32.to_le_bytes());
        let ids: [u32; 2] = [1, 2];
        assert!(active_namespaces(&id).eq(ids));
        assert_eq!(active_namespaces(&page()).count(), 0);
    }
}
