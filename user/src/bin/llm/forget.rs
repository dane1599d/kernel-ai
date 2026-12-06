//! `new` (agents M2, "forgetting really forgets"): the shell sends it whenever
//! a memory is forgotten, and the person's conversation goes, with every KV
//! position computed from it or from a request's State line or line
//! (`llmproto::local::forget`).

use super::{Local, SLOTS};
use llmproto::local;

impl Local {
    /// Forgets the conversation and wipes the act slot, and the script slot
    /// when `script` (no agent's answer waits there, kept nowhere else), their
    /// keys, values and tokens zeroed. The act prefix comes back from its file
    /// at once, which holds no turn; the script prompt comes back as at boot,
    /// at the idle turn `llm.rs` gives a cold slot.
    pub fn forget(&mut self, script: bool) {
        self.history.clear();
        let both = [SLOTS.act, SLOTS.script];
        local::forget::wipe(&mut self.engine, &both[..1 + usize::from(script)]);
        self.act_written = None;
        self.restore_slot(SLOTS.act);
    }
}
