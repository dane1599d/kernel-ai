//! The fake controller's mass storage stick: Bulk-Only Transport over an
//! in-memory disk of 512-byte blocks, with the SCSI commands a stick answers
//! (INQUIRY, TEST UNIT READY, REQUEST SENSE, READ CAPACITY(10), MODE
//! SENSE(6), READ(10), WRITE(10), SYNCHRONIZE CACHE). A test scripts it to
//! misbehave at a phase: stall, NAK for good, read short, send a bad CSW,
//! babble, fail a transaction, or vanish; and, standing in for a broken
//! controller, report a length past the TRB or a TRB never queued.

use kaiscsi::bot::{Cbw, Csw, Direction};
use kaiscsi::cdb::op;
use std::collections::VecDeque;
use std::vec;
use std::vec::Vec;

/// Bytes in a block.
pub const BLOCK: usize = 512;
/// The stick's bulk endpoints.
pub const BULK_IN: u8 = 0x81;
pub const BULK_OUT: u8 = 0x02;

/// Where in a command a fault strikes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// The CBW, on bulk OUT.
    Command,
    /// The data, either way.
    Data,
    /// The CSW, on bulk IN.
    Status,
}

/// What the stick does wrong, once, at a [`Phase`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// Moves `after` bytes, then stalls the endpoint.
    Stall { after: usize },
    /// NAKs every transfer from here until a Bulk-Only reset.
    Nak,
    /// NAKs this one TD; the next is answered as if nothing happened.
    NakOnce,
    /// Sends `bytes` of the data and ends the phase short.
    Short { bytes: usize },
    /// A CSW with a bad signature.
    BadCsw,
    /// Babble: more than a packet.
    Babble,
    /// A transaction error the controller gave up on.
    TransactionError,
    /// The controller reports more left over than the TRB asked for.
    BigResidue,
    /// The controller reports a TRB nobody queued, and the TD hangs.
    Stray,
    /// The controller reports the short TRB and then the TD's last too.
    DoubleShort,
    /// The stick is pulled out of its port, its transfer unfinished.
    Vanish,
}

/// What the stick does with one TD.
pub(super) enum Answer {
    /// Data for an IN TD.
    Data(Vec<u8>),
    /// Bytes taken from an OUT TD.
    Took(usize),
    /// Moved what is given (IN data, or OUT bytes taken), then stalled.
    Stall(Vec<u8>, usize),
    /// The TD failed with this completion code after nothing moved.
    Fail(u8),
    Nak,
    BigResidue(Vec<u8>),
    Stray,
    DoubleShort(Vec<u8>),
    Vanish,
}

/// Where the Bulk-Only transport stands.
#[derive(Clone)]
enum Bot {
    /// Waiting for a CBW.
    Command,
    /// Data for the host; the CSW after it.
    In {
        data: Vec<u8>,
        sent: usize,
        tag: u32,
        asked: u32,
        failed: bool,
    },
    /// Data from the host, for a write.
    Out {
        tag: u32,
        cdb: Vec<u8>,
        asked: u32,
        got: Vec<u8>,
    },
    /// The CSW to send.
    Status([u8; 13]),
}

#[derive(Clone)]
pub struct Stick {
    pub disk: Vec<u8>,
    /// What Get Max LUN answers.
    pub max_lun: u8,
    /// Get Max LUN stalls, as a stick of one LUN may.
    pub max_lun_stalls: bool,
    /// A Bulk-Only reset never finishes.
    pub reset_hangs: bool,
    /// The SCSI commands it ran, by opcode.
    pub ops: Vec<u8>,
    /// Bulk-Only resets.
    pub resets: u32,
    /// Endpoints whose halt the host cleared.
    pub clears: Vec<u8>,
    script: VecDeque<(Phase, Fault)>,
    state: Bot,
    halted_in: bool,
    halted_out: bool,
    naking: bool,
    /// Sense key, ASC and ASCQ for REQUEST SENSE.
    sense: [u8; 3],
}

impl Stick {
    /// A stick of `blocks` blocks, each byte set from its place.
    pub fn new(blocks: usize) -> Self {
        Self {
            disk: (0..blocks * BLOCK)
                .map(|i| (i * 7 + i / BLOCK) as u8)
                .collect(),
            max_lun: 0,
            max_lun_stalls: false,
            reset_hangs: false,
            ops: Vec::new(),
            resets: 0,
            clears: Vec::new(),
            script: VecDeque::new(),
            state: Bot::Command,
            halted_in: false,
            halted_out: false,
            naking: false,
            sense: [0; 3],
        }
    }

    /// Has the stick do `fault` at the next `phase`.
    pub fn script(&mut self, phase: Phase, fault: Fault) {
        self.script.push_back((phase, fault));
    }

