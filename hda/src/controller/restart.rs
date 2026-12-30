//! Starting the rings again after a command went unanswered: what a
//! controller held is passed over, and two read-backs check that each answer
//! is its own command's again before a round of jack service sends any.

use devkit::Host;

use super::{Controller, RESPONSE_NS, Regs};
use crate::Error;
use crate::verb::{Verb, param};

const RESTART_OVER: &str = "over 4096 commands restarting the rings";
const NOT_THE_VENDOR: &str = "after the rings restarted, the vendor read back is not the codec's";
const NOT_THE_NODES: &str =
    "after the rings restarted, the node count read back is not the codec's";

impl<H: Host, R: Regs> Controller<H, R> {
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
    /// some microseconds on, not at once. Then node 0 is read back twice,
    /// its vendor (VENDOR_ID) and then its node count (NODE_COUNT), each
    /// read followed by one more answer's wait, the rings running, in which
    /// what comes is passed over. The vendor's read may take a vendor's
    /// answer the controller held from the last restart, which reads the
    /// same; its own answer, which comes before the node count's, is then
    /// passed over in the wait after it, or taken by the node count's read,
    /// which does not match, or so late that the node count's read goes
    /// unanswered. Either answer other than the one [`Controller::open`]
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
        // A held answer taken for the vendor's leaves the vendor's own to come
        // before this read's: taken here, it is not the node count.
        let nodes = self.command(0, Verb::get_parameter(param::NODE_COUNT))?;
        // Defensive: no modelled sequence needs this wait, and no test pins
        // it. It guards a controller that writes a late answer after this
        // read's own, which would otherwise be taken by the next command.
        // It costs 10 ms per successful restart.
        self.pass_over_a_wait()?;
        if nodes != self.nodes {
            return Err(Error::Codec(NOT_THE_NODES));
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
}
