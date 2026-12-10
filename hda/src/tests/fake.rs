//! The fake controller and codec the driver's tests run over: a register
//! file that runs the CORB into a codec when CORBWP moves, writes the RIRB
//! (each answer at once, or after the link's delay: `link.rs`), and reads a
//! running stream's BDL as a device would. Included by `tests.rs` and by the
//! `hda_codec` fuzz target (`fuzz/fuzz_targets/hda_codec.rs`), so it names
//! the driver by `hda::` only.

#![allow(dead_code)]

#[path = "link.rs"]
mod link;

use core::cell::{Cell, RefCell};
use core::ptr::NonNull;
use std::collections::BTreeMap;
use std::vec;
use std::vec::Vec;

use devkit::{Dma, DmaError, Host, Mmio, Zone};

use hda::graph::Codec;
use hda::regs::*;
use hda::verb::{Verb, param};
use hda::{Error, Regs};

#[repr(C, align(4096))]
pub struct Page(pub [u8; 4096]);

std::thread_local! {
    /// What the fake host handed out, by device address: (device, CPU, len).
    static MAPPED: RefCell<Vec<(u64, usize, usize)>> = const { RefCell::new(Vec::new()) };
    /// Hosts made on this thread, so each gets device addresses of its own.
    static HOSTS: Cell<u64> = const { Cell::new(0) };
}

/// Where the CPU reaches the device address `device`: the fake device's
/// IOMMU. Only memory the host handed out is reachable.
pub fn cpu_of(device: u64) -> *mut u8 {
    MAPPED.with(|m| {
        m.borrow()
            .iter()
            .find(|&&(at, _, len)| device >= at && device < at + len as u64)
            .map(|&(at, cpu, _)| (cpu + (device - at) as usize) as *mut u8)
            .expect("the device reached memory it was not given")
    })
}

/// Above 4 GiB, as a 64-bit host's DMA memory may be.
pub const HIGH: u64 = 0x40_0000_0000;

/// Pages from the heap at device addresses from `next`; a clock that moves
/// 1 µs a read.
pub struct FakeHost {
    pub memory: Vec<Vec<Page>>,
    pub zones: Vec<Zone>,
    pub clock: Cell<u64>,
    /// The next device address handed out.
    pub next: u64,
    /// Hand out a page less than asked.
    pub short: bool,
}

impl Default for FakeHost {
    fn default() -> FakeHost {
        FakeHost::at(HIGH)
    }
}

impl FakeHost {
    /// Device addresses from `base`, offset 16 MiB for each host made before
    /// on this thread.
    pub fn at(base: u64) -> FakeHost {
        let n = HOSTS.with(|h| {
            h.set(h.get() + 1);
            h.get()
        });
        let next = base + (n << 24);
        FakeHost {
            memory: Vec::new(),
            zones: Vec::new(),
            clock: Cell::new(0),
            next,
            short: false,
        }
    }
}

impl Host for FakeHost {
    fn dma(&mut self, pages: usize, zone: Zone) -> Result<Dma, DmaError> {
        self.zones.push(zone);
        let pages = if self.short { pages - 1 } else { pages };
        let mut block: Vec<Page> = (0..pages.max(1)).map(|_| Page([0; 4096])).collect();
        let cpu = NonNull::new(block.as_mut_ptr().cast::<u8>()).unwrap();
        self.memory.push(block);
        let device = self.next;
        self.next += 0x10_0000;
        let len = pages * 4096;
        MAPPED.with(|m| {
            m.borrow_mut()
                .push((device, cpu.as_ptr() as usize, len.max(4096)))
        });
        // SAFETY: the block lives in `self.memory` (its heap buffer never
        // moves) for as long as the host, and nothing else uses it.
        Ok(unsafe { Dma::new(cpu, device, len) })
    }
    fn mmio(&mut self, _: u8, _: u64, _: u64) -> Result<Mmio, DmaError> {
        Err(DmaError::Unsupported)
    }
    fn irqs(&mut self, _: u16) -> u16 {
        0
    }
    fn wait(&mut self, _: u64, _: u64) -> u64 {
        0
    }
    fn cfg_read(&self, _: u16) -> u32 {
        u32::MAX
    }
    fn cfg_write(&mut self, _: u16, _: u32) {}
    fn now_ns(&self) -> u64 {
        self.clock.set(self.clock.get() + 1_000);
        self.clock.get()
    }
}