    fn phase(&self) -> Phase {
        match self.state {
            Bot::Command => Phase::Command,
            Bot::In { .. } | Bot::Out { .. } => Phase::Data,
            Bot::Status(_) => Phase::Status,
        }
    }

    fn fault(&mut self) -> Option<Fault> {
        let phase = self.phase();
        match self.script.front() {
            Some(&(at, fault)) if at == phase => {
                self.script.pop_front();
                Some(fault)
            }
            _ => None,
        }
    }

    /// The Bulk-Only Mass Storage Reset: ready for a CBW. Halts stay (BOT
    /// 3.1).
    pub(super) fn reset(&mut self) {
        self.state = Bot::Command;
        self.naking = false;
        self.resets += 1;
    }

    pub(super) fn clear_halt(&mut self, address: u8) {
        self.clears.push(address);
        match address {
            BULK_IN => self.halted_in = false,
            BULK_OUT => self.halted_out = false,
            _ => {}
        }
    }

    /// One OUT TD with `bytes`.
    pub(super) fn bulk_out(&mut self, bytes: &[u8]) -> Answer {
        if self.halted_out {
            return Answer::Stall(Vec::new(), 0);
        }
        if self.naking {
            return Answer::Nak;
        }
        match self.fault() {
            Some(Fault::Stall { after }) => {
                self.halted_out = true;
                let took = after.min(bytes.len());
                // Mid-data, the stick takes what came before the stall, fails
                // the command, and has its CSW ready (BOT 6.7.3).
                if let Bot::Out {
                    tag, asked, got, ..
                } = &mut self.state
                {
                    got.extend_from_slice(&bytes[..took]);
                    let csw = Csw {
                        tag: *tag,
                        residue: *asked - got.len() as u32,
                        status: 1,
                    }
                    .encode();
                    self.state = Bot::Status(csw);
                }
                return Answer::Stall(Vec::new(), took);
            }
            Some(fault) => {
                if let Some(answer) = self.misbehave(fault, Vec::new()) {
                    return answer;
                }
            }
            None => {}
        }
        match &mut self.state {
            Bot::Command => self.command(bytes),
            Bot::Out { asked, got, .. } => {
                let room = (*asked as usize).saturating_sub(got.len());
                let took = room.min(bytes.len());
                got.extend_from_slice(&bytes[..took]);
                if got.len() == *asked as usize {
                    self.write_done();
                }
                Answer::Took(took)
            }
            // Data out of phase: the stick stalls it.
            _ => {
                self.halted_out = true;
                Answer::Stall(Vec::new(), 0)
            }
        }
    }

    /// One IN TD of up to `max` bytes.
    pub(super) fn bulk_in(&mut self, max: usize) -> Answer {
        if self.halted_in {
            return Answer::Stall(Vec::new(), 0);
        }
        if self.naking {
            return Answer::Nak;
        }
        let fault = self.fault();
        if let Some(Fault::Nak | Fault::NakOnce) = fault {
            return self
                .misbehave(fault.unwrap_or(Fault::Nak), Vec::new())
                .unwrap_or(Answer::Nak);
        }
        let chunk = match &mut self.state {
            Bot::In {
                data,
                sent,
                tag,
                asked,
                failed,
            } => {
                let left = data.len() - *sent;
                let (take, ends) = match fault {
                    Some(Fault::Short { bytes }) => (bytes, true),
                    Some(Fault::Stall { after }) => (after, true),
                    Some(Fault::DoubleShort) => (BLOCK, true),
                    _ => (left, false),
                };
                let take = take.min(left).min(max);
                let chunk = data[*sent..*sent + take].to_vec();
                *sent += take;
                if ends || *sent == data.len() {
                    let csw = Csw {
                        tag: *tag,
                        residue: *asked - *sent as u32,
                        status: u8::from(*failed),
                    }
                    .encode();
                    self.state = Bot::Status(csw);
                }
                chunk
            }
            Bot::Status(csw) => {
                let mut csw = *csw;
                if matches!(fault, Some(Fault::Stall { .. })) {
                    // Stalled before the CSW, which is sent next time.
                    self.halted_in = true;
                    return Answer::Stall(Vec::new(), 0);
                }
                self.state = Bot::Command;
                if fault == Some(Fault::BadCsw) {
                    csw[0] = b'X';
                }
                csw.to_vec()
            }
            // Asked for data or a status with no command: a stall.
            _ => {
                self.halted_in = true;
                return Answer::Stall(Vec::new(), 0);
            }
        };
        match fault {
            Some(Fault::Stall { .. }) => {
                self.halted_in = true;
                let moved = chunk.len();
                Answer::Stall(chunk, moved)
            }
            Some(fault) => match self.misbehave(fault, chunk.clone()) {
                Some(answer) => answer,
                None => Answer::Data(chunk),
            },
            None => Answer::Data(chunk),
        }
    }

