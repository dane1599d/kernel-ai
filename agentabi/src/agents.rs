//! The agent rows (ADR 0013 section 2; row F5 of `docs/plans/agents-os.md`):
//! the person sees each agent's class, tokens used today, quota and state, and
//! sets an agent's tokens a day. The shell carries them out
//! (`shellcore::agentquota`) through `llm`, which holds the quotas by badge
//! (`agentsched::jobs::Quota`) and takes them from `kai`'s badge alone.
//!
//! `agent_quota_set` lowering runs, and raising asks, like `app_mem_limit`:
//! the shell decides against the quota in force, which consent cannot know.
//! Undo puts the quota back. They are the `agent` index group (ADR 0010 §6).

use crate::{Action, Arg, ArgType, Facts, Inverse, Owner, RetType, Returns, Role, Tier};

/// `llm` holds the quotas: a service owner, so the pack lists them.
const OWNER: Owner = Owner::Service("llm");

/// The built-in agents other than `kai` (`agentsched::jobs::BUILTIN`).
pub const AGENTS: &[&str] = &["goals", "index", "maint"];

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

/// `agent_list()`: each agent's class, tokens used today, quota and state.
pub const AGENT_LIST: Action = Action {
    name: "agent_list",
    doc: "each agent's class, tokens used today, quota and state",
    args: &[],
    facts: Facts::LOCAL_READ,
    inverse: Inverse::Read,
    cues: &["agent", "agents"],
    returns: Returns::System,
    ret: RetType::Of(ArgType::Text { max: 1024 }),
    owner: OWNER,
    needs: 0,
    min_tier: Tier::Run,
    old_name: None,
};

/// `agent_quota_set(agent, tokens)`: the agent's tokens a day; lowering runs,
/// raising asks.
pub const AGENT_QUOTA_SET: Action = Action {
    name: "agent_quota_set",
    doc: "an agent's tokens a day; raising asks",
    args: &[
        arg("agent", ArgType::Enum(AGENTS), Role::Target),
        arg(
            "tokens",
            ArgType::Int {
                min: 0,
                max: 10_000_000,
            },
            Role::Option,
        ),
    ],
    facts: Facts::LOCAL_CHANGE,
    inverse: Inverse::Restore,
    cues: &["quota", "tokens"],
    returns: Returns::System,
    ret: RetType::Unit,
    owner: OWNER,
    needs: 0,
    min_tier: Tier::Run,
    old_name: None,
};

/// The agent rows, in the pack's index as the `agent` group.
pub const AGENT_ROWS: [Action; 2] = [AGENT_LIST, AGENT_QUOTA_SET];

const _: () = assert!(
    crate::check(&AGENT_ROWS).is_ok(),
    "an agent row is inconsistent"
);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::derive;

    #[test]
    fn both_run_and_the_shell_asks_for_a_raise() {
        for row in AGENT_ROWS {
            assert_eq!(derive(&row), Tier::Run, "{}", row.name);
            assert!(row.name.starts_with("agent_"), "{}", row.name);
            assert!(!row.facts.open_world, "{}", row.name);
        }
    }
}