/// One codec node: its parameters, configuration default and connections.
#[derive(Clone, Default)]
pub struct Node {
    pub params: BTreeMap<u8, u32>,
    pub config: u32,
    /// The list as the codec reports it: entries (top bit a range end).
    pub conns: Vec<u16>,
    pub long: bool,
    /// CONNECTION_LIST_LENGTH as given, whatever `conns` holds.
    pub length: Option<u32>,
    /// GET_PIN_SENSE's presence, read by read; the last one holds after.
    pub sense: Vec<bool>,
    /// GET_PIN_CONTROL's and GET_EAPD's answers (by verb) before anything
    /// is set; after, the value set last.
    pub gets: BTreeMap<u32, u32>,
}

/// A codec: its nodes, and every set verb it was sent, in order.
#[derive(Clone, Default)]
pub struct FakeCodec {
    pub nodes: BTreeMap<u8, Node>,
    pub sets: Vec<(u8, u32)>,
    /// Answers nothing.
    pub silent: bool,
    /// Answers every query with a seeded random word: all ones, zero or
    /// anything.
    pub chaos: Option<u64>,
    /// GET_CONNECTION_LIST queries answered.
    pub list_reads: usize,
    /// GET_PIN_SENSE queries answered, by node.
    pub sense_reads: BTreeMap<u8, usize>,
}

impl FakeCodec {
    pub fn node(&mut self, nid: u8) -> &mut Node {
        self.nodes.entry(nid).or_default()
    }

    pub fn widget(&mut self, nid: u8, caps: u32) -> &mut Node {
        let n = self.node(nid);
        n.params.insert(param::AUDIO_WIDGET_CAP, caps);
        n
    }

    pub fn random(&mut self) -> u32 {
        let mut x = self.chaos.unwrap_or(1).max(1);
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.chaos = Some(x);
        match x % 8 {
            0 => u32::MAX,
            1 => 0,
            _ => (x >> 16) as u32,
        }
    }

    pub fn answer(&mut self, nid: u8, bits: u32) -> u32 {
        let node = self.nodes.get(&nid).cloned().unwrap_or_default();
        let (verb12, payload) = (bits >> 8, (bits & 0xFF) as u8);
        if verb12 == 0xF02 {
            self.list_reads += 1;
        }
        if self.chaos.is_some() && matches!(verb12, 0xF00 | 0xF02 | 0xF1C) {
            return self.random();
        }
        match verb12 {
            0xF00 => match payload {
                param::CONNECTION_LIST_LENGTH => node
                    .length
                    .unwrap_or(node.conns.len() as u32 | if node.long { 0x80 } else { 0 }),
                p => node.params.get(&p).copied().unwrap_or(0),
            },
            0xF02 => {
                let (per, width) = if node.long { (2, 16) } else { (4, 8) };
                let start = usize::from(payload) / per * per;
                (0..per)
                    .filter_map(|i| node.conns.get(start + i).map(|&e| (i, e)))
                    .fold(0, |w, (i, e)| w | (u32::from(e) << (width * i)))
            }
            0xF1C => node.config,
            0xF07 | 0xF0C => self
                .sets
                .iter()
                .rev()
                .find(|&&(n, b)| n == nid && b >> 8 == verb12 - 0x800)
                .map(|&(_, b)| b & 0xFF)
                .unwrap_or_else(|| node.gets.get(&verb12).copied().unwrap_or(0)),
            0xF09 => {
                let read = self.sense_reads.entry(nid).or_default();
                let at = (*read).min(node.sense.len().saturating_sub(1));
                *read += 1;
                match node.sense.get(at) {
                    Some(true) => 1 << 31,
                    _ => 0,
                }
            }
            _ => {
                self.sets.push((nid, bits));
                0
            }
        }
    }

    pub fn sent(&self, nid: u8, verb: Verb) -> bool {
        self.sets.contains(&(nid, verb.bits()))
    }
}

