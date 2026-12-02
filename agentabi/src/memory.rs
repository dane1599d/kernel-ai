//! The memory rows (ADR 0013 §3; row M2 of `docs/plans/agents-os.md`): facts
//! and preferences the person lets Kai keep, in `kaimem`'s store on the
//! `memory` volume. The shell carries them out (`shellcore::memrows`):
//!
//! - `memory_remember` keeps the person's own words when their line asks
//!   ("remember that I use metric units"); one the model proposes asks with
//!   its exact text, and one from Content is refused, whatever the tier here;
//! - `memory_list` and `memory_search` read;
//! - `memory_edit` and `memory_forget` run with undo, a forget for 10 minutes,
//!   after which the record is purged; `memory_forget_all` asks.
//!
//! They are the `memory` index group (ADR 0010 §6), beside the older `memory`
//! row, which reads free RAM. An agent's step reaches them only as a packaged
//! agent whose manifest has a `memory` line, in its own scope (P3,
//! `shellcore::agentmem`); every other agent's is refused.

use crate::{Action, Arg, ArgType, Facts, Inverse, Owner, RetType, Returns, Role, Tier};

/// The shell carries them out, but they are the `memory` volume's: a
/// service owner, as the goal rows are the `goals` agent's, so the pack lists
/// them (it leaves out the shell's own helpers).
const OWNER: Owner = Owner::Service("memory");

const fn arg(name: &'static str, ty: ArgType, role: Role) -> Arg {
    Arg {
        name,
        ty,
        role,
        from_request: false,
        never: &[],
        aliases: &[],
    }
}

/// A memory's text: `kaimem::record::MAX_TEXT` bytes.
const TEXT: Arg = arg("text", ArgType::Text { max: 200 }, Role::Payload);

/// The memory, by the number `memory_list` shows.
const ID: Arg = arg(
    "id",
    ArgType::Int {
        min: 1,
        max: 1 << 40,
    },
    Role::Target,
);

const fn change(
    name: &'static str,
    doc: &'static str,
    args: &'static [Arg],
    cues: &'static [&'static str],
    destructive: bool,
    min_tier: Tier,
) -> Action {
    Action {
        name,
        doc,
        args,
        facts: Facts {
            destructive,
            ..Facts::LOCAL_CHANGE
        },
        inverse: Inverse::Restore,
        cues,
        returns: Returns::System,
        ret: RetType::Unit,
        owner: OWNER,
        needs: 0,
        min_tier,
        old_name: None,
    }
}

const fn read(
    name: &'static str,
    doc: &'static str,
    args: &'static [Arg],
    cues: &'static [&'static str],
) -> Action {
    Action {
        name,
        doc,
        args,
        facts: Facts::LOCAL_READ,
        inverse: Inverse::Read,
        cues,
        returns: Returns::System,
        ret: RetType::Of(ArgType::Text { max: 4096 }),
        owner: OWNER,
        needs: 0,
        min_tier: Tier::Run,
        old_name: None,
    }
}

/// `memory_remember(text)`: keeps a fact the person told Kai.
pub const MEMORY_REMEMBER: Action = change(
    "memory_remember",
    "keeps a fact the user tells Kai to remember",
    &[TEXT],
    &["remember"],
    false,
    Tier::Run,
);

/// `memory_list()`: what Kai remembers, newest first, numbered.
pub const MEMORY_LIST: Action = read(
    "memory_list",
    "what Kai remembers, numbered",
    &[],
    &["remember", "memories"],
);

/// `memory_search(query)`: the memories holding every word of `query`.
pub const MEMORY_SEARCH: Action = read(
    "memory_search",
    "the memories with every word of query",
    &[arg("query", ArgType::Text { max: 100 }, Role::Option)],
    &["remember", "memories"],
);

/// `memory_edit(id, text)`: memory `id` says `text` instead.
pub const MEMORY_EDIT: Action = change(
    "memory_edit",
    "changes what memory id says",
    &[ID, TEXT],
    // Not "change" or "edit", which many lines say of other things: a line
    // that asks for this names the memory ("change memory 2 to …").
    &["memory"],
    false,
    Tier::Run,
);

/// `memory_forget(id)`: forgets memory `id`; undo brings it back for 10
/// minutes, then it is purged.
pub const MEMORY_FORGET: Action = change(
    "memory_forget",
    "forgets memory id; undo within 10 minutes",
    &[ID],
    &["forget"],
    true,
    Tier::Run,
);

/// `memory_forget_all()`: forgets every memory, after a yes.
pub const MEMORY_FORGET_ALL: Action = change(
    "memory_forget_all",
    "forgets every memory; it asks first",
    &[],
    &["forget"],
    true,
    Tier::Ask,
);

/// The memory rows, in the pack's index as the `memory` group.
pub const MEMORY_ROWS: [Action; 6] = [
    MEMORY_REMEMBER,
    MEMORY_LIST,
    MEMORY_SEARCH,
    MEMORY_EDIT,
    MEMORY_FORGET,
    MEMORY_FORGET_ALL,
];

const _: () = assert!(
    crate::check(&MEMORY_ROWS).is_ok(),
    "a memory row is inconsistent"
);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::derive;

    #[test]
    fn forgetting_everything_asks_and_the_rest_run() {
        assert_eq!(derive(&MEMORY_FORGET_ALL), Tier::Ask);
        for row in [
            MEMORY_REMEMBER,
            MEMORY_LIST,
            MEMORY_SEARCH,
            MEMORY_EDIT,
            MEMORY_FORGET,
        ] {
            assert_eq!(derive(&row), Tier::Run, "{}", row.name);
        }
    }

    #[test]
    fn a_memorys_text_is_no_longer_than_kaimem_keeps() {
        assert!(matches!(TEXT.ty, ArgType::Text { max: 200 }));
        for row in MEMORY_ROWS {
            assert!(row.name.starts_with("memory_"), "{}", row.name);
            assert!(!row.facts.open_world, "{}", row.name);
        }
    }
}
