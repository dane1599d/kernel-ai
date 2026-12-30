//! A scripted fake stick and a host that drives it through `Transport`.
#![allow(dead_code)]

use kaiscsi::Error;
use kaiscsi::bot::{Cbw, Completion, Csw, CswStatus, Direction, Transport};
use kaiscsi::cdb::{self, Cdb, Inquiry, op};
use kaiscsi::disk::{Chunk, Disk};
use kaiscsi::open::{Limits, Open, Outcome};
use kaiscsi::sense::Sense;

pub fn inquiry_bytes(device_type: u8, qualifier: u8) -> Vec<u8> {
    let mut b = vec![0u8; 36];
    b[0] = qualifier << 5 | device_type;
    b[1] = 0x80;
    b[4] = 31;
    b[8..16].copy_from_slice(b"KAI     ");
    b[16..32].copy_from_slice(b"FAKE STICK      ");
    b[32..36].copy_from_slice(b"0001");
    b
}

pub fn fixed_sense(key: u8, asc: u8, ascq: u8) -> Vec<u8> {
    let mut s = vec![0u8; 18];
    s[0] = 0x70;
    s[2] = key;
    s[7] = 10;
    s[12] = asc;
    s[13] = ascq;
    s
}

fn be(b: &[u8]) -> u64 {
    b.iter().fold(0, |a, x| a << 8 | u64::from(*x))
}

/// The device. The `report_*` fields make it lie about its geometry.
pub struct Fake {
    pub data: Vec<u8>,
    pub block_size: u32,
    pub wp: bool,
    pub not_ready: u32,
    pub always_attention: bool,
    pub no_mode_sense: bool,
    /// MODE SENSE refuses page 0x3F but answers page 0.
    pub mode_page0_only: bool,
    pub report_blocks: Option<u64>,
    pub report_block_size: Option<u32>,
    pub inquiry: Vec<u8>,
    pub opcodes: Vec<u8>,
    pub syncs: u32,
    sense: Option<Vec<u8>>,
}

impl Fake {
    pub fn new(blocks: usize) -> Fake {
        let bs = 512;
        Fake {
            data: (0..blocks * bs).map(|i| (i * 7 + i / 512) as u8).collect(),
            block_size: bs as u32,
            wp: false,
            not_ready: 0,
            always_attention: false,
            no_mode_sense: false,
            mode_page0_only: false,
            report_blocks: None,
            report_block_size: None,
            inquiry: inquiry_bytes(0, 0),
            opcodes: vec![],
            syncs: 0,
            sense: None,
        }
    }

    fn blocks(&self) -> u64 {
        self.report_blocks
            .unwrap_or((self.data.len() / self.block_size as usize) as u64)
    }

    fn bs(&self) -> u32 {
        self.report_block_size.unwrap_or(self.block_size)
    }

    fn fail(&mut self, key: u8, asc: u8, ascq: u8) -> Option<Vec<u8>> {
        self.sense = Some(fixed_sense(key, asc, ascq));
        None
    }

    /// Run one command. `Some(data)` is a good status (the data for an IN
    /// command); `None` is a failed one with sense kept for REQUEST SENSE.
    fn run(&mut self, c: &Cdb, out: &[u8]) -> Option<Vec<u8>> {
        let b = c.as_bytes();
        self.opcodes.push(c.opcode());
        let bs = self.block_size as usize;
        match c.opcode() {
            op::INQUIRY => Some(self.inquiry.clone()),
            op::TEST_UNIT_READY if self.always_attention => self.fail(6, 0x29, 0),
            op::TEST_UNIT_READY if self.not_ready > 0 => {
                self.not_ready -= 1;
                self.fail(2, 0x04, 0x01)
            }
            op::TEST_UNIT_READY => Some(vec![]),
            op::REQUEST_SENSE => Some(self.sense.take().unwrap_or_else(|| fixed_sense(0, 0, 0))),
            op::READ_CAPACITY_10 => {
                let last = u32::try_from(self.blocks().wrapping_sub(1)).unwrap_or(u32::MAX);
                Some([last.to_be_bytes(), self.bs().to_be_bytes()].concat())
            }
            op::SERVICE_ACTION_IN_16 => {
                let mut v = self.blocks().wrapping_sub(1).to_be_bytes().to_vec();
                v.extend_from_slice(&self.bs().to_be_bytes());
                v.resize(32, 0);
                Some(v)
            }
            op::MODE_SENSE_6 if self.no_mode_sense => self.fail(5, 0x24, 0),
            op::MODE_SENSE_6 if self.mode_page0_only && b[2] == 0x3F => self.fail(5, 0x24, 0),
            op::MODE_SENSE_6 => Some(vec![3, 0, if self.wp { 0x80 } else { 0 }, 0]),
            op::SYNCHRONIZE_CACHE_10 => {
                self.syncs += 1;
                Some(vec![])
            }
            op::READ_10 | op::READ_16 | op::WRITE_10 | op::WRITE_16 => {
                let wide = c.opcode() & 0x80 != 0;
                let (lba, n) = if wide {
                    (be(&b[2..10]), be(&b[10..14]))
                } else {
                    (be(&b[2..6]), be(&b[7..9]))
                };
                let (from, len) = (lba as usize * bs, n as usize * bs);
                if from + len > self.data.len() {
                    return self.fail(5, 0x21, 0);
                }
                if matches!(c.opcode(), op::READ_10 | op::READ_16) {
                    Some(self.data[from..from + len].to_vec())
                } else if self.wp {
                    self.fail(7, 0x27, 0)
                } else {
                    self.data[from..from + len].copy_from_slice(out);
                    Some(vec![])
                }
            }
            _ => self.fail(5, 0x20, 0),
        }
    }

