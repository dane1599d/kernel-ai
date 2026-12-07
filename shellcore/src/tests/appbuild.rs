//! `app_build` ("Kai builds apps", piece 3) against a fake model, `pkg` and
//! `cc`: the source kept in `/home/user/apps/<name>/`, built at `local-next`'s
//! version, tried on stub imports, repaired with `cc`'s or the trial's exact
//! errors, logged with its hash, provenance and trial, and never installed.

use super::*;
use crate::ccbuild::CcBuilt;
use alloc::vec;
use llmproto::act::{ActError, Call};
use llmproto::script::{Answer, AnswerError, Lang};

const PROVENANCE: &str = "built-by cc 631e318432aeaaf72d6d2dfc93085766934314a2 source 5e1f5e1f5e1f5e1f5e1f5e1f5e1f5e1f5e1f5e1f5e1f5e1f5e1f5e1f5e1f5e1f";
const SOURCE: &str = "#include <kaiapp.h>\n#include <string.h>\nstruct state { I64 left; };\nvoid init(struct state *s) { s->left = 60; }\n";
const TIMER: &str =
    r#"{"name":"app_build","arguments":{"name":"timer","request":"a countdown timer"}}"#;

fn call(json: &str) -> Result<Call, ActError> {
    Ok(llmproto::act::parse(json).unwrap())
}

fn app(script: &str) -> Result<Answer, AnswerError> {
    Ok(Answer {
        summary: String::from("A countdown timer."),
        script: String::from(script),
    })
}

fn built() -> CcBuilt {
    CcBuilt {
        app: true,
        bytes: 9_216,
        provenance: String::from(PROVENANCE),
        path: String::from("/home/user/apps/timer.kai"),
    }
}

/// A shell whose model calls `app_build` for the timer, then writes `cards`.
fn asked(cards: Vec<Result<Answer, AnswerError>>) -> (Rc<FakeHost>, Shell) {
    let host = FakeHost::new();
    host.calls.borrow_mut().push_back(call(TIMER));
    host.answers.borrow_mut().extend(cards);
    let shell = shell(&host);
    (host, shell)
}

#[test]
fn an_app_is_written_built_and_logged_with_its_source_hash_but_not_installed() {
    let (host, mut shell) = asked(vec![app(SOURCE)]);
    host.pkg_answers
        .borrow_mut()
        .push_back(Ok(String::from("0.0.1")));
    host.cc_builds.borrow_mut().push_back(Ok(built()));
    let reply = shell.eval("make me a countdown timer app");
    assert!(
        reply.ok
            && reply
                .text
                .contains("Built timer 0.0.1 (9216 bytes): A countdown timer."),
        "{reply:?}"
    );
    // The card got the name and the request, as an app request.
    let asked = host.script_requests.borrow().clone();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].lang, Lang::App);
    assert_eq!(asked[0].request, "timer\na countdown timer");
    // The source is kept where "Show code" finds it, then built from there.
    assert_eq!(
        *host.app_sources.borrow(),
        [(String::from("timer"), String::from(SOURCE))]
    );
    assert_eq!(
        *host.pkg_sent.borrow(),
        [
            "local-next timer",
            "cc_build /home/user/apps/timer 0.0.1",
            "cc_trial timer"
        ]
    );
    // Logged with the source's hash and cc's provenance; nothing went to local.
    let actlog = shell.eval("log actlog").text;
    let hash = crate::appbuild::sha256(SOURCE);
    assert!(actlog.contains(&hash), "{actlog}");
    assert!(actlog.contains(PROVENANCE), "{actlog}");
    assert!(actlog.contains("not_installed"), "{actlog}");
    assert!(actlog.contains("trial init, started"), "{actlog}");
    assert!(
        !host
            .pkg_sent
            .borrow()
            .iter()
            .any(|s| s.starts_with("local "))
    );
}

#[test]
fn a_build_cc_refuses_is_repaired_with_its_errors_then_given_up_after_three() {
    let cards = (0..4).map(|_| app(SOURCE)).collect();
    let (host, mut shell) = asked(cards);
    for _ in 0..4 {
        host.pkg_answers
            .borrow_mut()
            .push_back(Ok(String::from("0.0.1")));
        host.cc_builds
            .borrow_mut()
            .push_back(Err(String::from("main.c:4: error: 'tick' undeclared")));
    }
    let reply = shell.eval("make me a countdown timer app");
    assert!(
        !reply.ok && reply.text.contains("did not build after 3 repairs"),
        "{reply:?}"
    );
    let asked = host.script_requests.borrow().clone();
    assert_eq!(asked.len(), 4);
    assert_eq!(asked[0].repair, None);
    // Each repair has the source as written and cc's exact error.
    assert_eq!(
        asked[1].repair,
        Some((
            String::from(SOURCE),
            String::from("cc build refused it:\nmain.c:4: error: 'tick' undeclared")
        ))
    );
    // The failure is logged, and nothing was built to install.
    assert!(shell.eval("log actlog").text.contains("failed:"));
    assert!(shell.app_built.is_none());
}

