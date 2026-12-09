//! The controller: reset, the CORB and RIRB (HD Audio 1.0a sections 4.3 and
//! 4.4), commands to a codec, setting up an output path, and one output
//! stream playing the tone. It reaches memory and time through a
//! [`devkit::Host`] and the registers through [`Regs`], so the same code runs
//! on the kernel's host now and on `audiod`'s later.

use core::ptr::NonNull;

use devkit::{Dma, Host, Mmio, Zone};

use crate::Error;
use crate::graph::{self, Codec, FunctionGroup, Path};
use crate::regs::*;
use crate::stream::{self, Format};
use crate::verb::{self, Device, Kind, PIN_HP_ENABLE, PIN_OUT_ENABLE, Response, Verb, param};

/// The controller's registers at their own offsets and widths.
pub trait Regs {
    fn read8(&self, offset: u64) -> u8;
    fn read16(&self, offset: u64) -> u16;
    fn read32(&self, offset: u64) -> u32;
    fn write8(&self, offset: u64, value: u8);
    fn write16(&self, offset: u64, value: u16);
    fn write32(&self, offset: u64, value: u32);
}

impl Regs for Mmio {
    fn read8(&self, offset: u64) -> u8 {
        Mmio::read8(self, offset)
    }
    fn read16(&self, offset: u64) -> u16 {
        Mmio::read16(self, offset)
    }
    fn read32(&self, offset: u64) -> u32 {
        Mmio::read32(self, offset)
    }
    fn write8(&self, offset: u64, value: u8) {
        Mmio::write8(self, offset, value);
    }
    fn write16(&self, offset: u64, value: u16) {
        Mmio::write16(self, offset, value);
    }
    fn write32(&self, offset: u64, value: u32) {
        Mmio::write32(self, offset, value);
    }
}

/// How long a reset or a ring may take to answer.
const RESET_NS: u64 = 100_000_000;
/// How long a codec may take to answer one command.
const RESPONSE_NS: u64 = 10_000_000;
/// After CRST, codecs ask for an address within 521 µs (section 5.5.1);
/// STATESTS is polled for up to 100 ms.
const CODEC_WAKE_NS: u64 = 100_000_000;
/// The most commands one bring-up sends: a real codec's walk takes a few
/// hundred, and a hostile one's would otherwise run to millions.
pub const VERB_BUDGET: u32 = 4096;

const BRING_UP_OVER: &str = "over 4096 commands in one bring-up";
const RESTART_OVER: &str = "over 4096 commands restarting the rings";
const NOT_THE_VENDOR: &str = "after the rings restarted, the vendor read back is not the codec's";

/// Unsolicited responses held for [`Controller::next_unsolicited`]; later
/// ones are counted in [`Controller::unsolicited_dropped`] and lost.
pub const UNSOLICITED_HELD: usize = 16;

/// The stream tag the output stream and its DAC share (1 to 15).
pub const STREAM_TAG: u8 = 1;
/// The tone's buffer: two pages, one BDL entry each, played round and round.
pub const BUFFER_PAGES: usize = 2;
const PAGE: usize = 4096;
/// Within the rings' page: the CORB (up to 256 entries of 4 bytes), the RIRB
/// (up to 256 of 8) and the BDL, each 128-byte aligned.
const CORB_AT: usize = 0;
const RIRB_AT: usize = 1024;
const BDL_AT: usize = 3072;

/// What [`Controller::open`] found and set up, for the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Opened {
    pub version: (u8, u8),
    /// STATESTS: bit n is a codec at address n.
    pub codecs: u16,
    pub codec: u8,
    pub vendor: u32,
    pub group: FunctionGroup,
    pub path: Path,
    /// The format the DAC was given.
    pub format: Format,
}

/// The tone [`Controller::start_tone`] started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tone {
    /// The stream descriptor it plays on.
    pub stream: u8,
    pub format: Format,
    /// The cyclic buffer's length in bytes.
    pub buffer: u32,
}

/// Both, from [`Controller::play_tone`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Playing {
    pub opened: Opened,
    pub tone: Tone,
}

