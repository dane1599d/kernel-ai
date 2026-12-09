//! Submission queue entries (64 bytes) and completion queue entries (16 bytes).

/// Admin opcodes.
const CREATE_IO_SQ: u8 = 0x01;
const CREATE_IO_CQ: u8 = 0x05;
const IDENTIFY: u8 = 0x06;
const GET_LOG_PAGE: u8 = 0x02;
const ASYNC_EVENT_REQUEST: u8 = 0x0C;
/// NVM command set opcodes.
const FLUSH: u8 = 0x00;
const WRITE: u8 = 0x01;
const READ: u8 = 0x02;

/// Identify's CNS values the driver uses.
pub const CNS_NAMESPACE: u32 = 0x00;
pub const CNS_CONTROLLER: u32 = 0x01;
pub const CNS_ACTIVE_NAMESPACES: u32 = 0x02;

/// One submission queue entry, as the sixteen dwords the controller reads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Command {
    pub dwords: [u32; 16],
}

impl Command {
    fn new(opcode: u8, cid: u16, nsid: u32, prp1: u64, prp2: u64) -> Self {
        let mut dwords = [0; 16];
        // CDW0: opcode, FUSE 0, PSDT 0 (PRPs), command identifier.
        dwords[0] = u32::from(opcode) | (u32::from(cid) << 16);
        dwords[1] = nsid;
        dwords[6] = prp1 as u32;
        dwords[7] = (prp1 >> 32) as u32;
        dwords[8] = prp2 as u32;
        dwords[9] = (prp2 >> 32) as u32;
        Self { dwords }
    }

    /// Identify into the 4 KiB page at `page`.
    pub fn identify(cid: u16, cns: u32, nsid: u32, page: u64) -> Self {
        let mut command = Self::new(IDENTIFY, cid, nsid, page, 0);
        command.dwords[10] = cns;
        command
    }

    /// Creates I/O completion queue `qid` of `entries` entries in the contiguous
    /// memory at `base`, with interrupts off: the driver polls.
    pub fn create_io_cq(cid: u16, qid: u16, entries: u32, base: u64) -> Self {
        let mut command = Self::new(CREATE_IO_CQ, cid, 0, base, 0);
        command.dwords[10] = ((entries - 1) << 16) | u32::from(qid);
        // PC = 1 (physically contiguous), IEN = 0.
        command.dwords[11] = 1;
        command
    }

    /// Creates I/O submission queue `qid`, completing on queue `cqid`.
    pub fn create_io_sq(cid: u16, qid: u16, entries: u32, base: u64, cqid: u16) -> Self {
        let mut command = Self::new(CREATE_IO_SQ, cid, 0, base, 0);
        command.dwords[10] = ((entries - 1) << 16) | u32::from(qid);
        // CQID, priority 0, PC = 1.
        command.dwords[11] = (u32::from(cqid) << 16) | 1;
        command
    }

    /// Reads `blocks` logical blocks (1 to 65,536) from `lba` of namespace `nsid`.
    pub fn read(cid: u16, nsid: u32, lba: u64, blocks: u32, prp1: u64, prp2: u64) -> Self {
        let mut command = Self::new(READ, cid, nsid, prp1, prp2);
        command.dwords[10] = lba as u32;
        command.dwords[11] = (lba >> 32) as u32;
        // NLB is zero-based.
        command.dwords[12] = (blocks - 1) & 0xFFFF;
        command
    }

    /// Writes `blocks` logical blocks (1 to 65,536) to `lba` of namespace `nsid`.
    pub fn write(cid: u16, nsid: u32, lba: u64, blocks: u32, prp1: u64, prp2: u64) -> Self {
        let mut command = Self::read(cid, nsid, lba, blocks, prp1, prp2);
        command.dwords[0] = (command.dwords[0] & !0xFF) | u32::from(WRITE);
        command
    }

    /// Makes the namespace's completed writes durable: they leave any volatile
    /// write cache.
    pub fn flush(cid: u16, nsid: u32) -> Self {
        Self::new(FLUSH, cid, nsid, 0, 0)
    }

    /// Get Log Page `lid` for `nsid`, `bytes` long (a multiple of 4, at least
    /// 4) into `prp1`/`prp2`, with RAE clear: reading it clears the
    /// asynchronous event it answers.
    pub fn get_log_page(cid: u16, lid: u8, nsid: u32, bytes: u32, prp1: u64, prp2: u64) -> Self {
        let mut command = Self::new(GET_LOG_PAGE, cid, nsid, prp1, prp2);
        // NUMD is zero-based, in dwords: its low half in CDW10, high in CDW11.
        let numd = (bytes / 4).max(1) - 1;
        command.dwords[10] = u32::from(lid) | ((numd & 0xFFFF) << 16);
        command.dwords[11] = numd >> 16;
        command
    }

    /// An Asynchronous Event Request: it completes when the controller has
    /// an event to report.
    pub fn async_event_request(cid: u16) -> Self {
        Self::new(ASYNC_EVENT_REQUEST, cid, 0, 0, 0)
    }

    pub fn cid(&self) -> u16 {
        (self.dwords[0] >> 16) as u16
    }
}

/// One completion queue entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Completion {
    /// Where the controller's submission head was.
    pub sq_head: u16,
    pub sq_id: u16,
    pub cid: u16,
    /// The phase tag: flips each time the controller wraps the queue.
    pub phase: bool,
    /// Status Code Type and Status Code; 0 is success.
    pub status: u16,
}

impl Completion {
    /// The phase tag of an entry, from its dword 3 alone. The driver reads
    /// that dword first and the others only once the phase says the entry is
    /// new: the controller writes the phase last, so an entry read the other
    /// way round can pair a new phase with the previous lap's head and
    /// status.
    pub fn phase_of(dword3: u32) -> bool {
        (dword3 >> 16) & 1 == 1
    }