#[test]
fn a_repaired_build_is_kept_once_it_builds() {
    let (host, mut shell) = asked(vec![app(SOURCE), app(SOURCE)]);
    let mut pkg = host.pkg_answers.borrow_mut();
    pkg.push_back(Ok(String::from("0.0.1")));
    pkg.push_back(Ok(String::from("0.0.1")));
    drop(pkg);
    let mut builds = host.cc_builds.borrow_mut();
    builds.push_back(Err(String::from("main.c:2: error: expected ';'")));
    builds.push_back(Ok(built()));
    drop(builds);
    let reply = shell.eval("make me a countdown timer app");
    assert!(reply.ok, "{reply:?}");
    assert_eq!(host.script_requests.borrow().len(), 2);
    let kept = shell.app_built.clone().expect("a build waits for its card");
    assert_eq!(
        (kept.name.as_str(), kept.version.as_str()),
        ("timer", "0.0.1")
    );
    assert_eq!(kept.source, crate::appbuild::sha256(SOURCE));
}

/// C on #609: a call the line did not plainly ask for (no "app" cue: the
/// model added it, or read a vague line as it) asks once, and only an Allow
/// writes and builds.
#[test]
fn a_build_the_line_did_not_ask_for_asks_first_and_runs_on_an_allow() {
    let (host, mut shell) = asked(vec![app(SOURCE)]);
    let reply = shell.eval("I'd like a countdown timer");
    assert!(reply.to_wire().starts_with("menu 1 "), "{reply:?}");
    assert!(host.script_requests.borrow().is_empty(), "nothing yet");
    assert!(host.app_sources.borrow().is_empty());
    host.pkg_answers
        .borrow_mut()
        .push_back(Ok(String::from("0.0.1")));
    host.cc_builds.borrow_mut().push_back(Ok(built()));
    let once = host.mint(1, "app_build(\"timer\", \"a countdown timer\")");
    let done = shell.eval(&format!("answer 1 allow once={once}"));
    assert!(
        done.ok && done.text.contains("Built timer 0.0.1"),
        "{done:?}"
    );
    assert_eq!(host.app_sources.borrow().len(), 1);
    assert!(shell.eval("log actlog").text.contains("consent=yes"));
}

/// C on #609: a main.c Kai did not write is the person's, and is never
/// overwritten; one Kai wrote is built again.
#[test]
fn a_hand_edited_source_is_never_overwritten() {
    let (host, mut shell) = asked(vec![app(SOURCE)]);
    host.app_sources
        .borrow_mut()
        .push((String::from("timer"), String::from("/* mine */\n")));
    let reply = shell.eval("make me a countdown timer app");
    assert!(
        !reply.ok && reply.text.contains("was changed since Kai wrote it"),
        "{reply:?}"
    );
    assert!(host.script_requests.borrow().is_empty());
    assert_eq!(host.app_sources.borrow().len(), 1, "left as it was");
    // Kai's own source is rebuilt, here and after a restart (from the log).
    let (host, mut shell) = asked(vec![app(SOURCE)]);
    host.pkg_answers
        .borrow_mut()
        .push_back(Ok(String::from("0.0.1")));
    host.cc_builds.borrow_mut().push_back(Ok(built()));
    assert!(shell.eval("make me a countdown timer app").ok);
    host.calls.borrow_mut().push_back(call(TIMER));
    host.answers.borrow_mut().push_back(app(SOURCE));
    host.pkg_answers
        .borrow_mut()
        .push_back(Ok(String::from("0.0.2")));
    host.cc_builds.borrow_mut().push_back(Ok(built()));
    shell.app_written.clear();
    let again = shell.eval("make me a countdown timer app");
    assert!(
        again.ok && again.text.contains("Built timer 0.0.2"),
        "{again:?}"
    );
}