pub struct Controller<H: Host, R: Regs> {
    host: H,
    regs: R,
    rings: Option<Dma>,
    buffer: Option<Dma>,
    corb_entries: u16,
    rirb_entries: u16,
    corb_wp: u16,
    rirb_rp: u16,
    codec: u8,
    /// The codec's vendor as [`Controller::open`] read it, which
    /// [`Controller::restart_rings`] reads again.
    vendor: u32,
    /// The stream descriptor programmed, from its reset on; the teardown
    /// stops and clears it.
    stream: Option<u8>,
    /// Buffer completions interrupt (IOC, the stream's SIE and GIE).
    interrupts: bool,
    /// The rings' bases are written and their DMA may run.
    rings_on: bool,
    /// A command went unanswered and stopped the rings, which
    /// [`Controller::restart_rings`] may start again; a teardown's stop is
    /// for good.
    unanswered: bool,
    /// Commands sent since the bring-up or the round began, against
    /// [`VERB_BUDGET`].
    verbs: u32,
    /// The error when [`VERB_BUDGET`] runs out: which work it was.
    over_budget: &'static str,
    /// Unsolicited responses read from the RIRB and not yet taken, oldest
    /// first, from any codec.
    unsolicited: [Response; UNSOLICITED_HELD],
    held: usize,
    dropped: u32,
}

impl<H: Host, R: Regs> Controller<H, R> {
    pub fn new(host: H, regs: R) -> Self {
        Controller {
            host,
            regs,
            rings: None,
            buffer: None,
            corb_entries: 0,
            rirb_entries: 0,
            corb_wp: 0,
            rirb_rp: 0,
            codec: 0,
            vendor: 0,
            stream: None,
            interrupts: false,
            rings_on: false,
            unanswered: false,
            verbs: 0,
            over_budget: BRING_UP_OVER,
            unsolicited: [Response::from_entry(0, 0); UNSOLICITED_HELD],
            held: 0,
            dropped: 0,
        }
    }

    pub fn host_mut(&mut self) -> &mut H {
        &mut self.host
    }

    /// Has the tone's stream interrupt at each buffer's end (each BDL entry's
    /// IOC, the stream's interrupt enable and the global one); off, it is
    /// polled. Set before [`Controller::start_tone`].
    pub fn set_interrupts(&mut self, on: bool) {
        self.interrupts = on;
    }

    /// The stream descriptor the tone will play on: the first output one.
    pub fn output_stream(&self) -> Result<u8, Error> {
        match streams(self.regs.read16(GCAP)) {
            (_, 0, _) => Err(Error::NoOutputStream),
            (inputs, _, _) => Ok(inputs),
        }
    }

    /// The controller out of reset, the rings running, and the first codec's
    /// output path powered, unmuted and its DAC pointed at the stream, still
    /// silent: no stream runs yet. Its commands count against
    /// [`VERB_BUDGET`]; on any error the rings are torn down.
    pub fn open(&mut self) -> Result<Opened, Error> {
        self.renew_budget(BRING_UP_OVER);
        let opened = self.bring_up();
        if opened.is_err() {
            let _ = self.teardown();
        }
        opened
    }

    fn bring_up(&mut self) -> Result<Opened, Error> {
        let version = (self.regs.read8(VMAJ), self.regs.read8(VMIN));
        let codecs = self.reset()?;
        if codecs == 0 {
            return Err(Error::NoCodec);
        }
        self.codec = codecs.trailing_zeros() as u8;
        self.start_rings()?;
        let vendor = self.verb(0, Verb::get_parameter(param::VENDOR_ID))?;
        self.vendor = vendor;
        let group = graph::audio_function_group(self)?;
        let path = graph::output_path(self, &group)?;
        let format = Format::STEREO_48K_16;
        self.open_path(&group, &path, format)?;
        Ok(Opened {
            version,
            codecs,
            codec: self.codec,
            vendor,
            group,
            path,
            format,
        })
    }