/// The controller's state beyond its plain register bytes.
pub struct State {
    pub file: [u8; 0x200],
    pub codec: FakeCodec,
    /// The codec addresses present (STATESTS after reset).
    pub present: u16,
    /// The codec's address.
    pub address: u8,
    /// An unsolicited response goes before each answer.
    pub unsolicited: bool,
    /// This one, from the codec itself, goes before each answer too.
    pub chatter: Option<u32>,
    /// CORBRP's reset bit reads back set until cleared (else it clears at once).
    pub sticky_rp_reset: bool,
    /// The controller keeps the answer a silent codec gives too late, and
    /// writes it to the RIRB before the next answer, across a stop and start
    /// of the rings, instead of dropping it.
    pub holds_late: bool,
    /// The late answer kept: (command, value).
    pub late: Option<(usize, u32)>,
    /// Link time, answers on their way, and which answer each command took.
    pub link: link::Link,
    /// What a running stream played: (format, tag, the BDL's buffers' bytes).
    pub played: Option<(u16, u8, Vec<u8>)>,
    /// The size registers' capability nibble (bits 7:4): CORBSIZE's, and
    /// RIRBSIZE's too unless `rirb_size` gives one of its own.
    pub corb_size: u8,
    pub rirb_size: Option<u8>,
    /// Commands the CORB carried.
    pub commands: usize,
    /// Each BDL entry's interrupt-on-completion, as the stream read them.
    pub ioc: Vec<bool>,
    /// Every register write, in order: (offset, value).
    pub writes: Vec<(u64, u64)>,
    /// A bit that never moves, so one wait times out.
    pub stuck: Option<Stuck>,
    /// Garbage in the RIRB: a seed for random entries and write pointers.
    pub hostile_rirb: Option<u64>,
    /// STATESTS reads that show no codec yet.
    pub wake_reads: u32,
    /// Responses since RINTFL was last cleared. At RINTCNT's count (0 is
    /// 256) the CORB stalls until the driver clears RINTFL, and RINTFL is set
    /// only when RIRBCTL's RINTCTL is: as QEMU's ICH6 does, so a driver that
    /// leaves RINTCTL off gets one answer and then none.
    pub responses: u16,
}

/// Which bit of the controller is stuck, and the wait it stalls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stuck {
    /// CORBCTL's RUN never clears: "the rings to stop".
    RingsRun,
    /// GCTL's CRST never clears: "the link to enter reset".
    InReset,
    /// GCTL's CRST never sets: "the link to leave reset".
    OutOfReset,
    /// CORBRP's reset bit never clears.
    CorbRp,
    /// CORBCTL's RUN never sets: "the rings to run".
    RingsIdle,
    /// SDnCTL's SRST never clears: "the stream to leave reset".
    StreamReset,
    /// SDnCTL's RUN never sets: "the stream to run".
    StreamIdle,
    /// SDnCTL's RUN never clears once set: "the stream to stop".
    StreamRuns,
}

pub struct FakeRegs(pub RefCell<State>);

impl FakeRegs {
    pub fn new(codec: FakeCodec) -> FakeRegs {
        let mut file = [0u8; 0x200];
        // ICH6 as QEMU shows it: 4 input and 4 output streams, 64-bit, 1.0.
        file[0..2].copy_from_slice(&0x4401u16.to_le_bytes());
        file[VMAJ as usize] = 1;
        FakeRegs(RefCell::new(State {
            file,
            codec,
            present: 1,
            address: 0,
            unsolicited: false,
            chatter: None,
            sticky_rp_reset: true,
            holds_late: false,
            late: None,
            link: link::Link::default(),
            played: None,
            corb_size: 0x42,
            rirb_size: None,
            commands: 0,
            ioc: Vec::new(),
            writes: Vec::new(),
            stuck: None,
            hostile_rirb: None,
            wake_reads: 0,
            responses: 0,
        }))
    }

    pub fn state(&self) -> std::cell::RefMut<'_, State> {
        self.0.borrow_mut()
    }
}

impl State {
    pub fn get(&self, at: u64, n: usize) -> u64 {
        let a = at as usize;
        let mut v = 0u64;
        for i in (0..n).rev() {
            v = (v << 8) | u64::from(self.file[a + i]);
        }
        v
    }

    pub fn put(&mut self, at: u64, n: usize, value: u64) {
        for i in 0..n {
            self.file[at as usize + i] = (value >> (8 * i)) as u8;
        }
    }