#[test]
fn a_bad_name_or_no_card_builds_nothing() {
    let bad = r#"{"name":"app_build","arguments":{"name":"Timer!","request":"a timer"}}"#;
    let host = FakeHost::new();
    host.calls.borrow_mut().push_back(call(bad));
    let mut shell = shell(&host);
    let reply = shell.eval("make me a timer app");
    assert!(
        !reply.ok && reply.text.contains("an app's name"),
        "{reply:?}"
    );
    assert!(host.script_requests.borrow().is_empty());
    // Until the c-app-1 card is there, the llm service says so, and nothing is kept.
    let no_card = AnswerError::NoScript(String::from(llmproto::script::NO_APP_CARD));
    let (host, mut shell) = asked(vec![Err(no_card)]);
    let reply = shell.eval("make me a countdown timer app");
    assert!(
        !reply.ok && reply.text.contains("the c-app-1 card is not here yet"),
        "{reply:?}"
    );
    assert!(host.app_sources.borrow().is_empty());
}

/// The trial is the program's test: a failing one is repaired with exactly
/// what it said, and a passing one is kept.
#[test]
fn a_build_whose_trial_fails_is_repaired_with_the_trial_s_words() {
    let (host, mut shell) = asked(vec![app(SOURCE), app(SOURCE)]);
    for version in ["0.0.1", "0.0.1"] {
        host.pkg_answers
            .borrow_mut()
            .push_back(Ok(String::from(version)));
        host.cc_builds.borrow_mut().push_back(Ok(built()));
    }
    host.cc_trials
        .borrow_mut()
        .push_back(Err(String::from("init: its state does not say its schema")));
    let reply = shell.eval("make me a countdown timer app");
    assert!(reply.ok && reply.text.contains("Built timer"), "{reply:?}");
    let asked = host.script_requests.borrow().clone();
    assert_eq!(asked.len(), 2);
    assert_eq!(
        asked[1].repair,
        Some((
            String::from(SOURCE),
            String::from(
                "its trial failed:
init: its state does not say its schema"
            )
        ))
    );
}

/// A trial that failed through no fault of the program's spends no repair on
/// it, and nothing waits to be installed.
#[test]
fn a_trial_cc_could_not_run_is_reported_and_not_repaired() {
    let (host, mut shell) = asked(vec![app(SOURCE)]);
    host.pkg_answers
        .borrow_mut()
        .push_back(Ok(String::from("0.0.1")));
    host.cc_builds.borrow_mut().push_back(Ok(built()));
    host.cc_trials
        .borrow_mut()
        .push_back(Err(String::from("internal: the trial's artifact: no Shm")));
    let reply = shell.eval("make me a countdown timer app");
    assert!(
        !reply.ok
            && reply
                .text
                .contains("cc could not try it: the trial's artifact: no Shm"),
        "{reply:?}"
    );
    assert_eq!(host.script_requests.borrow().len(), 1);
    assert!(shell.app_built.is_none());
}

/// T on #617: a build cc could not run (`internal: `, such as a read-only
/// `Shm`) is reported, and no repair is spent on it.
#[test]
fn a_build_cc_could_not_run_is_reported_and_not_repaired() {
    let (host, mut shell) = asked(vec![app(SOURCE)]);
    host.pkg_answers
        .borrow_mut()
        .push_back(Ok(String::from("0.0.1")));
    host.cc_builds.borrow_mut().push_back(Err(String::from(
        "internal: cc cannot map the Shm read-write: Denied",
    )));
    let reply = shell.eval("make me a countdown timer app");
    assert!(
        !reply.ok
            && reply.text.contains(
                "cc could not build Kai's app timer: cc cannot map the Shm read-write: Denied"
            ),
        "{reply:?}"
    );
    assert_eq!(host.script_requests.borrow().len(), 1);
    assert!(
        !host
            .pkg_sent
            .borrow()
            .iter()
            .any(|s| s.starts_with("cc_trial"))
    );
    assert!(shell.app_built.is_none());
}

#[test]
fn internal_is_said_as_cc_says_it() {
    assert_eq!(crate::appbuild::INTERNAL, ccserve::trial::INTERNAL);
}