    /// The first output stream running on the tone, in `opened`'s format. On
    /// any error the stream and the rings are torn down, so no DMA is left
    /// running.
    pub fn start_tone(&mut self, opened: &Opened) -> Result<Tone, Error> {
        let (stream, buffer) = match self.start_stream(opened.format) {
            Ok(started) => started,
            Err(e) => {
                let _ = self.teardown();
                return Err(e);
            }
        };
        Ok(Tone {
            stream,
            format: opened.format,
            buffer,
        })
    }

    /// [`Controller::open`], then [`Controller::start_tone`].
    pub fn play_tone(&mut self) -> Result<Playing, Error> {
        let opened = self.open()?;
        let tone = self.start_tone(&opened)?;
        Ok(Playing { opened, tone })
    }

    /// The output stream's position in its buffer, in bytes (SDnLPIB): it
    /// moves while the stream runs.
    pub fn position(&self) -> Option<u32> {
        self.stream.map(|s| self.regs.read32(sd(s, SD_LPIB)))
    }

    /// Stops the stream and the rings, leaving the controller out of reset and
    /// no DMA pointed at memory: the first step that timed out is returned,
    /// though every step is taken.
    pub fn stop(&mut self) -> Result<(), Error> {
        self.teardown()
    }

    /// The one teardown (stop and every error after DMA was on): interrupts
    /// off, the stream's RUN cleared and waited out, the stream reset, its
    /// BDL, length and last index zeroed; then the rings stopped, waited out,
    /// and their bases zeroed.
    fn teardown(&mut self) -> Result<(), Error> {
        if self.interrupts {
            self.regs.write32(INTCTL, 0);
        }
        let mut first: Option<Error> = None;
        let mut note = |r: Result<(), Error>| {
            if let Err(e) = r {
                first.get_or_insert(e);
            }
        };
        if let Some(s) = self.stream.take() {
            self.regs.write8(sd(s, SD_CTL0), 0);
            note(self.wait("the stream to stop", RESET_NS, |r| {
                r.read8(sd(s, SD_CTL0)) & SD_RUN == 0
            }));
            self.regs.write8(sd(s, SD_CTL0), SD_SRST);
            let _ = self.wait("the stream to enter reset", 1_000_000, |r| {
                r.read8(sd(s, SD_CTL0)) & SD_SRST != 0
            });
            self.regs.write8(sd(s, SD_CTL0), 0);
            note(self.wait("the stream to leave reset", RESET_NS, |r| {
                r.read8(sd(s, SD_CTL0)) & SD_SRST == 0
            }));
            self.regs.write32(sd(s, SD_BDPL), 0);
            self.regs.write32(sd(s, SD_BDPU), 0);
            self.regs.write32(sd(s, SD_CBL), 0);
            self.regs.write16(sd(s, SD_LVI), 0);
        }
        if self.rings_on {
            note(self.stop_rings());
        }
        self.unanswered = false;
        first.map_or(Ok(()), Err)
    }

    /// Stops the CORB and RIRB, waits for them, and zeroes their bases.
    fn stop_rings(&mut self) -> Result<(), Error> {
        self.regs.write8(CORBCTL, 0);
        self.regs.write8(RIRBCTL, 0);
        let stopped = self.wait("the rings to stop", RESET_NS, |r| {
            r.read8(CORBCTL) & RING_RUN == 0 && r.read8(RIRBCTL) & RING_RUN == 0
        });
        for base in [CORBLBASE, CORBUBASE, RIRBLBASE, RIRBUBASE] {
            self.regs.write32(base, 0);
        }
        self.rings_on = false;
        stopped
    }

    fn wait(&self, what: &'static str, ns: u64, done: impl Fn(&R) -> bool) -> Result<(), Error> {
        let start = self.host.now_ns();
        loop {
            if done(&self.regs) {
                return Ok(());
            }
            if self.host.now_ns().wrapping_sub(start) > ns {
                return Err(Error::Timeout(what));
            }
            core::hint::spin_loop();
        }
    }