    pub fn ring_base(&self, low: u64) -> *mut u8 {
        cpu_of(self.get(low, 4) | (self.get(low + 4, 4) << 32))
    }

    /// The next of a seeded xorshift's words.
    pub fn chaos(&mut self) -> u64 {
        let mut x = self.hostile_rirb.unwrap_or(1).max(1);
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.hostile_rirb = Some(x);
        x
    }

    /// Up to three garbage entries anywhere in the RIRB, then a write pointer
    /// from anywhere, all ones included.
    pub fn garbage(&mut self) {
        for _ in 0..self.chaos() % 4 {
            let at = (self.chaos() % 256) as usize;
            let (low, high) = (self.chaos() as u32, self.chaos() as u32);
            // SAFETY: inside the driver's RIRB (256 entries of 8 bytes).
            unsafe {
                let p = self.ring_base(RIRBLBASE).add(8 * at).cast::<u32>();
                p.write(low);
                p.add(1).write(high);
            }
        }
        let wp = match self.chaos() % 4 {
            0 => 0xFFFF,
            _ => self.chaos() & 0xFFFF,
        };
        self.put(RIRBWP, 2, wp);
    }

    /// The capability nibble of the size register at `at`.
    pub fn size_cap(&self, at: u64) -> u8 {
        let size = match at {
            RIRBSIZE => self.rirb_size.unwrap_or(self.corb_size),
            _ => self.corb_size,
        };
        size & 0xF0
    }

    pub fn entries(size: u8) -> u16 {
        match size & 3 {
            0 => 2,
            1 => 16,
            _ => 256,
        }
    }

    pub fn respond(&mut self, value: u32, unsolicited: bool) {
        let n = Self::entries(self.get(RIRBSIZE, 1) as u8);
        let wp = ((self.get(RIRBWP, 2) as u16 & 0xFF).wrapping_add(1) % n) as u64;
        let at = unsafe { self.ring_base(RIRBLBASE).add(8 * wp as usize).cast::<u32>() };
        let high = u32::from(self.address) | if unsolicited { 1 << 4 } else { 0 };
        // SAFETY: the driver's RIRB, in a page the fake host handed out.
        unsafe {
            at.write(value);
            at.add(1).write(high);
        }
        self.put(RIRBWP, 2, wp);
        self.link.unread.push_back((unsolicited, 0));
        self.responses = self.responses.saturating_add(1);
        if self.count_reached() && self.get(RIRBCTL, 1) as u8 & RIRBCTL_RINTCTL != 0 {
            let sts = self.get(RIRBSTS, 1) | u64::from(RIRBSTS_RINTFL);
            self.put(RIRBSTS, 1, sts);
        }
    }

    /// An unsolicited response from the codec at `codec`, as the link
    /// brings it: the controller drops it while GCTL.UNSOL is off.
    pub fn unsolicited_from(&mut self, codec: u8, value: u32) -> bool {
        if self.get(GCTL, 4) as u32 & GCTL_UNSOL == 0 {
            return false;
        }
        let address = core::mem::replace(&mut self.address, codec);
        self.respond(value, true);
        self.address = address;
        true
    }

    /// Whether RINTCNT's responses have come since RINTFL was cleared.
    fn count_reached(&self) -> bool {
        let count = match self.get(RINTCNT, 2) as u16 & 0xFF {
            0 => 256,
            n => n,
        };
        self.responses >= count
    }

    pub fn run_corb(&mut self) {
        if self.get(CORBCTL, 1) as u8 & RING_RUN == 0 || self.get(RIRBCTL, 1) as u8 & RING_RUN == 0
        {
            return;
        }
        let n = Self::entries(self.get(CORBSIZE, 1) as u8);
        let wp = self.get(CORBWP, 2) as u16 % n;
        let mut rp = self.get(CORBRP, 2) as u16 % n;
        while rp != wp && !self.count_reached() {
            rp = (rp + 1) % n;
            // SAFETY: the driver's CORB, in a page the fake host handed out.
            let cmd = unsafe {
                self.ring_base(CORBLBASE)
                    .add(4 * rp as usize)
                    .cast::<u32>()
                    .read()
            };
            assert_eq!(
                (cmd >> 28) as u8,
                self.address,
                "a command to codec {}",
                cmd >> 28
            );
            self.commands += 1;
            let command = self.command_at(rp);
            self.link.words.insert(command, cmd);
            if self.codec.silent {
                if self.holds_late {
                    let value = self.codec.answer((cmd >> 20) as u8, cmd & 0xF_FFFF);
                    self.late = Some((command, value));
                }
                continue;
            }
            if let Some((late, value)) = self.late.take() {
                self.write_answer(late, value);
            }
            if self.unsolicited {
                self.respond(0xDEAD_BEEF, true);
            }
            if let Some(value) = self.chatter
                && self.get(GCTL, 4) as u32 & GCTL_UNSOL != 0
            {
                self.respond(value, true);
            }
            let value = self.codec.answer((cmd >> 20) as u8, cmd & 0xF_FFFF);
            let garbage = self.hostile_rirb.is_some() && !self.chaos().is_multiple_of(3);
            match garbage {
                true => self.garbage(),
                false => self.send_answer(command, value),
            }
        }
        self.put(CORBRP, 2, u64::from(rp));
    }

