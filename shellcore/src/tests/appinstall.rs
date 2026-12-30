//! The install card ("Kai builds apps", piece 4): `install it`, `install
//! <name>` and the act model's `app_install` ask on the trusted path's menu,
//! bound to the build and its source; only an Allow whose `ONCE` checks
//! installs, and `undo` switches back.

use super::*;
use crate::ccbuild::CcBuilt;
use alloc::vec;
use llmproto::script::{Answer, AnswerError};

const SOURCE: &str = "#include <kaiapp.h>\nstruct state { I64 left; };\n";
const TIMER: &str =
    r#"{"name":"app_build","arguments":{"name":"timer","request":"a countdown timer"}}"#;
const INSTALL: &str = r#"{"name":"app_install","arguments":{"name":"timer"}}"#;

fn app() -> Result<Answer, AnswerError> {
    Ok(Answer {
        summary: String::from("A countdown timer."),
        script: String::from(SOURCE),
    })
}

/// A shell that has built the timer, as entry 1.
pub(super) fn built() -> (Rc<FakeHost>, Shell) {
    built_with(&["app/log", "ui/view"])
}

/// A shell that has built the timer, whose artifact imports `imports`.
fn built_with(imports: &[&str]) -> (Rc<FakeHost>, Shell) {
    let host = FakeHost::new();
    host.cc_artifact.borrow_mut().imports =
        imports.iter().map(|i| format!("kai:{i}@0.1.0")).collect();
    host.calls
        .borrow_mut()
        .push_back(Ok(llmproto::act::parse(TIMER).unwrap()));
    host.answers.borrow_mut().extend(vec![app()]);
    host.pkg_answers
        .borrow_mut()
        .push_back(Ok(String::from("0.0.1")));
    host.cc_builds.borrow_mut().push_back(Ok(CcBuilt {
        app: true,
        bytes: 9_216,
        provenance: String::from(
            "built-by cc 631e318432aeaaf72d6d2dfc93085766934314a2 source 5e1f",
        ),
        path: String::from("/home/user/apps/timer.kai"),
    }));
    let mut shell = shell(&host);
    let done = shell.eval("make me a countdown timer app");
    assert!(
        done.ok
            && done
                .text
                .ends_with("`show code` shows it, and `install timer` asks to install it."),
        "{done:?}"
    );
    (host, shell)
}

/// The card's call for the source the host holds now.
pub(super) fn call_for(host: &FakeHost) -> String {
    let sha = crate::appbuild::sha256(&host.app_sources.borrow()[0].1);
    format!("app_install(\"timer\", \"0.0.1\", \"{}\")", &sha[..16])
}

fn locals(host: &FakeHost) -> usize {
    host.pkg_sent
        .borrow()
        .iter()
        .filter(|s| s.starts_with("local "))
        .count()
}

#[test]
fn install_timer_asks_on_the_card_and_an_allow_installs_it_with_its_undo() {
    let (host, mut shell) = built();
    let call = call_for(&host);
    let card = shell.eval("install timer");
    let menu = termcore::menu::Menu::decode(&card.to_wire()).expect("a menu");
    assert_eq!(menu.id, 2);
    assert_eq!(menu.call(), call);
    assert_eq!(
        menu.question(),
        format!("Install Kai's app, 9 KiB, using app/log, ui/view, with {call}?")
    );
    // What it is, in the model's words and labelled so, outside the ONCE.
    assert_eq!(menu.detail(), "Kai says it: A countdown timer.");
    assert_eq!(locals(&host), 0, "nothing installs before the Allow");
    host.pkg_answers
        .borrow_mut()
        .push_back(Ok(String::from("timer 0.0.1 generation 5 from 4 started")));
    let once = host.mint(2, &call);
    let done = shell.eval(&format!("answer 2 allow once={once}"));
    assert_eq!(
        done,
        ok(
            "Installed Kai's app timer 0.0.1 as generation 5; it opens now. undo removes it, and its source stays in /home/user/apps/timer/."
        )
    );
    assert_eq!(
        host.pkg_sent.borrow().last().unwrap(),
        &format!("local timer /home/user/apps/timer.kai sha256 {ARTIFACT_SHA}")
    );
    let log = shell.eval("log actlog").text;
    // Both entries record the artifact's hash: the bytes pkg installed.
    let artifact = format!("artifact /home/user/apps/timer.kai sha256 {ARTIFACT_SHA}");
    assert_eq!(log.matches(&artifact).count(), 2, "{log}");
    assert!(log.contains("app_install owner=pkg"), "{log}");
    assert!(log.contains("inv=local:5:4"), "{log}");
    assert!(log.contains("consent=yes"), "{log}");
    // Installed once: another card is refused, with why.
    let again = shell.eval("install it");
    assert!(
        !again.ok && again.text.contains("is installed already"),
        "{again:?}"
    );
    answers_switch_back(&host);
    assert_eq!(
        shell.eval("undo"),
        ok("Undone: packages back to generation 4")
    );
    assert_eq!(host.pkg_sent.borrow().last().unwrap(), "switch-back 4 5");
    assert_eq!(host.app_sources.borrow().len(), 1, "the source stays");
    // Undone, the same build may be asked about again.
    let after = shell.eval("install it");
    assert!(after.to_wire().starts_with("menu "), "{after:?}");
}