    /// Resets the link (section 4.2.2) and returns STATESTS, the codecs that
    /// woke.
    pub fn reset(&mut self) -> Result<u16, Error> {
        self.regs.write8(CORBCTL, 0);
        self.regs.write8(RIRBCTL, 0);
        self.wait("the rings to stop", RESET_NS, |r| {
            r.read8(CORBCTL) & RING_RUN == 0 && r.read8(RIRBCTL) & RING_RUN == 0
        })?;
        let gctl = self.regs.read32(GCTL);
        self.regs.write32(GCTL, gctl & !GCTL_CRST);
        self.wait("the link to enter reset", RESET_NS, |r| {
            r.read32(GCTL) & GCTL_CRST == 0
        })?;
        self.host.delay(100_000);
        self.regs.write32(GCTL, (gctl | GCTL_CRST) & !GCTL_UNSOL);
        self.wait("the link to leave reset", RESET_NS, |r| {
            r.read32(GCTL) & GCTL_CRST != 0
        })?;
        // A codec that never wakes leaves STATESTS 0: that is NoCodec, not a
        // timeout.
        let _ = self.wait("a codec to wake", CODEC_WAKE_NS, |r| {
            r.read16(STATESTS) & 0x7FFF != 0
        });
        let codecs = self.regs.read16(STATESTS) & 0x7FFF;
        self.regs.write16(STATESTS, codecs);
        Ok(codecs)
    }

    fn zone(&self) -> Zone {
        match self.regs.read16(GCAP) & GCAP_64OK {
            0 => Zone::Below4G,
            _ => Zone::Any,
        }
    }

    /// `pages` of DMA memory, checked: as long as asked, 128-byte aligned for
    /// the device (the rings, the BDL and the buffers all need that), and
    /// below 4 GiB without 64OK.
    fn dma(&mut self, pages: usize) -> Result<Dma, Error> {
        let zone = self.zone();
        let memory = self.host.dma(pages, zone).map_err(Error::Dma)?;
        if memory.len() < pages * PAGE {
            return Err(Error::Dma(devkit::DmaError::NoMemory));
        }
        if !memory.device().is_multiple_of(stream::BDL_ALIGN) {
            return Err(Error::Dma(devkit::DmaError::OutOfRange));
        }
        let end = memory.device().checked_add(memory.len() as u64);
        if zone == Zone::Below4G && end.is_none_or(|e| e > 1 << 32) {
            return Err(Error::Dma(devkit::DmaError::OutOfRange));
        }
        Ok(memory)
    }

    /// Sets up and starts the CORB and RIRB in one page (sections 4.4.1.3 and
    /// 4.4.2.2), after [`Controller::reset`] stopped them. The page is taken
    /// once and kept however a start ends: the host never frees DMA memory,
    /// so each restart that failed would otherwise lose one.
    fn start_rings(&mut self) -> Result<(), Error> {
        let base = match &self.rings {
            Some(rings) => rings.device(),
            None => {
                let rings = self.dma(1)?;
                let base = rings.device();
                self.rings = Some(rings);
                base
            }
        };
        let (corb_size, corb_entries) =
            ring_size(self.regs.read8(CORBSIZE)).ok_or(Error::Unsupported("no CORB size"))?;
        let (rirb_size, rirb_entries) =
            ring_size(self.regs.read8(RIRBSIZE)).ok_or(Error::Unsupported("no RIRB size"))?;
        self.rings_on = true;
        self.regs.write8(CORBSIZE, corb_size);
        self.regs.write32(CORBLBASE, (base + CORB_AT as u64) as u32);
        self.regs
            .write32(CORBUBASE, ((base + CORB_AT as u64) >> 32) as u32);
        // The read pointer's reset: some controllers show the bit set before
        // it is cleared, others clear it at once; only its clearing is waited.
        self.regs.write16(CORBRP, CORBRP_RST);
        let _ = self.wait("the CORB read pointer reset", 1_000_000, |r| {
            r.read16(CORBRP) & CORBRP_RST != 0
        });
        self.regs.write16(CORBRP, 0);
        self.wait("the CORB read pointer to leave reset", RESET_NS, |r| {
            r.read16(CORBRP) & CORBRP_RST == 0
        })?;
        self.regs.write16(CORBWP, 0);
        self.regs.write8(RIRBSIZE, rirb_size);
        self.regs.write32(RIRBLBASE, (base + RIRB_AT as u64) as u32);
        self.regs
            .write32(RIRBUBASE, ((base + RIRB_AT as u64) >> 32) as u32);
        self.regs.write16(RIRBWP, RIRBWP_RST);
        // RINTFL after every response, cleared after each is read. A
        // controller may hold the CORB at RINTCNT's count until RINTFL is
        // cleared, and sets RINTFL only with RINTCTL on: so RINTCTL is on,
        // though the response interrupt (INTCTL's CIE) stays off and the RIRB
        // is polled.
        self.regs.write16(RINTCNT, 1);
        self.regs.write8(RIRBSTS, RIRBSTS_RINTFL | RIRBSTS_OIS);
        self.corb_entries = corb_entries;
        self.rirb_entries = rirb_entries;
        self.corb_wp = 0;
        self.rirb_rp = 0;
        self.held = 0;
        self.regs.write8(RIRBCTL, RING_RUN | RIRBCTL_RINTCTL);
        self.regs.write8(CORBCTL, RING_RUN);
        self.wait("the rings to run", RESET_NS, |r| {
            r.read8(CORBCTL) & RING_RUN != 0 && r.read8(RIRBCTL) & RING_RUN != 0
        })
    }