    /// The faults that do not depend on the phase, with the data the TD
    /// would have moved.
    fn misbehave(&mut self, fault: Fault, data: Vec<u8>) -> Option<Answer> {
        Some(match fault {
            Fault::Nak => {
                self.naking = true;
                Answer::Nak
            }
            Fault::NakOnce => Answer::Nak,
            Fault::Babble => Answer::Fail(3),
            Fault::TransactionError => Answer::Fail(4),
            Fault::BigResidue => Answer::BigResidue(data),
            Fault::Stray => Answer::Stray,
            Fault::DoubleShort => Answer::DoubleShort(data),
            Fault::Vanish => Answer::Vanish,
            Fault::Stall { .. } | Fault::Short { .. } | Fault::BadCsw => return None,
        })
    }

    /// A CBW came: runs an IN or no-data command now, a write once its data
    /// is in.
    fn command(&mut self, bytes: &[u8]) -> Answer {
        let Ok(cbw) = Cbw::decode(bytes) else {
            // Not a valid CBW: both endpoints stall until reset (BOT 6.6.1).
            self.halted_in = true;
            self.halted_out = true;
            return Answer::Stall(Vec::new(), 0);
        };
        let cdb = cbw.cdb.as_bytes().to_vec();
        match cbw.dir {
            Direction::Out => {
                self.state = Bot::Out {
                    tag: cbw.tag,
                    cdb,
                    asked: cbw.data_len,
                    got: Vec::new(),
                };
            }
            _ => {
                let answer = self.run(&cdb, &[]);
                let failed = answer.is_none();
                let mut data = answer.unwrap_or_default();
                data.truncate(cbw.data_len as usize);
                self.state = match cbw.data_len {
                    0 => Bot::Status(
                        Csw {
                            tag: cbw.tag,
                            residue: 0,
                            status: u8::from(failed),
                        }
                        .encode(),
                    ),
                    asked => Bot::In {
                        data,
                        sent: 0,
                        tag: cbw.tag,
                        asked,
                        failed,
                    },
                };
            }
        }
        Answer::Took(bytes.len())
    }

    fn write_done(&mut self) {
        let Bot::Out {
            tag,
            cdb,
            asked,
            got,
        } = core::mem::replace(&mut self.state, Bot::Command)
        else {
            return;
        };
        let failed = self.run(&cdb, &got).is_none();
        self.state = Bot::Status(
            Csw {
                tag,
                residue: asked - got.len() as u32,
                status: u8::from(failed),
            }
            .encode(),
        );
    }

    fn fail(&mut self, key: u8, asc: u8, ascq: u8) -> Option<Vec<u8>> {
        self.sense = [key, asc, ascq];
        None
    }

    /// Runs one SCSI command: Some(data) for a good status.
    fn run(&mut self, cdb: &[u8], out: &[u8]) -> Option<Vec<u8>> {
        let opcode = *cdb.first()?;
        self.ops.push(opcode);
        let blocks = self.disk.len() / BLOCK;
        let be = |b: &[u8]| b.iter().fold(0usize, |a, x| a << 8 | usize::from(*x));
        match opcode {
            op::INQUIRY => {
                let mut b = vec![0u8; 36];
                b[1] = 0x80;
                b[4] = 31;
                b[8..16].copy_from_slice(b"KAI     ");
                b[16..32].copy_from_slice(b"FAKE STICK      ");
                b[32..36].copy_from_slice(b"0001");
                Some(b)
            }
            op::TEST_UNIT_READY | op::SYNCHRONIZE_CACHE_10 => Some(Vec::new()),
            op::REQUEST_SENSE => {
                let mut s = vec![0u8; 18];
                s[0] = 0x70;
                s[2] = self.sense[0];
                s[7] = 10;
                s[12] = self.sense[1];
                s[13] = self.sense[2];
                self.sense = [0; 3];
                Some(s)
            }
            op::READ_CAPACITY_10 => {
                let last = (blocks as u32).wrapping_sub(1);
                Some([last.to_be_bytes(), (BLOCK as u32).to_be_bytes()].concat())
            }
            op::MODE_SENSE_6 => Some(vec![3, 0, 0, 0]),
            op::READ_10 | op::WRITE_10 if cdb.len() >= 10 => {
                let (lba, count) = (be(&cdb[2..6]), be(&cdb[7..9]));
                let (from, len) = (lba * BLOCK, count * BLOCK);
                if from + len > self.disk.len() {
                    return self.fail(5, 0x21, 0);
                }
                if opcode == op::READ_10 {
                    Some(self.disk[from..from + len].to_vec())
                } else if out.len() == len {
                    self.disk[from..from + len].copy_from_slice(out);
                    Some(Vec::new())
                } else {
                    self.fail(5, 0x24, 0)
                }
            }
            _ => self.fail(5, 0x20, 0),
        }
    }
}
