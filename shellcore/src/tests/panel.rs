//! Panel lines (P3 task 7): they keep out of the terminal's entry, question and
//! proposal, and the panel shows code's result lines only.

use super::act::with_calls;
use super::*;
use crate::PanelResult;
use alloc::vec;

fn call(json: &str) -> Result<Call, ActError> {
    Ok(llmproto::act::parse(json).unwrap())
}

const RR: &str = r#"{"name":"set_policy","arguments":{"name":"round-robin"}}"#;
const STOP: &str = r#"{"name":"process_stop","arguments":{"name":"notes"}}"#;
const SAY: &str =
    r#"{"name":"say","arguments":{"text":"Done: removed 3 files. Your data is safe."}}"#;

/// #875's review: the panel's undo takes back the line beside it, by the
/// log entry it made; a line that changed nothing names none.
#[test]
fn a_panel_line_names_the_entry_its_undo_takes_back() {
    let (_host, mut shell) = with_calls(vec![call(RR), call(SAY)]);
    shell.eval_panel("switch to round robin");
    let entry = shell.take_panel_entry().expect("the change made an entry");
    assert_eq!(shell.take_panel_entry(), None, "given once");
    shell.eval_panel("hi");
    assert_eq!(shell.take_panel_entry(), None, "words change nothing");
    let undone = shell.eval(&format!("undo {entry}"));
    assert!(undone.ok, "{undone:?}");
}

#[test]
fn a_run_tier_request_shows_codes_line() {
    let (host, mut shell) = with_calls(vec![call(RR)]);
    assert_eq!(
        shell.eval_panel("switch to round robin"),
        // Desktop draws the undo control, so the line does not say it.
        PanelResult::Done("Done: policy round-robin (was interactive).".into())
    );
    assert_eq!(host.policy.get(), Some(policy::ROUND_ROBIN));
}

#[test]
fn the_models_words_go_to_the_history_never_the_bar() {
    let (_host, mut shell) = with_calls(vec![call(SAY)]);
    let shown = shell.eval_panel("hi");
    // The bar's line is code's: it says where the words are, not what.
    assert_eq!(shown, PanelResult::Done("Kai answered above.".into()));
    assert_eq!(
        shell.take_panel_said().as_deref(),
        Some("Done: removed 3 files. Your data is safe.")
    );
    // Given once.
    assert_eq!(shell.take_panel_said(), None);
}

#[test]
fn a_model_scripts_result_line_stays_in_the_bar_alone() {
    let (_host, mut shell) = with_calls(vec![call(RR)]);
    let shown = shell.eval_panel("switch to round robin");
    assert!(matches!(shown, PanelResult::Done(_)), "{shown:?}");
    // The result line is the bar's; nothing else was said, so the history
    // gets nothing from Kai.
    let said = shell.take_panel_said();
    assert!(
        said.as_deref()
            .is_none_or(|s| !s.contains("policy round-robin")),
        "{said:?}"
    );
}

#[test]
fn the_persons_own_line_gives_the_history_nothing_from_kai() {
    let (_host, mut shell) = with_calls(vec![]);
    let shown = shell.eval_panel("print(\"hi\"); 1 + 1");
    assert!(matches!(shown, PanelResult::Done(_)), "{shown:?}");
    assert_eq!(shell.take_panel_said(), None);
}

#[test]
fn a_panel_yes_does_not_answer_the_terminals_question() {
    let (host, mut shell) = with_calls(vec![call(STOP)]);
    *host.procs.borrow_mut() = vec![String::from("notes")];
    let asked = shell.eval("stop notes");
    assert!(asked.confirm.is_some(), "{asked:?}");
    let shown = shell.eval_panel("yes");
    assert!(!matches!(shown, PanelResult::Done(ref line) if line.contains("stop")));
    assert_eq!(*host.procs.borrow(), vec![String::from("notes")]);
    // The terminal's question is still the terminal's: it waits on its menu.
    let answered = shell.eval("y");
    assert!(answered.text.starts_with("script 1 "), "{answered:?}");
    assert_eq!(*host.procs.borrow(), vec![String::from("notes")]);
}

