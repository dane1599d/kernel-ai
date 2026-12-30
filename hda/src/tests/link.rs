//! The fake's link timing (PR 2148's review, r431): an answer that comes some
//! ticks after its command, as a real codec's comes a couple of link frames
//! after; a controller that keeps an answer that came while its RIRB was
//! stopped and writes it once the RIRB runs again; and, since an answer
//! carries no tag, which command's answer the driver took for each command.

use std::collections::{BTreeMap, VecDeque};
use std::vec::Vec;

use hda::regs::{RING_RUN, RIRBCTL};

use super::State;

/// Link time and the answers on it.
#[derive(Default)]
pub struct Link {
    /// Ticks so far: one each register read or write, about the microsecond
    /// a poll of the RIRB takes, and those [`State::pass`] lets go by.
    pub now: u64,
    /// Ticks from a command to its answer; 0 writes it at once, as the CORB
    /// runs.
    pub delay: u64,
    /// Answers on their way: (due, command, value).
    pub coming: Vec<(u64, usize, u32)>,
    /// The controller keeps an answer that comes while its RIRB is stopped
    /// and writes it this many ticks after the RIRB runs again (r431's H1 at
    /// 0, H1+20 at 20); `None` drops it, as the spec means.
    pub keeps: Option<u64>,
    /// The answers kept: (command, value).
    pub kept: Vec<(usize, u32)>,
    /// Commands written to the CORB, the first 1, and each CORB slot's.
    pub sent: usize,
    pub slots: BTreeMap<u16, usize>,
    /// Each command's word, as the CORB carried it.
    pub words: BTreeMap<usize, u32>,
    /// The RIRB's entries since its write pointer's reset that the driver has
    /// not read: (unsolicited, the command it answers).
    pub unread: VecDeque<(bool, usize)>,
    /// The command the driver waits on: written, and no answer read since.
    pub waiting: Option<usize>,
    /// Each command answered: (the command, the command whose answer it
    /// took). They differ when the answers are shifted.
    pub taken: Vec<(usize, usize)>,
}

impl State {
    /// A register read or write: a tick passes.
    pub fn tick(&mut self) {
        self.pass(1);
    }

    /// `ticks` pass, and the answers due by then come: each written to a
    /// running RIRB, and kept or dropped while it is stopped.
    pub fn pass(&mut self, ticks: u64) {
        self.link.now += ticks;
        while let Some(at) = self.due() {
            let (_, command, value) = self.link.coming.remove(at);
            if self.get(RIRBCTL, 1) as u8 & RING_RUN != 0 {
                self.write_answer(command, value);
            } else if self.link.keeps.is_some() {
                self.link.kept.push((command, value));
            }
        }
    }

    /// The earliest answer due by now; of those due together, the first sent.
    fn due(&self) -> Option<usize> {
        let now = self.link.now;
        self.link
            .coming
            .iter()
            .enumerate()
            .filter(|(_, coming)| coming.0 <= now)
            .min_by_key(|(_, coming)| coming.0)
            .map(|(at, _)| at)
    }

    /// `command`'s answer from the codec: written to the RIRB now, or after
    /// the link's delay.
    pub fn send_answer(&mut self, command: usize, value: u32) {
        match self.link.delay {
            0 => self.write_answer(command, value),
            delay => self
                .link
                .coming
                .push((self.link.now + delay, command, value)),
        }
    }

    /// `command`'s answer written to the RIRB.
    pub fn write_answer(&mut self, command: usize, value: u32) {
        self.respond(value, false);
        if let Some(entry) = self.link.unread.back_mut() {
            entry.1 = command;
        }
    }

    /// The RIRB runs again: the answers kept come [`Link::keeps`] ticks on.
    pub fn rirb_runs(&mut self) {
        let due = self.link.now + self.link.keeps.unwrap_or(0);
        let kept = core::mem::take(&mut self.link.kept);
        let kept = kept
            .into_iter()
            .map(|(command, value)| (due, command, value));
        self.link.coming.extend(kept);
        self.pass(0);
    }

    /// The RIRB's write pointer reset: what it held is passed over, and the
    /// command waited on, if one was, given up.
    pub fn rirb_reset(&mut self) {
        self.link.unread.clear();
        self.link.waiting = None;
    }

    /// CORBWP moved to `wp`: one more command, which the driver waits on.
    pub fn command_written(&mut self, wp: u16) {
        self.link.sent += 1;
        self.link.slots.insert(wp, self.link.sent);
        self.link.waiting = Some(self.link.sent);
    }

    /// The command in CORB slot `rp`.
    pub fn command_at(&self, rp: u16) -> usize {
        self.link.slots.get(&rp).copied().unwrap_or(0)
    }

    /// The driver read the RIRB's next entry (it clears RIRBSTS after each):
    /// a solicited one while it waits on a command is that command's answer.
    pub fn entry_read(&mut self) {
        let Some((unsolicited, answers)) = self.link.unread.pop_front() else {
            return;
        };
        if !unsolicited && let Some(command) = self.link.waiting.take() {
            self.link.taken.push((command, answers));
        }
    }
}
