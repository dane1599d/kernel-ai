//! The jack service's rounds on a controller left running (plan 6 M-4), and
//! what a run of failed ones comes to. A round starts the rings again if a
//! command went unanswered ([`Controller::restart_rings`]), then services the
//! jacks ([`Controller::service_jacks`]). One that runs starts the count of
//! failures again; after [`JACK_TRIES`] in a row the jacks are given up. The
//! controller then passes on no more unsolicited responses, and one kept for
//! its jacks alone is stopped too, for its caller to let go. A tone, if one
//! plays, goes on.

use devkit::Host;

use crate::Error;
use crate::controller::{Controller, Regs};
use crate::jack::{Jacks, Route};

/// Rounds of jack service in a row that may fail before a controller's jacks
/// are given up: a codec that missed a command across a power transition
/// answers a later round's.
pub const JACK_TRIES: u8 = 3;

/// What a round came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Round {
    /// It ran: where the sound moved, if it did.
    Ran(Option<Route>),
    /// It failed, fewer than [`JACK_TRIES`] times in a row: the next round
    /// tries again.
    Failed(Error),
    /// The [`JACK_TRIES`]th failure in a row: the jacks are given up, and the
    /// controller's unsolicited responses turned off. One kept for its jacks
    /// alone was stopped after, and `stopped` is how that went; `None` when a
    /// tone plays on.
    GaveUp {
        why: Error,
        stopped: Option<Result<(), Error>>,
    },
}

/// One controller's jacks, serviced a round at a time, and the rounds failed
/// in a row.
pub struct JackService {
    jacks: Jacks,
    /// The controller plays a tone, which giving up leaves playing.
    tone: bool,
    failed: u8,
}

impl JackService {
    /// `jacks` from [`Controller::jacks`]; `tone` when the controller plays
    /// a tone.
    pub fn new(jacks: Jacks, tone: bool) -> Self {
        JackService {
            jacks,
            tone,
            failed: 0,
        }
    }

    pub fn jacks(&self) -> &Jacks {
        &self.jacks
    }

    /// Rounds failed in a row.
    pub fn failed(&self) -> u8 {
        self.failed
    }

    /// One round on `controller`, the one the jacks were found on. Once it
    /// gives up ([`Round::GaveUp`]), the caller drops the service.
    pub fn round<H: Host, R: Regs>(&mut self, controller: &mut Controller<H, R>) -> Round {
        let round = controller
            .restart_rings()
            .and_then(|()| controller.service_jacks(&mut self.jacks));
        let why = match round {
            Ok(moved) => {
                self.failed = 0;
                return Round::Ran(moved);
            }
            Err(why) => why,
        };
        self.failed = self.failed.saturating_add(1);
        if self.failed < JACK_TRIES {
            return Round::Failed(why);
        }
        // Off before the stop, however the stop goes: nothing stops this
        // controller again, and one that ignored RUN would otherwise still
        // write a plug's response to memory that is no longer its rings.
        controller.disable_unsolicited();
        let stopped = (!self.tone).then(|| controller.stop());
        Round::GaveUp { why, stopped }
    }
}