    /// A whole command as the device sees it: the CBW and any data from the
    /// host in, the data for the host and the CSW out.
    pub fn serve(&mut self, cbw: &[u8], out: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let c = Cbw::decode(cbw).expect("the host sent a CBW");
        let good = self.run(&c.cdb, out);
        let mut data = good.clone().unwrap_or_default();
        data.truncate(c.data_len as usize);
        let moved = if c.dir == Direction::Out {
            out.len()
        } else {
            data.len()
        };
        let csw = Csw {
            tag: c.tag,
            residue: c.data_len - moved as u32,
            status: u8::from(good.is_none()),
        };
        (data, csw.encode().to_vec())
    }
}

/// One command through the transport; the data in, if any.
pub fn exec(
    t: &mut Transport,
    f: &mut Fake,
    cdb: &Cdb,
    dir: Direction,
    len: u32,
    out: &[u8],
) -> Result<(Completion, Vec<u8>), Error> {
    let cbw = t.begin(0, cdb, dir, len)?;
    let (data, csw) = f.serve(&cbw, out);
    let moved = if dir == Direction::Out {
        out.len()
    } else {
        data.len()
    };
    let c = t.complete(moved as u32, &csw)?;
    // Only the relevant part of what came in counts.
    let data = data[..(c.relevant as usize).min(data.len())].to_vec();
    Ok((c, data))
}

/// A command with REQUEST SENSE after a failed status.
pub fn run(
    t: &mut Transport,
    f: &mut Fake,
    cdb: &Cdb,
    dir: Direction,
    len: u32,
    out: &[u8],
) -> Result<Result<Vec<u8>, Sense>, Error> {
    match exec(t, f, cdb, dir, len, out)? {
        (c, d) if c.status == CswStatus::Passed => Ok(Ok(d)),
        _ => {
            let (_, s) = exec(t, f, &cdb::request_sense(96), Direction::In, 96, &[])?;
            Ok(Err(Sense::parse(&s)?))
        }
    }
}

pub fn open(t: &mut Transport, f: &mut Fake) -> Result<Disk, Error> {
    let mut o = Open::new(Limits::default());
    while let Some(r) = o.request() {
        let dir = if r.alloc == 0 {
            Direction::None
        } else {
            Direction::In
        };
        let res = run(t, f, &r.cdb, dir, r.alloc, &[])?;
        let outcome = match &res {
            Ok(d) => Outcome::Good(d),
            Err(s) => Outcome::Check(*s),
        };
        if let Some(d) = o.feed(outcome)? {
            return Ok(d);
        }
    }
    Err(Error::Sequence)
}

pub fn inq() -> Inquiry {
    Inquiry::parse(&inquiry_bytes(0, 0)).unwrap()
}

pub fn transport() -> Transport {
    Transport::new(Default::default())
}

/// One chunk of a transfer, which must move all its bytes; the data in.
pub fn chunk(t: &mut Transport, f: &mut Fake, c: &Chunk, out: &[u8]) -> Result<Vec<u8>, Error> {
    let dir = if c.write {
        Direction::Out
    } else {
        Direction::In
    };
    let (done, data) = exec(t, f, &c.cdb(), dir, c.bytes, out)?;
    done.require(c.bytes)?;
    Ok(data)
}