    pub fn parse(dwords: [u32; 4]) -> Self {
        let dw3 = dwords[3];
        Self {
            sq_head: dwords[2] as u16,
            sq_id: (dwords[2] >> 16) as u16,
            cid: dw3 as u16,
            phase: Self::phase_of(dw3),
            // Bits 17..28: SC (8 bits) then SCT (3 bits).
            status: ((dw3 >> 17) & 0x7FF) as u16,
        }
    }

    pub fn ok(&self) -> bool {
        self.status == 0
    }

    /// The status as "type/code", for a log line.
    pub fn status_parts(&self) -> (u16, u16) {
        (self.status >> 8, self.status & 0xFF)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_phase_is_read_from_dword_3_alone() {
        for dw3 in [0u32, 1, 0x0001_0000, 0xFFFE_FFFF, u32::MAX, 0x0001_0007] {
            assert_eq!(
                Completion::phase_of(dw3),
                Completion::parse([0, 0, 0, dw3]).phase,
                "{dw3:#x}"
            );
        }
        assert!(Completion::phase_of(0x0001_0000));
        assert!(!Completion::phase_of(0xFFFE_FFFF));
    }

    #[test]
    fn identify_puts_cns_and_page_where_the_spec_says() {
        let command = Command::identify(7, CNS_CONTROLLER, 0, 0x1_2345_6000);
        assert_eq!(command.dwords[0], 0x0007_0006);
        assert_eq!(command.cid(), 7);
        assert_eq!(command.dwords[6], 0x2345_6000);
        assert_eq!(command.dwords[7], 0x1);
        assert_eq!(command.dwords[10], 1);
    }

    #[test]
    fn queue_creation_words() {
        let cq = Command::create_io_cq(1, 1, 64, 0x8000);
        assert_eq!(cq.dwords[0] & 0xFF, 0x05);
        assert_eq!(cq.dwords[10], (63 << 16) | 1);
        assert_eq!(cq.dwords[11], 1);
        let sq = Command::create_io_sq(2, 1, 64, 0x9000, 1);
        assert_eq!(sq.dwords[0] & 0xFF, 0x01);
        assert_eq!(sq.dwords[10], (63 << 16) | 1);
        assert_eq!(sq.dwords[11], (1 << 16) | 1);
        assert_eq!(sq.dwords[6], 0x9000);
    }

    #[test]
    fn read_has_a_zero_based_block_count() {
        let read = Command::read(9, 1, 0x1_0000_0002, 1024, 0xA000, 0xB000);
        assert_eq!(read.dwords[0], 0x0009_0002);
        assert_eq!(read.dwords[1], 1);
        assert_eq!(read.dwords[10], 2);
        assert_eq!(read.dwords[11], 1);
        assert_eq!(read.dwords[12], 1023);
        assert_eq!(read.dwords[8], 0xB000);
    }

    #[test]
    fn write_is_read_with_its_own_opcode_and_flush_names_the_namespace() {
        let write = Command::write(9, 1, 0x1_0000_0002, 8, 0xA000, 0);
        let read = Command::read(9, 1, 0x1_0000_0002, 8, 0xA000, 0);
        assert_eq!(write.dwords[0], 0x0009_0001);
        assert_eq!(write.dwords[1..], read.dwords[1..]);
        let flush = Command::flush(3, 1);
        assert_eq!(flush.dwords[0], 0x0003_0000);
        assert_eq!(flush.dwords[1], 1);
        assert!(flush.dwords[2..].iter().all(|&w| w == 0));
    }

    #[test]
    fn get_log_page_and_async_event_request_words() {
        // SMART/Health, controller-wide, 512 bytes: NUMD 127, RAE 0.
        let log = Command::get_log_page(4, 0x02, u32::MAX, 512, 0xA000, 0);
        assert_eq!(log.dwords[0], 0x0004_0002);
        assert_eq!(log.dwords[1], u32::MAX);
        assert_eq!(log.dwords[10], (127 << 16) | 0x02);
        assert_eq!(log.dwords[11], 0);
        assert_eq!(log.dwords[6], 0xA000);
        // 1 MiB: NUMD 0x3FFFF, its high half in CDW11.
        let big = Command::get_log_page(1, 0x04, 0, 1 << 20, 0, 0);
        assert_eq!(big.dwords[10] >> 16, 0xFFFF);
        assert_eq!(big.dwords[11], 0x3);
        assert_eq!(Command::get_log_page(1, 1, 0, 0, 0, 0).dwords[10] >> 16, 0);
        let aer = Command::async_event_request(9);
        assert_eq!(aer.dwords[0], 0x0009_000C);
        assert!(aer.dwords[1..].iter().all(|&w| w == 0));
    }

    #[test]
    fn completions_parse_phase_and_status() {
        let done = Completion::parse([0, 0, 0x0001_0005, 0x0001_0009]);
        assert_eq!(done.sq_head, 5);
        assert_eq!(done.sq_id, 1);
        assert_eq!(done.cid, 9);
        assert!(done.phase);
        assert!(done.ok());
        // SCT 0, SC 0x80 (LBA out of range), phase 0.
        let failed = Completion::parse([0, 0, 0, (0x80 << 17) | 3]);
        assert!(!failed.phase);
        assert!(!failed.ok());
        assert_eq!(failed.status_parts(), (0, 0x80));
        // SCT 1 (command specific), SC 2.
        let specific = Completion::parse([0, 0, 0, ((1 << 8 | 2) << 17) | (1 << 16)]);
        assert_eq!(specific.status_parts(), (1, 2));
        assert!(specific.phase);
    }
}