    fn rings_ptr(&self) -> Result<NonNull<u8>, Error> {
        match (&self.rings, self.rings_on) {
            (Some(rings), true) => Ok(rings.cpu()),
            _ => Err(Error::Unsupported("the rings are not running")),
        }
    }

    /// Sends one command to the codec and waits for its answer; unsolicited
    /// responses, and any from another codec, are passed over. An answer
    /// carries no tag, so after a command goes unanswered the rings are
    /// stopped: a late answer is never taken for the next command's.
    pub fn command(&mut self, nid: u8, verb: Verb) -> Result<u32, Error> {
        let rings = self.rings_ptr()?;
        self.verbs += 1;
        if self.verbs > VERB_BUDGET {
            return Err(Error::Codec(self.over_budget));
        }
        let entry = verb::command(self.codec, nid, verb);
        self.corb_wp = (self.corb_wp + 1) % self.corb_entries;
        let at = CORB_AT + 4 * usize::from(self.corb_wp);
        // SAFETY: the CORB lies in the rings' page, `at` + 4 inside it (256
        // entries of 4 bytes from 0), and the controller reads it only after
        // CORBWP moves.
        unsafe {
            rings
                .as_ptr()
                .add(at)
                .cast::<u32>()
                .write_volatile(entry.to_le())
        };
        self.regs.write16(CORBWP, self.corb_wp);
        let start = self.host.now_ns();
        loop {
            let wp = self.regs.read16(RIRBWP) & 0xFF;
            while self.rirb_rp != wp % self.rirb_entries {
                let response = self.next_entry(rings);
                if !response.unsolicited && response.codec == self.codec {
                    return Ok(response.value);
                }
            }
            if self.host.now_ns().wrapping_sub(start) > RESPONSE_NS {
                let _ = self.stop_rings();
                self.unanswered = true;
                return Err(Error::NoResponse {
                    nid,
                    verb: verb.bits(),
                });
            }
            core::hint::spin_loop();
        }
    }

    /// Reads the RIRB entry after the read pointer and moves past it. An
    /// unsolicited one is held for [`Controller::next_unsolicited`].
    fn next_entry(&mut self, rings: NonNull<u8>) -> Response {
        self.rirb_rp = (self.rirb_rp + 1) % self.rirb_entries;
        let at = RIRB_AT + 8 * usize::from(self.rirb_rp);
        // SAFETY: the RIRB lies in the rings' page (256 entries of 8 bytes
        // from 1024), and the controller wrote this entry before moving
        // RIRBWP past it.
        let (low, high) = unsafe {
            let p = rings.as_ptr().add(at).cast::<u32>();
            (
                u32::from_le(p.read_volatile()),
                u32::from_le(p.add(1).read_volatile()),
            )
        };
        self.regs.write8(RIRBSTS, RIRBSTS_RINTFL | RIRBSTS_OIS);
        let response = Response::from_entry(low, high);
        if response.unsolicited {
            match self.unsolicited.get_mut(self.held) {
                Some(slot) => {
                    *slot = response;
                    self.held += 1;
                }
                None => self.dropped = self.dropped.saturating_add(1),
            }
        }
        response
    }