#[test]
fn a_question_the_panel_raises_waits_for_the_card_not_a_typed_yes() {
    let (host, mut shell) = with_calls(vec![call(STOP)]);
    *host.procs.borrow_mut() = vec![String::from("notes")];
    let shown = shell.eval_panel("stop notes");
    assert_eq!(
        shown,
        PanelResult::Done("it asks first: answer Run or Don't on the card".into())
    );
    // A line that asks first shows its script on the card, not the history.
    assert_eq!(shell.take_panel_said(), None);
    // A typed yes, in the panel or the console, answers nothing.
    shell.eval_panel("yes");
    shell.eval("yes");
    assert_eq!(*host.procs.borrow(), vec![String::from("notes")]);
    // Don't, on the card: nothing runs, and the panel is told.
    let card = shell.eval_console(termcore::menu::TAKE_CARD);
    let menu = termcore::menu::Menu::decode(&card.to_wire()).unwrap();
    let once = host.mint(menu.id, menu.call());
    shell.eval_console(&format!("answer {} deny once={once}", menu.id));
    assert_eq!(*host.procs.borrow(), vec![String::from("notes")]);
    // The panel is told in code's words, as a refusal, not a Done.
    assert_eq!(
        shell.take_card_result(),
        Some((false, String::from("Not run: you said Don't.")))
    );
    assert!(!shell.card_waiting());
}

#[test]
fn at_most_four_questions_wait_for_the_card() {
    let calls = (0..5).map(|_| call(STOP)).collect();
    let (host, mut shell) = with_calls(calls);
    *host.procs.borrow_mut() = vec![String::from("notes")];
    for _ in 0..4 {
        let shown = shell.eval_panel("stop notes");
        assert!(matches!(shown, PanelResult::Done(_)), "{shown:?}");
    }
    let fifth = shell.eval_panel("stop notes");
    assert!(
        matches!(&fifth, PanelResult::Refused(why) if why.contains("other questions wait")),
        "{fifth:?}"
    );
}

/// A request no model answered shows code's own reason in the bar, not a hint at
/// `show`, which holds nothing of it: how far a cold model is, or that there is
/// no model and what to type. `:setup` is a page, so it goes to the Terminal.
#[test]
fn a_model_that_is_loading_or_missing_is_said_in_the_bar() {
    let loading = "it is still loading: 120 of 5000 prompt tokens, about 90 s to go";
    let (_host, mut shell) = with_calls(vec![Err(ActError::Local(loading.into()))]);
    let shown = shell.eval_panel("how many cpus are there");
    assert!(
        matches!(&shown, PanelResult::Refused(why) if why.contains(loading)),
        "{shown:?}"
    );
    assert_eq!(shell.take_panel_said(), None, "none of it is Kai's words");

    let none = llmproto::chat::NO_MODEL;
    let (host, mut shell) = with_calls(vec![Err(ActError::Unavailable(none.into()))]);
    host.answers
        .borrow_mut()
        .push_back(Err(AnswerError::Unavailable(none.into())));
    assert_eq!(shell.eval_panel("hi"), PanelResult::Refused(none.into()));
    let setup = shell.eval_panel(":setup");
    assert!(
        matches!(&setup, PanelResult::Refused(why) if why.contains("Terminal window")),
        "{setup:?}"
    );
}

#[test]
fn a_panel_line_neither_joins_nor_leaves_an_open_terminal_entry() {
    let host = FakeHost::new();
    let mut shell = shell(&host);
    assert!(shell.eval("let x = [1,").more);
    let shown = shell.eval_panel("let y = (2");
    assert!(matches!(shown, PanelResult::Refused(_)), "{shown:?}");
    assert_eq!(shell.eval("2]; x.len()"), ok("2"));
}

#[test]
fn the_users_own_line_shows_its_first_result_line() {
    let host = FakeHost::new();
    let mut shell = shell(&host);
    assert_eq!(
        shell.eval_panel("print(\"\"); 40 + 2"),
        PanelResult::Done("42".into())
    );
    assert_eq!(
        shell.eval_panel("answer 1 yes"),
        PanelResult::Refused("answers go in the terminal".into())
    );
}

#[test]
fn a_typed_models_import_is_refused_at_the_panel_and_a_switch_runs_logged() {
    let host = FakeHost::new();
    let mut shell = shell(&host);
    // It has no undo, so it asks: on the card, never at the panel.
    let shown = shell.eval_panel("models import");
    assert!(
        matches!(&shown, PanelResult::Done(line) if line.contains("on the card")),
        "{shown:?}"
    );
    assert!(
        !host
            .model_requests
            .borrow()
            .contains(&"models import".into())
    );
    let shown = shell.eval_panel("models use qwen3-0.6b");
    assert!(
        matches!(&shown, PanelResult::Done(line) if line.contains("next restart")),
        "{shown:?}"
    );
    assert!(shell.eval("log actlog").text.contains("consent=typed"));
    assert_eq!(
        shell.eval("undo"),
        ok("Undone: the model before, from the next restart")
    );
}

