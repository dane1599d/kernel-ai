//! The goal rows (ADR 0013 section 5; row G2 of `docs/plans/agents-os.md`): the
//! person sets, lists, pauses, resumes and cancels the standing requests the
//! `goals` agent runs. The shell carries them out (`shellcore::goalrows`): it
//! asks once for `goal_set` with the scope, budget and deadline, sets the goal's
//! ceiling (`agentid::Roster::grant_goal`) from that yes, and queues the goal for
//! the `goals` agent, which takes it with `agent-step next`.
//!
//! They are owned by the `goals` service, so the pack lists them, as one index
//! line (ADR 0010 §6): the shell intercepts them before any binding. An agent's
//! step never reaches them: goals are the person's.

use crate::{Action, Arg, ArgType, Facts, Inverse, Owner, RetType, Returns, Role, Tier};

const OWNER: Owner = Owner::Service("goals");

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

/// The goal, by the number `goal_set` gave it.
const ID: Arg = arg(
    "id",
    ArgType::Int {
        min: 1,
        max: 1 << 40,
    },
    Role::Target,
);

/// The most steps a goal runs (`goalcore::MAX_STEPS`).
pub const MAX_STEPS: i64 = 500;
const STEPS: ArgType = ArgType::Int {
    min: 1,
    max: MAX_STEPS,
};
/// The most tokens a goal spends: `goal_set`'s, and its extends' totals.
pub const MAX_TOKENS: i64 = 200_000;
const TOKENS: ArgType = ArgType::Int {
    min: 1,
    max: MAX_TOKENS,
};
// "2h", "1d", "90m": parsed by code; anything else is refused.
const WALL: ArgType = ArgType::Text { max: 16 };
// A time from now, as `wall` is written.
const BY: ArgType = ArgType::Text { max: 32 };

const SET_ARGS: &[Arg] = &[
    arg("text", ArgType::Text { max: 200 }, Role::Payload),
    arg("steps", STEPS, Role::Option),
    arg("tokens", TOKENS, Role::Option),
    arg("wall", WALL, Role::Option),
    arg("by", ArgType::Opt(&BY), Role::Option),
    // The times the panel posts how the goal goes, each written as `wall` is
    // ("1h", "2h"), from now.
    arg(
        "checkins",
        ArgType::Opt(&ArgType::List(&ArgType::Text { max: 16 }, 8)),
        Role::Option,
    ),
];

/// `goal_set(text, steps, tokens, wall, by?, checkins?)`: a standing request. It always
/// asks, once, with what the goal may use and spend.
pub const GOAL_SET: Action = Action {
    name: "goal_set",
    doc: "sets a goal the goals agent works on; it asks first",
    args: SET_ARGS,
    facts: Facts::LOCAL_CHANGE,
    inverse: Inverse::Compensate("goal_cancel"),
    cues: &["goal", "keep working", "until done"],
    returns: Returns::System,
    ret: RetType::Unit,
    owner: OWNER,
    needs: 0,
    min_tier: Tier::Ask,
    old_name: None,
};

/// `goal_list()`: the goals set, each with its state.
pub const GOAL_LIST: Action = Action {
    name: "goal_list",
    doc: "the goals set, with their state",
    args: &[],
    facts: Facts::LOCAL_READ,
    inverse: Inverse::Read,
    cues: &["goals"],
    returns: Returns::System,
    ret: RetType::Of(ArgType::Text { max: 4096 }),
    owner: OWNER,
    needs: 0,
    min_tier: Tier::Run,
    old_name: None,
};

const fn toggle(
    name: &'static str,
    doc: &'static str,
    back: &'static str,
    cue: &'static [&'static str],
) -> Action {
    Action {
        name,
        doc,
        args: &[ID],
        facts: Facts::LOCAL_CHANGE,
        inverse: Inverse::Compensate(back),
        cues: cue,
        returns: Returns::System,
        ret: RetType::Unit,
        owner: OWNER,
        needs: 0,
        min_tier: Tier::Run,
        old_name: None,
    }
}

/// `goal_pause(id)`: the goal takes no step until resumed.
pub const GOAL_PAUSE: Action = toggle("goal_pause", "pauses goal id", "goal_resume", &["pause"]);

/// `goal_resume(id)`: a paused goal goes on.
pub const GOAL_RESUME: Action = toggle("goal_resume", "resumes goal id", "goal_pause", &["resume"]);

