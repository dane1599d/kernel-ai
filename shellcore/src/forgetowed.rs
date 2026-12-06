//! A `new` llm has not taken (agents M2, "forgetting really forgets"). The
//! shell sends `new` whenever a memory is forgotten, so llm drops the
//! conversation the memory's words were in. A `new` llm did not answer in
//! time (a server's app round holds it until the server answers) is owed: it
//! is sent again before the next `act` request, which would carry that
//! conversation, and while llm still does not take it, that request is not
//! sent; the shell also tries it again on its idle tick. A shell the
//! supervisor restarted owes one: it holds no conversation of its own, and llm
//! may still hold the one from before the restart, with a `new` the old shell
//! owed. The boot's first shell owes none, since llm has taken no request yet.

use alloc::format;
use alloc::string::String;
use core::cell::Cell;

/// Whether a `new` is owed to llm.
#[derive(Default)]
pub struct ForgetOwed(Cell<bool>);

impl ForgetOwed {
    pub const fn new() -> Self {
        Self(Cell::new(false))
    }

    /// One owed from the start: the shell's.
    pub const fn owed() -> Self {
        Self(Cell::new(true))
    }

    /// What a shell starting with the supervisor's `restart=` word owes: one
    /// unless it is the boot's first start (`0`); without the word, one too.
    pub fn at_start(restart: Option<&str>) -> Self {
        match restart {
            Some("0") => Self::new(),
            _ => Self::owed(),
        }
    }

    /// Whether a `new` is still owed.
    pub fn is_owed(&self) -> bool {
        self.0.get()
    }

    /// `new` was sent and `took` is llm's answer: owed until llm takes one.
    pub fn sent(&self, took: &Result<(), String>) {
        self.0.set(took.is_err());
    }

    /// Before an `act` request: a `new` still owed is sent again with `send`;
    /// why the request must wait, while llm has not taken it.
    pub fn settle(&self, send: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
        if !self.0.get() {
            return Ok(());
        }
        let took = send();
        self.sent(&took);
        took.map_err(|why| {
            format!("llm has not yet dropped the conversation a forgotten memory was in: {why}")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;

    /// A `new` llm missed is sent before the next request, and the request
    /// waits while llm still misses it; once taken, nothing more is sent.
    #[test]
    fn a_missed_new_is_sent_again_before_the_next_request_and_holds_it_until_taken() {
        let owed = ForgetOwed::new();
        let sends = Cell::new(0);
        let send = |took: Result<(), String>| {
            sends.set(sends.get() + 1);
            took
        };
        assert!(owed.settle(|| send(Ok(()))).is_ok());
        assert_eq!(sends.get(), 0, "nothing owed, nothing sent");
        owed.sent(&Err("TimedOut".to_string()));
        let held = owed.settle(|| send(Err("TimedOut".to_string())));
        assert!(held.unwrap_err().contains("forgotten memory"));
        assert!(owed.settle(|| send(Ok(()))).is_ok());
        assert_eq!(sends.get(), 2);
        assert!(owed.settle(|| send(Ok(()))).is_ok());
        assert_eq!(sends.get(), 2, "taken: not sent again");
        owed.sent(&Ok(()));
        assert!(owed.settle(|| send(Err("x".to_string()))).is_ok());
        // A shell that starts owes one, sent before anything else.
        let start = ForgetOwed::owed();
        assert!(start.settle(|| send(Ok(()))).is_ok());
        assert_eq!(sends.get(), 3);
    }

    /// The boot's first shell sends llm no `new` (the boot cases count llm's
    /// replies); a restarted one, or one that cannot tell, sends one.
    #[test]
    fn only_a_restarted_shell_owes_a_new_at_its_start() {
        let sends = Cell::new(0);
        let send = || {
            sends.set(sends.get() + 1);
            Ok(())
        };
        assert!(ForgetOwed::at_start(Some("0")).settle(send).is_ok());
        assert_eq!(sends.get(), 0, "first start: nothing owed");
        for restart in [Some("1"), Some("12"), None] {
            assert!(ForgetOwed::at_start(restart).settle(send).is_ok());
        }
        assert_eq!(sends.get(), 3);
    }
}
