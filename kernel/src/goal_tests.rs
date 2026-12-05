//! `test=goal-run` (row G1 of `docs/plans/agents-os.md`): the first boot that
//! runs the `goals` agent. The plan is this case's own ([`APPS`]): `goals`
//! stays out of the shipped plans (`kabi::plan`) until it has been seen to run
//! here. The mock model answers the person's line with `goal_set` and each of
//! the agent's planning jobs with the goal's next step
//! (`xtask/src/mock_llm/acts.rs`).
//!
//! 1. The case makes `notes/q3/a.txt` in one action of its own (no row makes
//!    a folder), so the goal's scope has a folder to name.
//! 2. [`LINE`], typed in the Terminal's window, becomes `goal_set`, which asks
//!    on `desktop`'s card; `y` on the card sets the goal, and the shell queues
//!    `goal-add` for `goals`.
//! 3. `goals` takes the goal and plans its steps as `act` jobs: `fs_list` and
//!    `fs_read` of the folder run with no card, and log "goals: goal 1 step 1
//!    ran" and "step 2 ran" before the move's card. The agent plans only a
//!    goal it took from the shell's queue, so step 1's line is also goal-add
//!    reaching it.
//! 4. Step 3, `fs_move`, asks on the card. Until the `y` nothing moves; after
//!    it `a.txt` is `b.txt` and "step 3 ran". The planner's `say` then closes
//!    the goal: "goals: goal 1 done".
//! 5. `undo goals`, the person's line, undoes the agent's newest live entry,
//!    the move: it answers "Undone:" and `a.txt` is back.
//!
//! `test=goal-checkin` (G3) is the same boot with a deadline a minute away
//! ([`CHECKIN_LINE`]) and no `y` on the third step's card: the goal waits for the
//! person, so the panel posts "Goal '...' is waiting for you", the pane's header
//! shows `goals waiting`, and at 75% of the time to the deadline, with the goal
//! behind, the panel posts its check-in line, once. The case's own checks are on
//! the console (`xtask/src/cases/agent.rs`).
//!
//! `test=goal-answer` (G3) sets a goal whose planner asks which folder holds the
//! reports. The goal waits (`goal_list` says so), Kai's `goal_answer` asks on a
//! card holding the exact words and the person's no leaves it waiting, and the
//! person's own typed line answers it with no card: the planner is given the
//! words, and the goal ends.
//!
//! Every key is the case's own (`claim_tests::type_keys`), as `desk-sends`
//! types; the host sends none.

use crate::agent_desk_tests::{START, TERM_TITLE, click, wait};
use crate::claim_tests::{type_keys, type_text};
use crate::display::claim;
use crate::files_tests::ask;
use crate::{ask_box, input, ipc, log, process, terminal, threads};
use alloc::string::String;
use fsproto::{How, Reply, Request};
use kabi::handle::Rights;

/// The terminal's window, which the person types in, and the `goals` agent:
/// its routes are `llm`'s and the shell's, which carry its badge (`agent=`),
/// so it comes after the shell.
pub const APPS: &str = "term uses=desktop caps=call+term pages=4096 stack_pages=512\n\
     goals caps=call uses=llm+shell agent=goals pages=1024 stack_pages=64 burst_ms=10000";

const CASE: &str = "goal-run";
/// The person's line: `xtask/src/mock_llm/acts.rs`'s `GOAL_LINE`.
const LINE: &str = "move the files in notes/q3 into folders and keep at it";
/// The check-in case's line: `xtask/src/mock_llm/acts.rs`'s `CHECKIN_LINE`.
const CHECKIN_LINE: &str = "move the files in notes/q3 into folders within a minute";
const FOLDER: &str = "notes/q3";
const BEFORE: &str = "notes/q3/a.txt";
const AFTER: &str = "notes/q3/b.txt";
/// The action number of the case's own folder change.
const ACTION: u64 = 9_100;
/// `y` down and up: a card's first arms it, the second answers it.
const YES: [u8; 2] = [0x15, 0x95];
/// Past the card's settle time, in which it takes no key (#864).
const SETTLE_MS: u64 = termcore::menu::SETTLE_MS + 300;
/// Time for a key to reach `desktop`, and for the card to take it.
const KEY_MS: u64 = 1_000;
/// Most `y` pairs before the case gives up on a card.
const MAX_YES: usize = 5;
/// How long the agent's three steps may take, under TCG too: each is planned
/// by a job in llm, and the agent turns about once a second.
const STEPS_MS: u64 = 300_000;
const POLL_MS: u64 = 200;
const CALL_MS: u64 = 60_000;
/// Time for the planner's `say` to close the goal ("goals: goal 1 done")
/// before the case ends: the boot ends with the case, and xtask needs the line.
/// A planning job and a few of the agent's one-second turns, under TCG too.
const DONE_MS: u64 = 30_000;
/// The goal's deadline is a minute from the person's yes, so 75% is at 45 s: this
/// is past it, and past the check-in's trip through the shell to `desktop`, but
/// not past the deadline (the goal pauses there). The yes itself is part of it.
const CHECKIN_MS: u64 = 50_000;