/// "It opens now" is pkg's word that it started, never a guess.
#[test]
fn an_app_pkg_did_not_start_is_not_said_to_open() {
    let (host, mut shell) = built();
    shell.eval("install timer");
    host.pkg_answers
        .borrow_mut()
        .push_back(Ok(String::from("timer 0.0.1 generation 5 from 4")));
    let once = host.mint(2, &call_for(&host));
    let done = shell.eval(&format!("answer 2 allow once={once}"));
    assert_eq!(
        done,
        ok(
            "Installed Kai's app timer 0.0.1 as generation 5, but it did not start. undo removes it, and its source stays in /home/user/apps/timer/."
        )
    );
}

/// `remove timer` takes out an installed app whatever came since, and its undo
/// brings it back; an agent's step may not.
#[test]
fn remove_takes_out_an_app_kai_built_and_undo_brings_it_back() {
    let (host, mut shell) = built();
    let says = |text: &str| {
        let answer = Ok(String::from(text));
        host.pkg_answers.borrow_mut().push_back(answer);
    };
    shell.eval("install timer");
    says("timer 0.0.1 generation 5 from 4 started");
    let once = host.mint(2, &call_for(&host));
    assert!(shell.eval(&format!("answer 2 allow once={once}")).ok);

    let text = "kai-app 1\nid helper\nabi 1.0\nagent 1\nclass background\n\
        model tokens/day=50000 kv=1024 pool=64m\nactions pkg_remove\nmemory none\nnet none\n";
    let helper = kaiagent::Manifest::parse(text).unwrap();
    let badge = u64::from(shell.roster_mut().install(helper).unwrap().badge());
    let call = r#"{"name":"pkg_remove","arguments":{"name":"timer"}}"#;
    let wire = super::agentstep::step(&mut shell, badge, call);
    assert!(wire.contains("an agent may not remove apps"), "{wire}");
    let asked = |host: &FakeHost| host.pkg_sent.borrow().last().cloned().unwrap();
    assert!(!asked(&host).starts_with("app-remove"), "an agent's step");

    says("generation 6 from 5; withdrawn: timer as p-1");
    assert_eq!(
        shell.eval("remove timer"),
        ok("Removed timer: it is closed, and its source stays. undo brings it back.")
    );
    assert_eq!(asked(&host), "app-remove timer");
    // Not installed now, so it may be asked about again.
    let card = shell.eval("install it");
    assert!(card.to_wire().starts_with("menu "), "{card:?}");
    shell.eval("n");
    answers_switch_back(&host);
    assert_eq!(
        shell.eval("undo"),
        ok("Undone: packages back to generation 5")
    );
    assert_eq!(asked(&host), "switch-back 5 6");
    let again = shell.eval("install it");
    assert!(again.text.contains("is installed already"), "{again:?}");
}

/// An install leaves the artifact held, so after an undo or a remove the same
/// bytes go in again on a new card's Allow, and one that failed is tried again.
#[test]
fn an_app_taken_out_installs_again_from_the_same_bytes() {
    let (host, mut shell) = built();
    let call = call_for(&host);
    let install = |shell: &mut Shell, pkg: Result<&str, &str>| {
        let card = shell.eval("install it");
        let menu = termcore::menu::Menu::decode(&card.to_wire()).expect("a card");
        assert_eq!(menu.call(), call);
        assert!(menu.question().contains("using app/log, ui/view"));
        let pkg = pkg.map(String::from).map_err(String::from);
        host.pkg_answers.borrow_mut().push_back(pkg);
        let once = host.mint(menu.id, &call);
        let done = shell.eval(&format!("answer {} allow once={once}", menu.id));
        assert_eq!(
            host.pkg_sent.borrow().last().unwrap(),
            &format!("local timer /home/user/apps/timer.kai sha256 {ARTIFACT_SHA}")
        );
        done.ok
    };
    assert!(!install(&mut shell, Err("4 apps: remove one first")));
    assert!(install(
        &mut shell,
        Ok("timer 0.0.1 generation 5 from 4 started")
    ));
    answers_switch_back(&host);
    assert!(shell.eval("undo").ok);
    assert!(install(
        &mut shell,
        Ok("timer 0.0.1 generation 7 from 6 started")
    ));
    let removed = String::from("generation 8 from 7; withdrawn: timer as p-1");
    host.pkg_answers.borrow_mut().push_back(Ok(removed));
    assert!(shell.eval("remove timer").ok);
    assert!(install(
        &mut shell,
        Ok("timer 0.0.1 generation 9 from 8 started")
    ));
    assert_eq!(locals(&host), 4);
}