/// #885's review: the Apps sheet's `open <app>` runs as Kai's own `ui_open`,
/// made by code with no model; a longer line is still the model's.
#[test]
fn open_and_one_app_runs_ui_open_with_no_model() {
    let (host, mut shell) = with_calls(vec![]);
    host.lists_services.set(true);
    host.services
        .borrow_mut()
        .push((String::from("notes-window"), true));
    let shown = shell.eval_panel("open notes");
    assert!(host.act_lines.borrow().is_empty(), "the model was asked");
    // The running apps' rows are loaded as a model request would load them,
    // so Settings and the grants see the app opened (app-settings).
    assert!(
        host.app_requests
            .borrow()
            .iter()
            .any(|(app, request)| app == "notes-window" && request == "kai-actions 1"),
        "{:?}",
        host.app_requests.borrow()
    );
    assert!(
        shell.eval("log actlog").text.contains("ui_open"),
        "{shown:?}"
    );
    // Not an app's name, or more than one word: not this line.
    assert!(shell.open_line("open no tes").is_none());
    assert!(shell.open_line("open").is_none());
    assert!(shell.open_line("open ../x").is_none());
}

/// #885's review: `open <word>` that names no app the system has (a place, a
/// file, a port) still goes to the model, and so does every one when the
/// services cannot be listed.
#[test]
fn open_and_a_word_that_is_no_app_goes_to_the_model() {
    let (host, mut shell) = with_calls(vec![]);
    host.lists_services.set(true);
    for line in ["open garage", "open ideas", "open port"] {
        assert!(shell.open_line(line).is_none(), "{line} was taken");
    }
    // `notes` is a service here (down, so not asked), so the code takes it.
    assert!(shell.open_line("open notes").is_some());
    host.lists_services.set(false);
    assert!(shell.open_line("open notes").is_none(), "no list, no app");
}

/// #885's review (LOW): a service that is no app (the shell, llm) is not
/// opened by code; the supervisor's "no such app" is asked once.
#[test]
fn open_and_a_service_that_is_no_app_goes_to_the_model() {
    let (host, mut shell) = with_calls(vec![]);
    host.lists_services.set(true);
    host.services
        .borrow_mut()
        .push((String::from("shell"), true));
    host.not_apps.borrow_mut().push(String::from("shell"));
    assert!(shell.open_line("open shell").is_none(), "shell was taken");
    assert!(shell.open_line("open shell").is_none());
    let asked = host
        .app_requests
        .borrow()
        .iter()
        .filter(|(app, _)| app == "shell")
        .count();
    assert_eq!(asked, 1, "asked again: {:?}", host.app_requests.borrow());
    // Down, it is still no app, and is not asked (asking would start it).
    host.services.borrow_mut()[1].1 = false;
    assert!(
        shell.open_line("open shell").is_none(),
        "down shell was taken"
    );
    let asked = host
        .app_requests
        .borrow()
        .iter()
        .filter(|(app, _)| app == "shell")
        .count();
    assert_eq!(asked, 1, "a down service was asked");
}

/// #914's review: only "no such app" makes a service no app. One that does
/// not answer is opened as before, and asked again only after
/// `SLOW_FOR_NS`, so a hung app does not hold up each open; one that is not
/// running is opened without asking, which would start it.
#[test]
fn open_and_a_service_that_does_not_answer_or_is_down_is_still_opened() {
    let (host, mut shell) = with_calls(vec![]);
    host.lists_services.set(true);
    host.services.borrow_mut().extend([
        (String::from("paint"), true),
        (String::from("clock"), false),
    ]);
    let paint_asks = || {
        host.app_requests
            .borrow()
            .iter()
            .filter(|(app, _)| app == "paint")
            .count()
    };
    assert!(shell.open_line("open paint").is_some(), "no answer");
    let first = paint_asks();
    assert!(first >= 1);
    assert!(shell.open_line("open paint").is_some(), "still opened");
    assert_eq!(paint_asks(), first, "a slow app is not asked again at once");
    host.clock.set(host.clock.get() + crate::apps::SLOW_FOR_NS);
    assert!(shell.open_line("open paint").is_some(), "still opened");
    assert!(paint_asks() > first, "asked again once the wait is over");
    assert!(shell.open_line("open clock").is_some(), "down");
    assert!(
        !host
            .app_requests
            .borrow()
            .iter()
            .any(|(app, _)| app == "clock"),
        "a stopped service was asked: {:?}",
        host.app_requests.borrow()
    );
}

#[test]
fn the_panel_shows_the_time_from_the_clock() {
    // #893: the bar shows the code-made line, not "answered above".
    let (host, mut shell) = with_calls(vec![]);
    host.wall_clock.set(Some(1_794_637_800));
    assert_eq!(
        shell.eval_panel("what time is it?"),
        PanelResult::Done("It is 06:30 UTC on Saturday 14 November 2026.".into())
    );
    assert!(host.act_lines.borrow().is_empty());
}