/// C on #609: only an `app_build` entry's own source line and change make a
/// `main.c` Kai's, not another entry that quotes the line.
#[test]
fn a_source_line_in_another_entry_does_not_make_a_main_c_kai_s() {
    let mine = "/* mine */
";
    let (host, mut shell) = asked(vec![app(SOURCE)]);
    host.app_sources
        .borrow_mut()
        .push((String::from("timer"), String::from(mine)));
    let line = format!(
        "source /home/user/apps/timer/main.c sha256 {}",
        crate::appbuild::sha256(mine)
    );
    shell.log.push(crate::actlog::Entry {
        agent: agentid::Name::kai(),
        id: 90,
        t_ns: 0,
        form: crate::actlog::Form::Call,
        of: None,
        tier: None,
        pack: None,
        consent: String::from("asked"),
        state: crate::actlog::State::Done,
        request: String::from("note it"),
        script: format!(
            "app_build(\"timer\", \"x\")
{line}"
        ),
        outcome: String::from("ran"),
        changes: vec![crate::actlog::Change {
            action: String::from("fs_write"),
            owner: String::from("fs"),
            res: String::from("/home/user/notes.txt"),
            before: String::new(),
            after: line.clone(),
            inverse: None,
        }],
    });
    let reply = shell.eval("make me a countdown timer app");
    assert!(
        !reply.ok && reply.text.contains("was changed since Kai wrote it"),
        "{reply:?}"
    );
}

/// An app that names a variable after a kaiapp.h call is refused before
/// compiling, and the repair has why.
#[test]
fn an_app_shadowing_a_kaiapp_call_is_refused_before_compiling_and_repaired() {
    let shadowing = "#include <kaiapp.h>\nstruct state { I64 left; };\nchar Format[32];\n";
    let (host, mut shell) = asked(vec![app(shadowing), app(SOURCE)]);
    host.pkg_answers
        .borrow_mut()
        .push_back(Ok(String::from("0.0.1")));
    host.cc_builds.borrow_mut().push_back(Ok(built()));
    let reply = shell.eval("make me a countdown timer app");
    assert!(reply.ok, "{reply:?}");
    let asked = host.script_requests.borrow().clone();
    assert_eq!(asked.len(), 2);
    let (_, why) = asked[1].repair.clone().expect("a repair");
    assert!(
        why.contains("That app was refused before compiling:\nline 3: `Format` is a function"),
        "{why}"
    );
    assert!(
        host.cc_builds.borrow().is_empty(),
        "built once, after the repair"
    );
}

#[test]
fn a_state_too_big_for_the_runtime_is_repaired_with_its_limit_named() {
    use crate::appbuild::{STATE_CHECK_NAME, STATE_HINT};
    // cc's check names the array the hint looks for.
    assert!(ccserve::build::STATE_CHECK.contains(STATE_CHECK_NAME));
    let (host, mut shell) = asked(vec![app(SOURCE), app(SOURCE)]);
    let refused =
        format!("main.c(17): array size must be greater than 0, but -1 {STATE_CHECK_NAME}");
    let mut pkg = host.pkg_answers.borrow_mut();
    pkg.push_back(Ok(String::from("0.0.1")));
    pkg.push_back(Ok(String::from("0.0.1")));
    drop(pkg);
    host.cc_builds.borrow_mut().push_back(Err(refused.clone()));
    let _ = shell.eval("make me a notes app");
    let asked = host.script_requests.borrow().clone();
    let (_, why) = asked[1].repair.clone().unwrap();
    assert_eq!(why, format!("cc build refused it:\n{STATE_HINT}{refused}"));
    assert!(STATE_HINT.contains("4096 bytes"));
}

#[test]
fn a_change_to_an_app_kai_wrote_sends_its_main_c_and_builds_the_next_version() {
    let (host, mut shell) = asked(vec![app(SOURCE)]);
    host.pkg_answers
        .borrow_mut()
        .push_back(Ok(String::from("0.0.1")));
    host.cc_builds.borrow_mut().push_back(Ok(built()));
    assert!(shell.eval("make me a countdown timer app").ok);
    // The person asks for a change to the same app.
    const BEEP: &str =
        r#"{"name":"app_build","arguments":{"name":"timer","request":"make it beep"}}"#;
    let changed = format!("{SOURCE}void beep(void);\n");
    host.calls.borrow_mut().push_back(call(BEEP));
    host.answers.borrow_mut().push_back(app(&changed));
    host.pkg_answers
        .borrow_mut()
        .push_back(Ok(String::from("0.0.2")));
    host.cc_builds.borrow_mut().push_back(Ok(built()));
    let reply = shell.eval("build the timer app again so that it can make it beep");
    assert!(reply.text.contains("Built timer 0.0.2"), "{reply:?}");
    // The model got the app it wrote, and the words, to change it.
    let asked = host.script_requests.borrow().clone();
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[1].request, "timer\nmake it beep");
    assert_eq!(
        asked[1].repair,
        Some((String::from(SOURCE), llmproto::app::change("make it beep")))
    );
    // A first build sends nothing to change.
    assert_eq!(asked[0].repair, None);
    // Built, not installed: `install timer` asks before it replaces 0.0.1.
    assert!(
        !host
            .pkg_sent
            .borrow()
            .iter()
            .any(|s| s.starts_with("local "))
    );
}