/// `/home/user/notes/q3/a.txt`, made in one action.
fn make_folder() -> Result<(), &'static str> {
    wait(CASE, "fs", || ipc::server_of("fs").is_some())?;
    let home = kabi::fs::HOME_USER;
    let done = |reply: Reply| match reply {
        Reply::Done => Ok(()),
        _ => Err("goal-run: fs refused a request"),
    };
    done(ask(home, Request::Begin { action: ACTION })?)?;
    for folder in ["notes", FOLDER] {
        let open = Request::Open {
            path: folder.into(),
            rights: (Rights::READ | Rights::ENUMERATE).bits(),
            how: How::Mkdir,
        };
        if !matches!(ask(home, open)?, Reply::Opened(..)) {
            return Err("goal-run: notes/q3 cannot be made");
        }
    }
    let open = Request::Open {
        path: BEFORE.into(),
        rights: (Rights::READ | Rights::WRITE).bits(),
        how: How::CreateFile,
    };
    let Reply::Opened(_, file) = ask(home, open)? else {
        return Err("goal-run: notes/q3/a.txt cannot be made");
    };
    let write = Request::Write {
        off: 0,
        data: b"a file to sort".to_vec(),
    };
    done(ask(file, write)?)?;
    match ask(home, Request::Commit)? {
        Reply::Committed { .. } => Ok(()),
        _ => Err("goal-run: notes/q3 did not commit"),
    }
}

/// Whether `/home/user/<path>` is there.
fn exists(path: &str) -> bool {
    let open = Request::Open {
        path: path.into(),
        rights: 0,
        how: How::Existing,
    };
    matches!(ask(kabi::fs::HOME_USER, open), Ok(Reply::Opened(..)))
}

/// The card's question, once it shows.
fn card(what: &'static str, ms: u64) -> Result<String, &'static str> {
    for _ in 0..ms / POLL_MS {
        if ask_box::shown() {
            let question = ask_box::question().unwrap_or_default();
            log!("{CASE}: the card asks: {question}");
            return Ok(question);
        }
        threads::sleep_ms(POLL_MS);
    }
    log!("{CASE}: timed out waiting for {what}");
    Err(what)
}

/// `y` on the card, twice a time, past its settle time, until it goes.
fn yes() -> Result<(), &'static str> {
    threads::sleep_ms(SETTLE_MS);
    for _ in 0..MAX_YES {
        type_keys(&YES);
        threads::sleep_ms(KEY_MS);
        type_keys(&YES);
        threads::sleep_ms(KEY_MS);
        if !ask_box::shown() {
            return Ok(());
        }
    }
    Err("goal-run: y on the card did not answer it")
}

/// The desktop, the Terminal's window with the keys, and `goals` running.
fn open_terminal(at: &mut (i32, i32)) -> Result<(), &'static str> {
    threads::spawn("terminal", terminal::run, 0)?;
    wait(CASE, "desktop, term and goals", || {
        claim::showing()
            && !process::named("term").is_empty()
            && !process::named("goals").is_empty()
    })?;
    // term opens its window with its first call.
    threads::sleep_ms(3_000);
    click(at, TERM_TITLE);
    wait(
        CASE,
        "desktop to lend the keys to the terminal",
        input::leased,
    )
}

/// The goal's third step waits on the card and the person never answers it; the
/// check-in comes on its own at 75% of the minute.
pub fn checkin() -> Result<(), &'static str> {
    make_folder()?;
    log!("goal-checkin: made notes/q3/a.txt");
    let mut at = START;
    open_terminal(&mut at)?;
    type_text(CHECKIN_LINE);
    type_text("\n");
    let asked = card("goal_set on the card", CALL_MS)?;
    if !asked.contains("goal_set") {
        return Err("goal-checkin: the card did not ask for goal_set");
    }
    yes()?;
    log!("goal-checkin: y on the card set the goal, with a minute to its deadline");
    let asked = card("the third step on the card", STEPS_MS)?;
    if !asked.contains("fs_move") {
        return Err("goal-checkin: a step before the move asked on the card");
    }
    log!("goal-checkin: the third step asks on the card, and nobody answers it");
    // The goal is behind its time: the check-in is posted before the deadline.
    threads::sleep_ms(CHECKIN_MS);
    if !exists(BEFORE) || exists(AFTER) {
        return Err("goal-checkin: the move ran without the person's yes");
    }
    log!("goal-checkin: the goal waited for the person past 75% of its time");
    Ok(())
}