    pub fn run_stream(&mut self, sd_base: u64) {
        let bdl = cpu_of(self.get(sd_base + SD_BDPL, 4) | (self.get(sd_base + SD_BDPU, 4) << 32))
            as *const u8;
        let lvi = self.get(sd_base + SD_LVI, 2) as usize;
        let cbl = self.get(sd_base + SD_CBL, 4) as usize;
        let mut bytes = Vec::new();
        for i in 0..=lvi {
            // SAFETY: the driver's BDL and buffers, in pages the fake host
            // handed out, read as the device would.
            unsafe {
                let e = bdl.add(16 * i);
                let addr = cpu_of(e.cast::<u64>().read()) as *const u8;
                let len = e.add(8).cast::<u32>().read() as usize;
                self.ioc.push(e.add(12).cast::<u32>().read() & 1 != 0);
                bytes.extend_from_slice(std::slice::from_raw_parts(addr, len));
            }
        }
        assert_eq!(bytes.len(), cbl, "the BDL covers the cyclic buffer");
        let fmt = self.get(sd_base + SD_FMT, 2) as u16;
        let tag = (self.get(sd_base + SD_CTL2, 1) >> 4) as u8;
        self.played = Some((fmt, tag, bytes));
        self.put(sd_base + SD_LPIB, 4, (cbl / 2) as u64);
    }
}

impl FakeRegs {
    pub fn write(&self, at: u64, n: usize, value: u64) {
        let mut s = self.state();
        s.tick();
        s.writes.push((at, value));
        let stream_ctl = at >= SD_BASE && (at - SD_BASE) % SD_STRIDE == SD_CTL0;
        let value = match (s.stuck, at) {
            (Some(Stuck::RingsRun), CORBCTL) => value | u64::from(RING_RUN),
            (Some(Stuck::RingsIdle), CORBCTL) => value & !u64::from(RING_RUN),
            (Some(Stuck::InReset), GCTL) => value | 1,
            (Some(Stuck::OutOfReset), GCTL) => value & !1,
            (Some(Stuck::CorbRp), CORBRP) => u64::from(CORBRP_RST),
            (Some(Stuck::StreamReset), _) if stream_ctl => value | u64::from(SD_SRST),
            (Some(Stuck::StreamIdle), _) if stream_ctl => value & !u64::from(SD_RUN),
            (Some(Stuck::StreamRuns), _) if stream_ctl && s.get(at, 1) as u8 & SD_RUN != 0 => {
                value | u64::from(SD_RUN)
            }
            _ => value,
        };
        let s_stuck_rp = s.stuck == Some(Stuck::CorbRp);
        match at {
            GCTL => {
                let was = s.get(GCTL, 4) & 1;
                s.put(GCTL, 4, value);
                if was == 0 && value & 1 == 1 {
                    let present = s.present;
                    s.put(STATESTS, 2, u64::from(present));
                }
            }
            RIRBSTS => {
                s.entry_read();
                let old = s.get(at, n);
                s.put(at, n, old & !value);
                if old & value & u64::from(RIRBSTS_RINTFL) != 0 {
                    s.responses = 0;
                    s.run_corb();
                }
            }
            STATESTS | CORBSTS => {
                let old = s.get(at, n);
                s.put(at, n, old & !value);
            }
            CORBRP => {
                let keep = s_stuck_rp || (s.sticky_rp_reset && value & u64::from(CORBRP_RST) != 0);
                s.put(CORBRP, 2, if keep { u64::from(CORBRP_RST) } else { 0 });
            }
            RIRBWP => {
                if value & u64::from(RIRBWP_RST) != 0 {
                    s.put(RIRBWP, 2, 0);
                    s.rirb_reset();
                }
            }
            RIRBCTL => {
                let ran = s.get(RIRBCTL, 1) as u8 & RING_RUN != 0;
                s.put(at, n, value);
                if !ran && value as u8 & RING_RUN != 0 {
                    s.rirb_runs();
                }
            }
            CORBSIZE | RIRBSIZE => {
                let cap = u64::from(s.size_cap(at));
                s.put(at, 1, cap | (value & 3));
            }
            CORBWP => {
                s.put(CORBWP, 2, value);
                s.command_written(value as u16 & 0xFF);
                s.run_corb();
            }
            at if at >= SD_BASE && (at - SD_BASE) % SD_STRIDE == SD_STS => {
                let old = s.get(at, 1);
                s.put(at, 1, old & !value);
            }
            at if at >= SD_BASE && (at - SD_BASE) % SD_STRIDE == SD_CTL0 => {
                let was = s.get(at, 1) as u8;
                s.put(at, 1, value);
                if value as u8 & SD_RUN != 0 && was & SD_RUN == 0 {
                    s.run_stream(at);
                }
            }
            _ => s.put(at, n, value),
        }
    }
}