    /// Has the controller pass on the codecs' unsolicited responses
    /// (GCTL.UNSOL; section 4.4.2.2), which a reset turns off.
    pub fn enable_unsolicited(&mut self) {
        let gctl = self.regs.read32(GCTL);
        self.regs.write32(GCTL, gctl | GCTL_UNSOL);
    }

    /// Turns GCTL.UNSOL off again, for a codec whose jacks are not serviced:
    /// the controller then drops unsolicited responses, where they would
    /// otherwise fill a RIRB nobody reads.
    pub fn disable_unsolicited(&mut self) {
        let gctl = self.regs.read32(GCTL);
        self.regs.write32(GCTL, gctl & !GCTL_UNSOL);
    }

    /// Starts the rings again once a command went unanswered and stopped
    /// them ([`Controller::command`]), for a caller that services the jacks
    /// on: a codec that missed a command (across a power transition, say)
    /// may answer the next round's. The unsolicited responses held are let
    /// go, as the round's reads find each pin's state. An answer that came
    /// while the rings were stopped should have been dropped by the
    /// controller; one that held it, and wrote it once the RIRB ran again,
    /// would hand it to the next command, and each later answer a command
    /// late for one round, with no tag to tell. So what the RIRB holds once
    /// the rings run is passed over, and what comes in one answer's wait
    /// (10 ms) after, the rings running: a controller may write what it held
    /// some microseconds on, not at once. Then the codec is asked its vendor
    /// (VENDOR_ID on node 0), and the rings run on through one more answer's
    /// wait, what came in it passed over too: an answer the codec gave late,
    /// the vendor's own if another was taken for it, comes there and not in
    /// the round. A vendor other than the one [`Controller::open`]
    /// read is an error, and the rings are left running: a stop would have
    /// the controller hold one more late answer. It does nothing while the
    /// rings run, and nothing after [`Controller::stop`] or a failed
    /// bring-up: that stop is for good. If they do not start, they are
    /// stopped again.
    pub fn restart_rings(&mut self) -> Result<(), Error> {
        if !self.unanswered || self.rings_on {
            return Ok(());
        }
        if let Err(e) = self.start_rings() {
            let _ = self.stop_rings();
            return Err(e);
        }
        self.unanswered = false;
        self.renew_budget(RESTART_OVER);
        // What a controller that held answers wrote as the RIRB ran, and
        // what it writes in the answer's wait after.
        self.poll_responses()?;
        self.pass_over_a_wait()?;
        // Unanswered, the command stops the rings and leaves them to restart.
        let vendor = self.command(0, Verb::get_parameter(param::VENDOR_ID))?;
        // One more answer's wait, the rings running: a late answer comes here.
        self.pass_over_a_wait()?;
        if vendor != self.vendor {
            return Err(Error::Codec(NOT_THE_VENDOR));
        }
        Ok(())
    }

    /// Polls the RIRB through one answer's wait (10 ms), then once more:
    /// what comes is passed over, and unsolicited responses held.
    fn pass_over_a_wait(&mut self) -> Result<(), Error> {
        let start = self.host.now_ns();
        while self.host.now_ns().wrapping_sub(start) <= RESPONSE_NS {
            self.poll_responses()?;
            core::hint::spin_loop();
        }
        self.poll_responses()
    }

    /// Reads what the RIRB holds with no command waiting: unsolicited
    /// responses are held, and anything else is stale and passed over.
    pub fn poll_responses(&mut self) -> Result<(), Error> {
        let rings = self.rings_ptr()?;
        let wp = self.regs.read16(RIRBWP) & 0xFF;
        // At most one ring's worth: the write pointer is the device's word.
        for _ in 0..self.rirb_entries {
            if self.rirb_rp == wp % self.rirb_entries {
                break;
            }
            self.next_entry(rings);
        }
        Ok(())
    }

