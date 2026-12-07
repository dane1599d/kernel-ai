//! The machine's own numbers, as `maint` reads them through the shell: how busy
//! the CPUs are (SCHED_STATS) and what state the local model is in (`health`).
//! Each is a summary, so it names no service; a proposal for one is a line for the
//! panel and the read `ps`, like any other, held to one an hour.

use super::{Proposal, Watch, Why};
use alloc::string::String;

/// When the CPUs count as busy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Busy time over all CPUs, in thousandths, at or above which a sample is
    /// busy.
    pub busy_permille: u32,
    /// How long every sample must have been busy for a proposal.
    pub busy_ms: u64,
}

impl Default for Limits {
    /// 95% for 5 minutes: the model's own decode keeps the CPUs busy for a long
    /// answer, so less would propose about ordinary work.
    fn default() -> Self {
        Self {
            busy_permille: 950,
            busy_ms: 5 * 60_000,
        }
    }
}

/// The names the machine's proposals go under: no service name has a `!`.
const CPU: &str = "!cpu";
const MODEL: &str = "!model";

impl Watch {
    /// One sample of the CPUs' load, `busy_permille` over every CPU, taken at
    /// `now_ms`: a proposal once every sample since [`Limits::busy_ms`] ago has
    /// been busy. One sample below the limit starts the count again.
    pub fn load(&mut self, busy_permille: u32, now_ms: u64) -> Option<Proposal> {
        self.now_ms = now_ms;
        if busy_permille < self.limits.busy_permille {
            self.busy_since = None;
            return None;
        }
        let since = *self.busy_since.get_or_insert(now_ms);
        if now_ms.saturating_sub(since) < self.limits.busy_ms {
            return None;
        }
        self.propose(String::from(CPU), now_ms, Why::Busy)
    }

    /// One read of the local model's state at `now_ms`: `failed` when it is mapped
    /// and cannot run. A proposal once it has been so for
    /// [`super::MODEL_FAILED_MS`] in every read. A model that is loading, busy,
    /// remote or absent is not a failure.
    pub fn model(&mut self, failed: bool, now_ms: u64) -> Option<Proposal> {
        self.now_ms = now_ms;
        if !failed {
            self.model_since = None;
            return None;
        }
        let since = *self.model_since.get_or_insert(now_ms);
        if now_ms.saturating_sub(since) < super::MODEL_FAILED_MS {
            return None;
        }
        self.propose(String::from(MODEL), now_ms, Why::ModelFailed)
    }
}
