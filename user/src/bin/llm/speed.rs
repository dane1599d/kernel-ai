//! How fast the local model's last answer came, moved out of `local.rs` whole.

use alloc::format;
use alloc::string::String;

/// How fast an answer came, and how much of its prompt the cache held.
#[derive(Clone, Copy)]
pub(crate) struct Speed {
    /// From the request to the first token of the answer.
    pub(crate) first_ns: u64,
    /// Tokens after the first, and the time they took.
    pub(crate) tokens: usize,
    pub(crate) decode_ns: u64,
    /// Prompt tokens taken from the cache, and computed.
    pub(crate) cached: usize,
    pub(crate) computed: usize,
    /// Answer tokens jump-forward fed as blocks, not decoded one by one.
    pub(crate) forced: usize,
}

impl Speed {
    pub(crate) fn per_second(&self) -> Option<f64> {
        (self.tokens > 0 && self.decode_ns > 0)
            .then(|| self.tokens as f64 * 1e9 / self.decode_ns as f64)
    }

    /// `tune`'s line: the prompt, the first token and the answer's rate.
    pub(crate) fn timing(&self) -> String {
        format!(
            "{} prompt tokens ({} from the cache), first token after {} ms, {}",
            self.cached + self.computed,
            self.cached,
            self.first_ns / 1_000_000,
            self.rate()
        )
    }

    pub(crate) fn rate(&self) -> String {
        match self.per_second() {
            Some(rate) => format!("{} more tokens at {rate:.2} tokens/s", self.tokens),
            None => String::from("too short to time"),
        }
    }

    pub(crate) fn describe(&self) -> String {
        let rate = match self.per_second() {
            Some(rate) => format!("{rate:.1} tokens/s"),
            None => String::from("too short to time"),
        };
        let forced = match self.forced {
            0 => String::new(),
            n => format!(", {n} of {} answer tokens forced", self.tokens + 1),
        };
        format!(
            "{rate}, {} of {} prompt tokens from the cache{forced}",
            self.cached,
            self.cached + self.computed
        )
    }
}
