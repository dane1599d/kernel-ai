//! Where a request's time goes in the shell before llm sees it (S13-1): from
//! `ask_for_script` taking the line to `try_act` handing its `act` call to
//! the host, split at the calls `try_act` makes first. Only the latency
//! case's shell has the `kabi::plan::ACT_TIMES` word (a person's boot drops
//! every `test.` word at SPAWN), so a person's shell neither reads the clock
//! for it nor logs it.

use crate::Shell;
use alloc::format;
use alloc::string::String;

/// Marks on the shell's clock, in ns, for one request's way to llm.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Marks {
    /// `ask_for_script` took the line.
    pub came: u64,
    /// `try_act` began: the clock, sound and registry answers are behind it.
    pub began: u64,
    /// `state_for` returned.
    pub state: u64,
    /// `apps::wire` returned.
    pub apps: u64,
    /// The call went to the host: `host.state()` and the memory book are
    /// behind it.
    pub sent: u64,
}

fn us(from: u64, to: u64) -> u64 {
    to.saturating_sub(from) / 1_000
}

impl Marks {
    /// The log line: times only, never the request's words.
    pub(crate) fn line(&self, id: u64) -> String {
        format!(
            "act {id}: to llm {} us after the line came: {} us before try_act, state_for {} us, apps::wire {} us, host.state {} us",
            us(self.came, self.sent),
            us(self.came, self.began),
            us(self.began, self.state),
            us(self.state, self.apps),
            us(self.apps, self.sent),
        )
    }
}

impl Shell {
    /// Whether each request to the model logs where its time went before llm
    /// saw it (`kabi::plan::ACT_TIMES`).
    pub fn log_act_times(&mut self, on: bool) {
        self.act_times = on;
    }

    /// The shell's clock while act times are logged, else 0 without reading it.
    pub(crate) fn act_clock(&self) -> u64 {
        match self.act_times {
            true => self.host.now_ns(),
            false => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Marks;

    #[test]
    fn the_line_splits_the_way_to_llm_at_each_call() {
        let marks = Marks {
            came: 1_000_000,
            began: 1_250_000,
            state: 9_250_000,
            apps: 340_250_000,
            sent: 340_400_000,
        };
        assert_eq!(
            marks.line(7),
            "act 7: to llm 339400 us after the line came: 250 us before try_act, state_for 8000 us, apps::wire 331000 us, host.state 150 us"
        );
    }
}