    /// The oldest unsolicited response held, from whichever codec sent it.
    pub fn next_unsolicited(&mut self) -> Option<Response> {
        if self.held == 0 {
            return None;
        }
        let first = self.unsolicited[0];
        self.unsolicited.copy_within(1..self.held, 0);
        self.held -= 1;
        Some(first)
    }

    /// Unsolicited responses lost because [`UNSOLICITED_HELD`] were held.
    /// Those lost to a RIRB that lapped between two reads (256 or more
    /// responses with none read) cannot be told from the write pointer, so
    /// they are not counted; jack state still settles, as every round of
    /// jack service reads each sensed pin.
    pub fn unsolicited_dropped(&self) -> u32 {
        self.dropped
    }

    /// Unsolicited responses held now.
    pub fn unsolicited_held(&self) -> usize {
        self.held
    }

    /// The codec address the controller talks to.
    pub fn codec(&self) -> u8 {
        self.codec
    }

    /// Starts a new count against [`VERB_BUDGET`] for a piece of work after
    /// the bring-up (each round of jack service is one), whose error names
    /// it as `over`.
    pub fn renew_budget(&mut self, over: &'static str) {
        self.verbs = 0;
        self.over_budget = over;
    }

    /// Powers the path, drives the pin, picks each selector's input, unmutes
    /// every amplifier on the way at 0 dB, and points the DAC at the stream.
    fn open_path(
        &mut self,
        group: &FunctionGroup,
        path: &Path,
        format: Format,
    ) -> Result<(), Error> {
        self.open_hops(group, path)?;
        let headphones = path.device == Device::HeadphoneOut && path.pin_caps.headphone();
        let control = PIN_OUT_ENABLE | if headphones { PIN_HP_ENABLE } else { 0 };
        // The pin control's other bits (In Enable, VRef) and EAPD/BTL's (BTL,
        // L/R swap) stay as they were.
        let was = self.verb(path.pin(), Verb::get_pin_control())? as u8;
        let kept = was & !(PIN_OUT_ENABLE | PIN_HP_ENABLE);
        self.verb(path.pin(), Verb::set_pin_control(kept | control))?;
        if path.pin_caps.eapd() {
            let was = self.verb(path.pin(), Verb::get_eapd())? as u8;
            self.verb(path.pin(), Verb::set_eapd(was | verb::EAPD))?;
        }
        let bits = format
            .encode()
            .ok_or(Error::Unsupported("the stream format"))?;
        self.verb(path.dac(), Verb::set_converter_format(bits))?;
        self.verb(path.dac(), Verb::set_stream_channel(STREAM_TAG, 0))?;
        Ok(())
    }

    /// Powers `path`'s widgets, picks each selector's (and the pin's) input,
    /// and unmutes every amplifier on the way at 0 dB; its pin is not
    /// driven and its DAC not pointed at a stream.
    pub(crate) fn open_hops(&mut self, group: &FunctionGroup, path: &Path) -> Result<(), Error> {
        self.verb(group.nid, Verb::set_power_state(0))?;
        let out_amp = self.verb(group.nid, Verb::get_parameter(param::OUT_AMP_CAP))?;
        let in_amp = self.verb(group.nid, Verb::get_parameter(param::IN_AMP_CAP))?;
        for hop in path.hops() {
            if hop.caps.power_control() {
                self.verb(hop.nid, Verb::set_power_state(0))?;
            }
            if hop.inputs > 1 && matches!(hop.kind, Kind::Pin | Kind::Selector) {
                self.verb(hop.nid, Verb::set_connection_select(hop.input))?;
            }
            if hop.caps.out_amp() {
                let caps = match hop.caps.amp_override() {
                    true => self.verb(hop.nid, Verb::get_parameter(param::OUT_AMP_CAP))?,
                    false => out_amp,
                };
                let gain = verb::amp_offset(caps);
                self.verb(hop.nid, Verb::set_amp(true, 0, false, gain))?;
            }
            if hop.caps.in_amp() && matches!(hop.kind, Kind::Mixer | Kind::Selector) {
                let caps = match hop.caps.amp_override() {
                    true => self.verb(hop.nid, Verb::get_parameter(param::IN_AMP_CAP))?,
                    false => in_amp,
                };
                let gain = verb::amp_offset(caps);
                self.verb(hop.nid, Verb::set_amp(false, hop.input, false, gain))?;
            }
        }
        Ok(())
    }