/// `goal_cancel(id)`: the goal stops for good and its ceiling goes. Its steps
/// stay done; `undo goals` undoes them one by one.
pub const GOAL_CANCEL: Action = Action {
    name: "goal_cancel",
    doc: "cancels goal id for good; it asks first",
    args: &[ID],
    facts: Facts {
        destructive: true,
        ..Facts::LOCAL_CHANGE
    },
    inverse: Inverse::None("a cancelled goal is set again with goal_set"),
    cues: &["cancel", "stop the goal"],
    returns: Returns::System,
    ret: RetType::Unit,
    owner: OWNER,
    needs: 0,
    min_tier: Tier::Ask,
    old_name: None,
};

const EXTEND_ARGS: &[Arg] = &[
    ID,
    arg("steps", ArgType::Opt(&STEPS), Role::Option),
    arg("tokens", ArgType::Opt(&TOKENS), Role::Option),
    arg("wall", ArgType::Opt(&WALL), Role::Option),
    arg("by", ArgType::Opt(&BY), Role::Option),
];

/// `goal_extend(id, steps?, tokens?, wall?, by?)`: more budget, or a later
/// deadline, for a goal its budget or its deadline stopped. It always asks,
/// with the budget before and after, so `goal_set` stays the one ask that makes
/// a goal and a goal never widens itself (`agentid::goalgrant::PERMISSION_ROWS`).
pub const GOAL_EXTEND: Action = Action {
    name: "goal_extend",
    doc: "gives goal id more steps, tokens or time; it asks first",
    args: EXTEND_ARGS,
    facts: Facts::LOCAL_CHANGE,
    inverse: Inverse::Compensate("goal_pause"),
    cues: &["extend", "more time"],
    returns: Returns::System,
    ret: RetType::Unit,
    owner: OWNER,
    needs: 0,
    min_tier: Tier::Ask,
    old_name: None,
};

const ANSWER_ARGS: &[Arg] = &[ID, arg("text", ANSWER, Role::Payload)];
/// The person's answer to a goal's question: one line, at most
/// [`MAX_ANSWER`] characters.
const ANSWER: ArgType = ArgType::Text { max: 200 };
/// The most characters of an answer (`goalcore::MAX_ANSWER`).
pub const MAX_ANSWER: usize = 200;

/// `goal_answer(id, text)`: the person's answer to the question a goal waits on.
/// It always asks when a call makes it, with the goal, its question and the exact
/// words of the answer, so nothing read can answer for the person; the person's
/// own typed `goal_answer <id> <text>` line runs without a card. Its undo pauses
/// the goal: an answer once given to the planner cannot be taken back.
pub const GOAL_ANSWER: Action = Action {
    name: "goal_answer",
    doc: "answers the question goal id is waiting on; it asks first",
    args: ANSWER_ARGS,
    facts: Facts::LOCAL_CHANGE,
    inverse: Inverse::Compensate("goal_pause"),
    cues: &[],
    returns: Returns::System,
    ret: RetType::Unit,
    owner: OWNER,
    needs: 0,
    min_tier: Tier::Ask,
    old_name: None,
};

/// The goal rows, in the pack's index as the `goal` group.
pub const GOAL_ROWS: [Action; 7] = [
    GOAL_SET,
    GOAL_LIST,
    GOAL_PAUSE,
    GOAL_RESUME,
    GOAL_EXTEND,
    GOAL_ANSWER,
    GOAL_CANCEL,
];

const _: () = assert!(
    crate::check(&GOAL_ROWS).is_ok(),
    "a goal row is inconsistent"
);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::derive;

    #[test]
    fn setting_and_cancelling_ask_and_the_rest_run() {
        assert_eq!(derive(&GOAL_SET), Tier::Ask);
        assert_eq!(derive(&GOAL_CANCEL), Tier::Ask);
        assert_eq!(derive(&GOAL_EXTEND), Tier::Ask);
        assert_eq!(derive(&GOAL_ANSWER), Tier::Ask);
        assert_eq!(derive(&GOAL_LIST), Tier::Run);
        assert_eq!(derive(&GOAL_PAUSE), Tier::Run);
        assert_eq!(derive(&GOAL_RESUME), Tier::Run);
    }

    #[test]
    fn pause_and_resume_undo_each_other() {
        assert!(matches!(
            GOAL_PAUSE.inverse,
            Inverse::Compensate("goal_resume")
        ));
        assert!(matches!(
            GOAL_RESUME.inverse,
            Inverse::Compensate("goal_pause")
        ));
    }
}