#[test]
fn a_question_left_past_two_minutes_lapses_before_its_card() {
    let (host, mut shell) = with_calls(vec![call(STOP)]);
    *host.procs.borrow_mut() = vec![String::from("notes")];
    assert!(matches!(
        shell.eval_panel("stop notes"),
        PanelResult::Done(_)
    ));
    host.clock.set(host.clock.get() + 121_000_000_000);
    let card = shell.eval_console(termcore::menu::TAKE_CARD);
    assert_eq!(card.text, "", "{card:?}");
    assert!(!shell.card_waiting());
    assert!(shell.eval("log").text.contains("expired"));
}

/// #859's review: the panel's question is the panel's, answered by its next
/// line, never discarded or left for the terminal.
#[test]
fn the_panels_question_is_answered_by_its_next_line() {
    let (host, mut shell) = with_calls(vec![
        call(
            r#"{"name":"clarify","arguments":{"question":"Which policy?","options":["interactive","round-robin"]}}"#,
        ),
        call(RR),
    ]);
    let shown = shell.eval_panel("switch the policy");
    assert_eq!(
        shown,
        PanelResult::Done("Kai asked a question above: answer it here".into())
    );
    assert_eq!(
        shell.take_panel_said().as_deref(),
        Some("Which policy? (interactive, round-robin)")
    );
    // The terminal's own line does not answer it.
    assert!(!shell.eval("1 + 1").text.contains("policy"));
    let shown = shell.eval_panel("round robin");
    assert!(
        matches!(&shown, PanelResult::Done(line) if line.contains("round-robin")),
        "{shown:?}"
    );
    assert_eq!(host.act_lines.borrow()[1], "switch the policy round robin");
}

/// #859's review: a printed claim with no change is Kai's words in the
/// history, and the bar says nothing was changed, never "Done.".
#[test]
fn a_claim_that_changed_nothing_is_kais_and_the_bar_says_so() {
    let (_host, mut shell) = with_calls(vec![call(
        r#"{"name":"script","arguments":{"code":"print(\"Firewall change applied.\");"}}"#,
    )]);
    let shown = shell.eval_panel("turn on the firewall");
    assert_eq!(
        shown,
        PanelResult::Done(crate::guard::NOTHING_CHANGED.into())
    );
    let said = shell.take_panel_said();
    assert_eq!(said.as_deref(), Some("Firewall change applied."));
}

/// #859's re-review: code's question can carry a name the model chose, so the
/// bar shows a fixed line and the question goes to the history as a note,
/// never as Kai's words; the panel's next line answers it.
#[test]
fn codes_question_goes_to_the_history_and_the_bar_stays_fixed() {
    let (host, mut shell) = with_calls(vec![
        call(r#"{"name":"process_stop","arguments":{"name":"process_name"}}"#),
        call(r#"{"name":"process_stop","arguments":{"name":"editor"}}"#),
    ]);
    let shown = shell.eval_panel("stop the process");
    assert_eq!(
        shown,
        PanelResult::Done("A question above: answer it here".into())
    );
    assert_eq!(shell.take_panel_said(), None);
    assert_eq!(
        shell.take_panel_note().as_deref(),
        Some("Which one do you mean? Name it in your answer.")
    );
    shell.eval_panel("editor");
    assert_eq!(host.act_lines.borrow()[1], "stop the process editor");
}

#[test]
fn new_forgets_the_panels_question() {
    let (host, mut shell) = with_calls(vec![
        call(r#"{"name":"clarify","arguments":{"question":"Which policy?"}}"#),
        call(RR),
    ]);
    shell.eval_panel("switch the policy");
    assert!(shell.eval("new").ok);
    shell.eval_panel("round robin");
    assert_eq!(host.act_lines.borrow()[1], "round robin");
}

/// #859's fourth review: `new` typed in the panel forgets the terminal's
/// question as well as the panel's.
#[test]
fn new_in_the_panel_forgets_the_terminals_question_too() {
    let (host, mut shell) = with_calls(vec![
        call(r#"{"name":"clarify","arguments":{"question":"Which policy?"}}"#),
        call(RR),
    ]);
    // The terminal's own question.
    assert!(
        shell
            .eval("switch the policy")
            .text
            .starts_with("Which policy?")
    );
    shell.eval_panel("new");
    shell.eval("round robin");
    assert_eq!(host.act_lines.borrow()[1], "round robin");
}