pub fn check() -> Result<(), &'static str> {
    make_folder()?;
    log!("{CASE}: made notes/q3/a.txt");
    let mut at = START;
    open_terminal(&mut at)?;
    type_text(LINE);
    type_text("\n");
    let asked = card("goal_set on the card", CALL_MS)?;
    if !asked.contains("goal_set") {
        return Err("goal-run: the card did not ask for goal_set");
    }
    yes()?;
    log!("{CASE}: y on the card set the goal");
    // Two reads run with no card; the first card after is the move's.
    let asked = card("the third step on the card", STEPS_MS)?;
    if !asked.contains("fs_move") {
        return Err("goal-run: a step before the move asked on the card");
    }
    if !exists(BEFORE) || exists(AFTER) {
        return Err("goal-run: the move ran before the person's yes");
    }
    log!("{CASE}: the third step, fs_move, asks on the card and has not run");
    yes()?;
    wait(CASE, "the move to run", || exists(AFTER) && !exists(BEFORE))?;
    log!("{CASE}: y ran the third step: a.txt is b.txt");
    // The shell logs the step's entry when its answer comes back to it.
    threads::sleep_ms(2_000);
    let reply = ipc::call("shell", b"undo goals", CALL_MS)
        .map_err(|_| "goal-run: undo goals got no reply")?;
    let reply = String::from_utf8_lossy(&reply);
    log!("{CASE}: undo goals answered {reply:?}");
    if !reply.contains("Undone:") {
        return Err("goal-run: undo goals did not undo");
    }
    if !exists(BEFORE) || exists(AFTER) {
        return Err("goal-run: undo goals did not put a.txt back");
    }
    threads::sleep_ms(DONE_MS);
    log!(
        "goal-run: the goal ran two steps unattended, asked for the third, ran it on y, and undo goals put it back"
    );
    Ok(())
}

/// `goal-answer`'s line: `xtask/src/mock_llm/acts.rs`'s `ANSWER_GOAL_LINE`, a
/// goal whose planner asks which folder holds the reports.
const ANSWER_GOAL_LINE: &str = "move the reports in notes/q3 into folders and keep at it";
/// The line that has Kai call `goal_answer(1, ...)`: `ANSWER_LINE`, the card's
/// exact words, and the same words typed as the person's own line.
const ANSWER_LINE: &str = "answer goal 1: the reports are in notes/q3";
const ANSWER_WORDS: &str = "the reports are in notes/q3";
const ANSWER_TYPED: &[u8] = b"goal_answer 1 the reports are in notes/q3";
/// `n` down and up: a card's first arms it, the second answers it.
const NO: [u8; 2] = [0x31, 0xb1];

/// A goal asks which folder holds the reports. Kai's `goal_answer` asks on a
/// card with the exact words, and the person's no leaves the goal waiting; the
/// person's own line then answers it with no card, and the goal goes on and ends.
pub fn answer() -> Result<(), &'static str> {
    const CASE: &str = "goal-answer";
    make_folder()?;
    let mut at = START;
    open_terminal(&mut at)?;
    type_text(ANSWER_GOAL_LINE);
    type_text("\n");
    let asked = card("goal_set on the card", CALL_MS)?;
    if !asked.contains("goal_set") {
        return Err("goal-answer: the card did not ask for goal_set");
    }
    yes()?;
    log!("{CASE}: y on the card set the goal");
    // The planner asks its question: goal_list shows the goal waiting.
    listed("goal 1 waiting", STEPS_MS)?;
    log!("{CASE}: goal 1 waits for the person's answer");
    type_text(ANSWER_LINE);
    type_text("\n");
    let asked = card("goal_answer on the card", CALL_MS)?;
    if !asked.contains("goal_answer") || !asked.contains(ANSWER_WORDS) {
        return Err("goal-answer: the card did not show the call and the exact words");
    }
    log!("{CASE}: Kai's goal_answer asks on the card with the exact words");
    threads::sleep_ms(SETTLE_MS);
    for _ in 0..MAX_YES {
        type_keys(&NO);
        threads::sleep_ms(KEY_MS);
        type_keys(&NO);
        threads::sleep_ms(KEY_MS);
        if !ask_box::shown() {
            break;
        }
    }
    if ask_box::shown() {
        return Err("goal-answer: n on the card did not answer it");
    }
    let still = listed("goal 1 waiting", CALL_MS)?;
    log!(
        "{CASE}: a no leaves goal 1 waiting: {}",
        still.replace('\n', "; ")
    );
    let reply = ipc::call("shell", ANSWER_TYPED, CALL_MS)
        .map_err(|_| "goal-answer: the typed answer got no reply")?;
    let reply = String::from_utf8_lossy(&reply);
    log!("{CASE}: the person's own line answered {reply:?}");
    if ask_box::shown() || !reply.contains("Done: goal 1 has your answer") {
        return Err("goal-answer: the person's own line was not taken with no card");
    }
    // The shell lists a goal goals ended as "ended", or as "done" once its report
    // is in: either is the end.
    let mut ended = false;
    for _ in 0..STEPS_MS / 1_000 {
        let reply = ipc::call("shell", GOALS_LINE, CALL_MS).unwrap_or_default();
        let reply = String::from_utf8_lossy(&reply);
        if reply.contains("goal 1 ended") || reply.contains("goal 1 done") {
            ended = true;
            break;
        }
        threads::sleep_ms(1_000);
    }
    if !ended {
        return Err("goal-answer: goal 1 did not end after its answer");
    }
    threads::sleep_ms(DONE_MS);
    log!("{CASE}: the answer went to the planner and the goal ended");
    Ok(())
}

