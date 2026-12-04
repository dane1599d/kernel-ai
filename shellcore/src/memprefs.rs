//! Kai's memory proposals, on or off (ADR 0013 question 5: "A setting turns
//! proposals off"; the founder's yes, 12-03).
//!
//! - **On by default.** While on, a memory the model proposes asks on the card
//!   with its exact words (`kaimem::remember::decide`).
//! - **Off**, it is refused: "memory proposals are off in Settings". The
//!   person's own "remember …" line still runs, and an agent's own memories
//!   are not proposals.
//! - **The switch** is Settings' toggle on "What Kernel AI remembers", sent as
//!   `memory-proposals on|off`, a change only a real key or click makes
//!   ([`crate::settings`]). It is logged as the click with its undo.
//! - **Saved** in `/system/state/memprefs` (`kai-memprefs 1`), only once it has
//!   been changed, and read once at start. A file that cannot be read, or one
//!   out of shape, leaves proposals off: only the person turns them on, so a
//!   file they wrote off is never read as on.

use crate::Shell;
use crate::actlog::{Change, Entry, Form, State};
use crate::tiers::Tier;
use crate::undo::Inverse;
use alloc::format;
use alloc::string::String;

/// The first line of the saved memory settings.
pub const HEADER: &str = "kai-memprefs 1";
/// What the memory settings file is called in what is audited.
pub(crate) const MEMPREFS: &str = "memory settings";
/// The consent a Settings change is logged with: the person's click.
const CLICK: &str = "user-click:settings";

/// The saved text for proposals `on` or off.
pub fn text(on: bool) -> String {
    format!("{HEADER}\nproposals {}\n", word(on))
}

/// [`text`] read back: whether proposals are on, or `None` for text out of
/// shape.
pub fn parse(text: &str) -> Option<bool> {
    let mut lines = text.lines();
    if lines.next() != Some(HEADER) {
        return None;
    }
    let on = match lines.next()? {
        "proposals on" => true,
        "proposals off" => false,
        _ => return None,
    };
    lines.next().is_none().then_some(on)
}

fn word(on: bool) -> &'static str {
    match on {
        true => "on",
        false => "off",
    }
}

impl Shell {
    /// Whether the model may propose a memory: Settings' switch.
    pub(crate) fn memory_proposals(&self) -> bool {
        self.memory_proposals
    }

    /// The switch `/system/state/memprefs` holds: on with no file, off for one
    /// that cannot be read or is out of shape.
    pub(crate) fn with_saved_memprefs(mut self) -> Self {
        let read = self.host.memprefs_read();
        let unread = read.is_err();
        let saved = self.read_at_start(MEMPREFS, read);
        self.memory_proposals = match saved {
            None if unread => false,
            None => true,
            Some(text) => parse(&text).unwrap_or_else(|| {
                self.host
                    .audit("the memory settings are out of shape; memory proposals are off");
                false
            }),
        };
        self
    }

    /// Settings' `file memory`: the switch as [`text`] gives it.
    pub(crate) fn memprefs_file(&self) -> String {
        text(self.memory_proposals)
    }

    /// `memory-proposals on|off` from Settings: the switch set, saved and
    /// logged as the click, with turning it back as its undo.
    pub(crate) fn settings_memory_proposals(
        &mut self,
        request: &str,
        on: &str,
    ) -> Result<String, String> {
        let on = match on {
            "on" => true,
            "off" => false,
            _ => return Err(String::from("memory-proposals is on or off")),
        };
        let was = self.memory_proposals;
        if was == on {
            return Ok(format!("memory proposals are {} already", word(on)));
        }
        let note = self.set_memory_proposals(on);
        let id = self.next_id;
        self.next_id += 1;
        self.log.push(Entry {
            agent: agentid::Name::kai(),
            id,
            t_ns: self.host.now_ns(),
            form: Form::Call,
            of: None,
            tier: Some(Tier::Run),
            pack: None,
            consent: String::from(CLICK),
            state: State::Done,
            request: String::from(request),
            script: format!("memory_proposals({on})"),
            outcome: format!("memory proposals {}", word(on)),
            changes: alloc::vec![Change {
                action: String::from("memory_proposals"),
                owner: String::from("shell"),
                res: String::from("memory proposals"),
                before: String::from(word(was)),
                after: String::from(word(on)),
                inverse: Some(Inverse::MemoryProposals { on: was }),
            }],
        });
        let text = format!("memory proposals {}{note}", word(on));
        if let Some(why) = self.save_log_told(id) {
            return Err(format!("{text}\n{}", Shell::unlanded_note(id, &why)));
        }
        Ok(text)
    }

    /// `undo` of a Settings switch: proposals `on` again; its text.
    pub(crate) fn revert_memory_proposals(&mut self, on: bool) -> String {
        let note = self.set_memory_proposals(on);
        format!("memory proposals {} again{note}", word(on))
    }

    /// Sets the switch and saves it: what to add to the answer, nothing or
    /// that it holds only until a restart.
    fn set_memory_proposals(&mut self, on: bool) -> String {
        self.memory_proposals = on;
        let written = self
            .not_unread(MEMPREFS)
            .and_then(|()| self.host.memprefs_write(&text(on)));
        match written {
            Ok(()) => String::new(),
            Err(why) => {
                self.host
                    .audit(&format!("the memory settings were not saved: {why}"));
                String::from("; it is not saved, so it holds until a restart")
            }
        }
    }
}