/// Only the last build is held: an earlier app of Kai's is built again, and
/// the line says so, not that this version installs no packages.
#[test]
fn an_app_built_before_the_last_one_is_to_be_built_again() {
    let (host, mut shell) = built();
    shell.app_built = None;
    for line in ["install timer", "install it"] {
        let reply = shell.eval(line);
        assert!(!reply.ok && reply.text.contains("ask Kai to"), "{reply:?}");
        assert!(!reply.text.contains("package"), "{reply:?}");
    }
    assert_eq!(locals(&host), 0);
}

fn answers_switch_back(host: &FakeHost) {
    host.pkg_answers
        .borrow_mut()
        .push_back(Ok(String::from("generation 6")));
}

#[test]
fn install_it_and_the_act_model_s_app_install_open_the_same_card() {
    let (host, mut shell) = built();
    let call = call_for(&host);
    let card = shell.eval("install it");
    assert_eq!(
        termcore::menu::Menu::decode(&card.to_wire())
            .unwrap()
            .call(),
        call
    );
    host.calls
        .borrow_mut()
        .push_back(Ok(llmproto::act::parse(INSTALL).unwrap()));
    // The model's call asks too, even for a line that names it plainly.
    let card = shell.eval("please install my timer app");
    let menu = termcore::menu::Menu::decode(&card.to_wire()).expect("a menu");
    assert_eq!(menu.call(), call);
    assert_eq!(locals(&host), 0);
}

#[test]
fn only_an_allow_whose_once_names_this_card_installs() {
    let (host, mut shell) = built();
    let call = call_for(&host);
    shell.eval("install timer");
    // A typed yes cannot answer a menu.
    let typed = shell.eval("y");
    assert!(typed.text.contains("not run"), "{typed:?}");
    shell.eval("install timer");
    // A ONCE minted for another card's id does not check.
    let wrong = host.mint(2, &call);
    let refused = shell.eval(&format!("answer 3 allow once={wrong}"));
    assert!(refused.text.contains("did not check"), "{refused:?}");
    shell.eval("install timer");
    let denied = shell.eval("answer 4 deny");
    assert!(denied.text.contains("not run"), "{denied:?}");
    assert_eq!(locals(&host), 0);
}

#[test]
fn an_edited_or_replaced_build_is_refused_with_why() {
    let (host, mut shell) = built();
    let call = call_for(&host);
    // Edited before the card: refused at once.
    host.app_sources.borrow_mut()[0].1 = String::from("/* mine */\n");
    let edited = shell.eval("install timer");
    assert!(
        !edited.ok
            && edited
                .text
                .contains("was changed since Kai built timer 0.0.1"),
        "{edited:?}"
    );
    // Edited while the card was up: the Allow installs nothing.
    host.app_sources.borrow_mut()[0].1 = kai_source();
    shell.eval("install timer");
    host.app_sources.borrow_mut()[0].1 = String::from("/* mine */\n");
    let once = host.mint(3, &call);
    let late = shell.eval(&format!("answer 3 allow once={once}"));
    assert!(
        !late.ok && late.text.contains("was changed since Kai built"),
        "{late:?}"
    );
    assert_eq!(locals(&host), 0);
    assert!(shell.eval("log actlog").text.contains("refused:"));
}

/// The `main.c` Kai wrote, as the build recorded it.
fn kai_source() -> String {
    llmproto::precheck::prepare_app(SOURCE).source
}

#[test]
fn install_of_a_name_kai_did_not_build_is_a_package_line() {
    let (host, mut shell) = built();
    let reply = shell.eval("install notes");
    assert!(!reply.text.starts_with("menu "), "{reply:?}");
    assert!(!reply.text.contains("Kai's app"), "{reply:?}");
    assert_eq!(locals(&host), 0);
    let fresh = FakeHost::new();
    let mut none = super::shell(&fresh);
    assert_eq!(
        none.eval("install it"),
        Reply::err(
            "Kai has built no app since the system started, so there is none to install: ask Kai to build it"
        )
    );
}