/// `goal-set`'s lines: `xtask/src/mock_llm/acts.rs`'s `SET_STEPS_LINE`,
/// `SET_BY_LINE`, `GOALS_LINE` and the resumes.
const STEPS_LINE: &str = "sort the files in notes/q3 one at a time";
const BY_LINE: &str = "sort the files in notes/q3 by the minute";
const GOALS_LINE: &[u8] = b"show my goals";
const RESUME_STEPS: &str = "resume goal 1";
const RESUME_BY: &[u8] = b"resume goal 2";
/// How long goal 2's minute and its stop may take, under TCG too.
const STOP_MS: u64 = 180_000;

/// `goal_list`'s answer, once it holds `what`.
fn listed(what: &str, ms: u64) -> Result<String, &'static str> {
    for _ in 0..ms / 1_000 {
        if let Ok(reply) = ipc::call("shell", GOALS_LINE, CALL_MS) {
            let reply = String::from_utf8_lossy(&reply).into_owned();
            if reply.contains(what) {
                return Ok(reply);
            }
        }
        threads::sleep_ms(1_000);
    }
    log!("goal-set: goal_list never held {what:?}");
    Err("goal-set: goal_list never showed what the case waited for")
}

/// A goal set on the card from `line`, whose card names `steps`.
fn set_goal(line: &str, steps: &str) -> Result<(), &'static str> {
    type_text(line);
    type_text("\n");
    let asked = card("goal_set on the card", CALL_MS)?;
    if !asked.contains("goal_set") || !asked.contains(steps) {
        return Err("goal-set: the card did not ask for goal_set with its steps");
    }
    yes()
}

/// G2's resume after a stop: goal 1, set for one step, stops on its steps;
/// its resume asks on the card with its own first budget, and y runs one
/// `goal_extend`. Goal 2, set for 500 steps by a minute from now, stops at
/// its deadline; its resume asks nothing and points to `goal_extend(2, by=…)`.
pub fn set() -> Result<(), &'static str> {
    make_folder()?;
    log!("goal-set: made notes/q3/a.txt");
    let mut at = START;
    open_terminal(&mut at)?;
    set_goal(STEPS_LINE, "up to 1 steps")?;
    log!("goal-set: y set goal 1, for one step");
    set_goal(BY_LINE, "up to 500 steps")?;
    log!("goal-set: y set goal 2, for 500 steps by a minute from now");
    listed("goal 1 stopped", STEPS_MS)?;
    log!("goal-set: goal 1 stopped on its steps");
    type_text(RESUME_STEPS);
    type_text("\n");
    let asked = card("the resume's card", CALL_MS)?;
    if !asked.contains("Out of steps. Give with goal_extend(1): steps +1 to 2?") {
        return Err("goal-set: the resume's card did not name goal 1's own budget");
    }
    log!("goal-set: the resume asks to add goal 1's first budget with goal_extend(1)");
    yes()?;
    // goals gives it once and goes on: its report holds the new total.
    listed("active 1/2", STEPS_MS)?;
    log!("goal-set: y gave goal 1 one step more, 2 in all, and it went on");
    listed("goal 2 stopped", STOP_MS)?;
    log!("goal-set: goal 2 stopped at its deadline");
    let reply = ipc::call("shell", RESUME_BY, CALL_MS)
        .map_err(|_| "goal-set: the deadline resume got no reply")?;
    let reply = String::from_utf8_lossy(&reply);
    log!("goal-set: resume goal 2 answered {reply:?}");
    if !reply.contains("Resuming needs a later deadline: goal_extend(2, by=") || ask_box::shown() {
        return Err("goal-set: the deadline resume did not point to goal_extend by");
    }
    log!(
        "goal-set: a steps stop resumed on one card with the goal's own budget, and a deadline stop pointed to goal_extend by"
    );
    Ok(())
}