impl Regs for FakeRegs {
    fn read8(&self, offset: u64) -> u8 {
        let mut s = self.state();
        s.tick();
        match offset {
            // The size registers' capability nibble is the controller's.
            CORBSIZE | RIRBSIZE => s.size_cap(offset) | (s.get(offset, 1) as u8 & 3),
            _ => s.get(offset, 1) as u8,
        }
    }
    fn read16(&self, offset: u64) -> u16 {
        let mut s = self.state();
        s.tick();
        if offset == STATESTS && s.wake_reads > 0 {
            s.wake_reads -= 1;
            return 0;
        }
        s.get(offset, 2) as u16
    }
    fn read32(&self, offset: u64) -> u32 {
        let mut s = self.state();
        s.tick();
        s.get(offset, 4) as u32
    }
    fn write8(&self, offset: u64, value: u8) {
        self.write(offset, 1, value.into());
    }
    fn write16(&self, offset: u64, value: u16) {
        self.write(offset, 2, value.into());
    }
    fn write32(&self, offset: u64, value: u32) {
        self.write(offset, 4, value.into());
    }
}

impl Regs for &FakeRegs {
    fn read8(&self, offset: u64) -> u8 {
        (*self).read8(offset)
    }
    fn read16(&self, offset: u64) -> u16 {
        (*self).read16(offset)
    }
    fn read32(&self, offset: u64) -> u32 {
        (*self).read32(offset)
    }
    fn write8(&self, offset: u64, value: u8) {
        (*self).write8(offset, value)
    }
    fn write16(&self, offset: u64, value: u16) {
        (*self).write16(offset, value)
    }
    fn write32(&self, offset: u64, value: u32) {
        (*self).write32(offset, value)
    }
}

/// Widget capability words: the type in bits 23:20 and the flags below.
pub const STEREO: u32 = 1;
pub const IN_AMP: u32 = 1 << 1;
pub const OUT_AMP: u32 = 1 << 2;
pub const AMP_OVERRIDE: u32 = 1 << 3;
pub const FORMAT_OVERRIDE: u32 = 1 << 4;
pub const CONN_LIST: u32 = 1 << 8;
pub const DIGITAL: u32 = 1 << 9;
pub const POWER: u32 = 1 << 10;
pub const DAC: u32 = 0x0 << 20;
pub const ADC: u32 = 0x1 << 20;
pub const MIXER: u32 = 0x2 << 20;
pub const SELECTOR: u32 = 0x3 << 20;
pub const PIN: u32 = 0x4 << 20;
pub const PIN_OUT: u32 = 1 << 4;
pub const PIN_IN: u32 = 1 << 5;
pub const PIN_HP: u32 = 1 << 3;
pub const PIN_EAPD: u32 = 1 << 16;
/// Pin caps: presence detect, and a sense measurement needed first.
pub const PRESENCE: u32 = 1 << 2;
pub const TRIGGER: u32 = 1 << 1;
/// Widget caps: unsolicited responses.
pub const UNSOL: u32 = 1 << 7;
/// Configuration defaults: a jack's line out, speaker, headphones, line in;
/// and a pin wired to nothing.
pub const LINE_OUT: u32 = 0x0101_0010;
pub const SPEAKER: u32 = 0x9017_0110;
pub const HEADPHONES: u32 = 0x0221_4020;
pub const LINE_IN: u32 = 0x0181_3030;
pub const NOTHING: u32 = 0x4000_00F0;

