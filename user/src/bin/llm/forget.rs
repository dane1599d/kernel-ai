//! `new` (agents M2, "forgetting really forgets"): the shell sends it whenever
//! a memory is forgotten, and the person's conversation goes, with every KV
//! position computed from it or from a request's State line or line
//! (`llmproto::local::forget`).

use super::{Local, SLOTS};
use llmproto::local;

impl Local {
    /// Forgets the conversation, its turns zeroed, and keeps the act slot's
    /// prefix alone, every key, value and token after it zeroed; the script
    /// slot too when `script`, else once no agent's answer waits there
    /// ([`Local::settle_script`]).
    pub fn forget(&mut self, script: bool) {
        self.history.clear();
        local::forget::forget(&mut self.engine, &self.grammar, SLOTS, script);
        self.script_owed = !script;
    }

    /// The script slot zeroed past its prompt, if a `new` left it to an
    /// agent's answer that no longer waits there (`kept::slot_held`).
    pub fn settle_script(&mut self) {
        if core::mem::take(&mut self.script_owed) {
            local::forget::forget_script(&mut self.engine, SLOTS.script);
        }
    }
}