/// #1172's review: a `.c` or `.h` file beside main.c in the app's folder is
/// refused once, before any model round, with what to do.
#[test]
fn a_foreign_source_in_the_apps_folder_is_refused_before_any_round() {
    let (host, mut shell) = asked(vec![app(SOURCE)]);
    host.files
        .borrow_mut()
        .insert(String::from("apps/timer/extra.c"), String::from("int x;"));
    let reply = shell.eval("make me a countdown timer app");
    assert!(
        !reply.ok
            && reply.text.contains(crate::ccbuild::NOT_KAIS)
            && reply.text.contains("give the app another name"),
        "{reply:?}"
    );
    assert!(
        host.script_requests.borrow().is_empty(),
        "no model round spent"
    );
}

fn too_long() -> Result<Answer, AnswerError> {
    Err(AnswerError::Rejected(String::from(
        "the script is 4116 bytes; the limit is 4096",
    )))
}

/// A refused answer has no source of its own: the next round sends the one
/// the refused round had, so a change is not lost and a repair keeps what it
/// repairs.
#[test]
fn a_refused_change_is_asked_again_with_the_kept_source() {
    let (host, mut shell) = asked(vec![app(SOURCE)]);
    host.pkg_answers
        .borrow_mut()
        .push_back(Ok(String::from("0.0.1")));
    host.cc_builds.borrow_mut().push_back(Ok(built()));
    assert!(shell.eval("make me a countdown timer app").ok);
    const BEEP: &str =
        r#"{"name":"app_build","arguments":{"name":"timer","request":"make it beep"}}"#;
    host.calls.borrow_mut().push_back(call(BEEP));
    host.answers
        .borrow_mut()
        .extend([too_long(), app(&format!("{SOURCE}void beep(void);\n"))]);
    host.pkg_answers
        .borrow_mut()
        .push_back(Ok(String::from("0.0.2")));
    host.cc_builds.borrow_mut().push_back(Ok(built()));
    let reply = shell.eval("build the timer app again so that it can make it beep");
    assert!(reply.text.contains("Built timer 0.0.2"), "{reply:?}");
    let asked = host.script_requests.borrow().clone();
    assert_eq!(asked.len(), 3);
    assert_eq!(asked[2].request, "timer\nmake it beep");
    assert_eq!(
        asked[2].repair,
        Some((
            String::from(SOURCE),
            String::from("the script is 4116 bytes; the limit is 4096")
        ))
    );
}

#[test]
fn a_refused_repair_is_asked_again_with_the_source_it_repairs() {
    let (host, mut shell) = asked(vec![app(SOURCE), too_long(), app(SOURCE)]);
    for _ in 0..2 {
        host.pkg_answers
            .borrow_mut()
            .push_back(Ok(String::from("0.0.1")));
    }
    let mut builds = host.cc_builds.borrow_mut();
    builds.push_back(Err(String::from("main.c:4: error: 'tick' undeclared")));
    builds.push_back(Ok(built()));
    drop(builds);
    assert!(shell.eval("make me a countdown timer app").ok);
    let asked = host.script_requests.borrow().clone();
    assert_eq!(asked.len(), 3);
    assert_eq!(
        asked[2].repair.clone().map(|r| r.0),
        Some(String::from(SOURCE))
    );
    assert!(asked[2].repair.clone().unwrap().1.contains("4116 bytes"));
}

#[test]
fn a_refused_first_answer_of_a_new_app_is_asked_again_with_no_source() {
    let (host, mut shell) = asked(vec![too_long(), app(SOURCE)]);
    host.pkg_answers
        .borrow_mut()
        .push_back(Ok(String::from("0.0.1")));
    host.cc_builds.borrow_mut().push_back(Ok(built()));
    assert!(shell.eval("make me a countdown timer app").ok);
    let asked = host.script_requests.borrow().clone();
    assert_eq!(asked.len(), 2);
    assert_eq!(
        asked[1].repair,
        Some((
            String::new(),
            String::from("the script is 4116 bytes; the limit is 4096")
        ))
    );
}