/// QEMU's `hda-duplex` codec, as its graph reads through the verbs: the root
/// (vendor 1af4, QEMU's), one audio function group at node 1 with nodes 2 to 5:
/// a DAC (2) feeding a line-out pin (3), and a line-in pin (5) feeding an ADC
/// (4). The node numbers and the shape are QEMU's; the capability words here
/// are this test's, written from the spec, and PR 2's boot logs the real ones.
pub fn qemu_duplex() -> FakeCodec {
    let mut c = FakeCodec::default();
    c.node(0).params.extend([
        (param::VENDOR_ID, 0x1AF4_0022),
        (param::NODE_COUNT, 0x0001_0001),
    ]);
    c.node(1).params.extend([
        (param::FUNCTION_GROUP_TYPE, 0x01),
        (param::NODE_COUNT, 0x0002_0004),
        (param::OUT_AMP_CAP, 0x8003_4A4A),
        (param::IN_AMP_CAP, 0x8003_4A4A),
    ]);
    c.widget(2, DAC | STEREO | OUT_AMP | FORMAT_OVERRIDE);
    let pin = c.widget(3, PIN | STEREO | CONN_LIST);
    pin.params.insert(param::PIN_CAP, PIN_OUT);
    pin.config = LINE_OUT;
    pin.conns = vec![2];
    c.widget(4, ADC | STEREO | IN_AMP | CONN_LIST).conns = vec![5];
    let input = c.widget(5, PIN | STEREO);
    input.params.insert(param::PIN_CAP, PIN_IN);
    input.config = LINE_IN;
    c
}

pub const SPEAKER_PIN: u8 = 0x14;
pub const HP_PIN: u8 = 0x15;

/// A laptop's codec: DAC 2 feeding an internal speaker (0x14, EAPD, an
/// output amplifier) and a headphone jack (0x15, presence detect,
/// unsolicited responses, EAPD, an output amplifier), nothing plugged in.
pub fn laptop() -> FakeCodec {
    let mut c = FakeCodec::default();
    c.node(0).params.extend([
        (param::VENDOR_ID, 0x10EC_0269),
        (param::NODE_COUNT, 0x0001_0001),
    ]);
    c.node(1).params.extend([
        (param::FUNCTION_GROUP_TYPE, 0x01),
        (param::NODE_COUNT, 0x0002_0016),
        (param::OUT_AMP_CAP, 0x8005_4040),
    ]);
    c.widget(0x02, DAC | STEREO | OUT_AMP);
    let speaker = c.widget(SPEAKER_PIN, PIN | STEREO | OUT_AMP | CONN_LIST);
    speaker.params.insert(param::PIN_CAP, PIN_OUT | PIN_EAPD);
    speaker.config = SPEAKER;
    speaker.conns = vec![0x02];
    let hp = c.widget(HP_PIN, PIN | STEREO | OUT_AMP | CONN_LIST | UNSOL);
    hp.params
        .insert(param::PIN_CAP, PIN_OUT | PIN_HP | PIN_EAPD | PRESENCE);
    hp.config = HEADPHONES;
    hp.conns = vec![0x02];
    hp.sense = vec![false];
    c
}

impl Codec for FakeCodec {
    fn verb(&mut self, nid: u8, verb: Verb) -> Result<u32, Error> {
        Ok(self.answer(nid, verb.bits()))
    }
}

/// Forgets the memory earlier hosts handed out, so a fuzz process that makes a
/// host per input does not keep a growing table (each host's device addresses
/// are its own, so nothing live is lost).
pub fn forget() {
    MAPPED.with(|m| m.borrow_mut().clear());
}
