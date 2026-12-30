//! The person's request while the prompts are not in the cache yet, as in the
//! first minute of a first boot: refused at once with how far they are when it
//! could wait and still get no answer (`llmproto::local::act::loading`).

use super::{Local, SLOTS, SLOW_TOKENS_PER_S};
use llmproto::act::{self, ActError, ActRequest, Call};
use llmproto::local;
use user::sys;

/// How long the prompt is computed to learn this machine's speed, when a request
/// comes before a warm-up measured it.
const MEASURE_NS: u64 = 2_000_000_000;

impl Local {
    /// [`Local::act`], or how far the prompts are. `warming` says a prompt is
    /// still to compute: only then are they counted.
    pub fn act_or_loading(
        &mut self,
        request: &ActRequest,
        warming: bool,
    ) -> Result<Call, ActError> {
        if warming && let Some(why) = self.loading(request.timeout_ms) {
            return Err(ActError::Local(why));
        }
        self.act(request)
    }

    fn loading(&mut self, timeout_ms: u64) -> Option<alloc::string::String> {
        if self.prefill_rate.is_none() {
            let until = sys::time_ns() + MEASURE_NS;
            // An error shows in the request itself.
            let _ = self.warm_act(|| sys::time_ns() >= until);
        }
        local::act::loading(
            &mut self.engine,
            &self.grammar,
            &self.history,
            SLOTS,
            self.agent.script_due,
            self.prefill_rate.unwrap_or(SLOW_TOKENS_PER_S),
            timeout_ms.min(act::SERVICE_TIMEOUT_MS),
        )
    }
}