    /// The first output stream descriptor, reset and started on the tone
    /// (section 4.5.1): returns its index and the buffer's length.
    fn start_stream(&mut self, format: Format) -> Result<(u8, u32), Error> {
        let s = self.output_stream()?;
        self.regs.write8(sd(s, SD_CTL0), 0);
        self.regs.write8(sd(s, SD_CTL0), SD_SRST);
        let _ = self.wait("the stream to enter reset", 1_000_000, |r| {
            r.read8(sd(s, SD_CTL0)) & SD_SRST != 0
        });
        self.regs.write8(sd(s, SD_CTL0), 0);
        self.wait("the stream to leave reset", RESET_NS, |r| {
            r.read8(sd(s, SD_CTL0)) & SD_SRST == 0
        })?;
        self.regs.write8(sd(s, SD_STS), SD_STS_CLEAR);
        // From here the descriptor points at memory: the teardown clears it.
        self.stream = Some(s);

        // Taken once and kept however a start ends, as the rings' page is.
        let (cpu, device) = match &self.buffer {
            Some(buffer) => (buffer.cpu(), buffer.device()),
            None => {
                let buffer = self.dma(BUFFER_PAGES)?;
                let at = (buffer.cpu(), buffer.device());
                self.buffer = Some(buffer);
                at
            }
        };
        let rings = self.rings_ptr()?;
        let bdl = self.rings.as_ref().map(Dma::device).unwrap_or(0) + BDL_AT as u64;
        // SAFETY: the buffer is the host's `BUFFER_PAGES` pages, the driver's
        // alone, and the stream is in reset, so the device is not reading it.
        let bytes = unsafe { core::slice::from_raw_parts_mut(cpu.as_ptr(), BUFFER_PAGES * PAGE) };
        stream::tone(bytes);
        for page in 0..BUFFER_PAGES {
            let entry =
                stream::bdl_entry(device + (page * PAGE) as u64, PAGE as u32, self.interrupts);
            // SAFETY: the BDL is in the rings' page, from 3072, and two
            // 16-byte entries end well inside it.
            unsafe {
                core::ptr::copy_nonoverlapping(
                    entry.as_ptr(),
                    rings.as_ptr().add(BDL_AT + page * stream::BDL_ENTRY),
                    stream::BDL_ENTRY,
                );
            }
        }
        let length = (BUFFER_PAGES * PAGE) as u32;
        self.regs.write32(sd(s, SD_BDPL), bdl as u32);
        self.regs.write32(sd(s, SD_BDPU), (bdl >> 32) as u32);
        self.regs.write32(sd(s, SD_CBL), length);
        self.regs.write16(sd(s, SD_LVI), (BUFFER_PAGES - 1) as u16);
        let bits = format
            .encode()
            .ok_or(Error::Unsupported("the stream format"))?;
        self.regs.write16(sd(s, SD_FMT), bits);
        self.regs.write8(sd(s, SD_CTL2), STREAM_TAG << 4);
        if self.interrupts {
            self.regs.write32(INTCTL, INTCTL_GIE | (1 << s));
        }
        let ioce = if self.interrupts { SD_IOCE } else { 0 };
        self.regs.write8(sd(s, SD_CTL0), SD_RUN | ioce);
        self.wait("the stream to run", RESET_NS, |r| {
            r.read8(sd(s, SD_CTL0)) & SD_RUN != 0
        })?;
        Ok((s, length))
    }
}

impl<H: Host, R: Regs> Codec for Controller<H, R> {
    fn verb(&mut self, nid: u8, verb: Verb) -> Result<u32, Error> {
        self.command(nid, verb)
    }
}