#[test]
fn show_code_shows_main_c_as_it_is_now() {
    let (host, mut shell) = built();
    let shown = shell.eval("show code");
    assert!(
        shown.ok
            && shown
                .text
                .starts_with("/home/user/apps/timer/main.c:\n#include"),
        "{shown:?}"
    );
    assert_eq!(shell.eval("show code timer"), shown);
    assert!(!shell.eval("show code clock").ok);
    assert_eq!(host.app_sources.borrow().len(), 1);
}

/// C on #626: the card names every import the artifact has, or how many and
/// the line that lists them; it never names fewer.
#[test]
fn the_card_names_every_import_or_how_many_and_show_uses_lists_them() {
    let three = ["app/log", "ui/view", "ui/input"];
    let (host, mut shell) = built_with(&three);
    let call = call_for(&host);
    let card = shell.eval("install timer");
    let menu = termcore::menu::Menu::decode(&card.to_wire()).expect("a menu");
    assert_eq!(
        menu.question(),
        format!("Install Kai's app, 9 KiB, using app/log, ui/view, ui/input, with {call}?")
    );
    let four = ["app/log", "ui/view", "ui/input", "app/events"];
    let (host, mut shell) = built_with(&four);
    let card = shell.eval("install timer");
    let menu = termcore::menu::Menu::decode(&card.to_wire()).expect("a menu");
    assert_eq!(
        menu.question(),
        format!(
            "Install 9 KiB using app/log,ui/view,ui/input,app/events: {}?",
            call_for(&host)
        )
    );
    let six = [
        "app/log",
        "ui/view",
        "ui/input",
        "app/events",
        "app/storage",
        "app/clock",
    ];
    let (host, mut shell) = built_with(&six);
    let card = shell.eval("install timer");
    let menu = termcore::menu::Menu::decode(&card.to_wire()).expect("a menu");
    assert_eq!(
        menu.question(),
        format!(
            "Install 9 KiB, uses 6 interfaces (show uses timer): {}?",
            call_for(&host)
        )
    );
    // Denied, then listed in full before the next card.
    shell.eval(&format!("answer {} deny", menu.id));
    let uses = shell.eval("show uses timer");
    assert_eq!(
        uses,
        ok("Kai's app timer 0.0.1 imports 6 interface(s):\n\
            kai:app/log@0.1.0\nkai:ui/view@0.1.0\nkai:ui/input@0.1.0\n\
            kai:app/events@0.1.0\nkai:app/storage@0.1.0\nkai:app/clock@0.1.0")
    );
    assert_eq!(shell.eval("show uses"), uses);
    assert!(!shell.eval("show uses clock").ok);
    assert_eq!(locals(&host), 0);
}

/// C on #626: when the host no longer holds the artifact the build wrote, what
/// it imports cannot be read, and the card is not asked.
#[test]
fn an_artifact_the_host_no_longer_holds_is_not_asked_about() {
    let (host, mut shell) = built();
    // The person's own `cc build` wrote one since.
    let clock = host.cc_artifact.borrow().clone();
    let write = |path: &str, artifact| host.written.borrow_mut().replace(path, (), artifact);
    write("/home/user/c/clock.kai", clock);
    let gone = shell.eval("install timer");
    assert!(
        !gone.ok && !gone.text.starts_with("menu ") && gone.text.contains("imports cannot be read"),
        "{gone:?}"
    );
    // Another build's artifact, written since, is not this one.
    let another = crate::ccbuild::Artifact {
        sha256: String::from("b6"),
        imports: Vec::new(),
    };
    write("/home/user/apps/timer.kai", another);
    let other = shell.eval("install timer");
    assert!(
        !other.ok && other.text.contains("imports cannot be read"),
        "{other:?}"
    );
    assert_eq!(locals(&host), 0);
}

/// The card's summary line shows the model's words escaped as the card shows
/// text and cut whole to the menu's limit, so it always shows (#1017's
/// follow-up list, item 1).
#[test]
fn the_summary_line_is_escaped_and_fits_the_menu() {
    use crate::appinstall::{MENU_TEXT, summary_line};
    assert_eq!(summary_line("  "), "");
    assert_eq!(
        summary_line("A t\u{456}mer\nthat rings."),
        "Kai says it: A t\\u{456}mer\\u{a}that rings."
    );
    let long = summary_line(&"\u{e9}".repeat(200));
    assert!(long.len() <= MENU_TEXT, "{}", long.len());
    assert!(long.ends_with("..."), "{long}");
    // Never an escape cut in half.
    assert!(long.trim_end_matches("...").ends_with('}'), "{long}");
    assert!(
        termcore::menu::Menu::new(1, "q", None, None, termcore::menu::Origin::Added)
            .and_then(|m| m.with_detail(&long))
            .is_ok()
    );
}
