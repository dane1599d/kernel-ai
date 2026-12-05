//! r265 on P4d-2: an agent's remove from the panel (Start's row, the pane)
//! asks on the card, and runs only on its Allow; a Deny leaves it running.

use super::agentinstall::requests;
use super::agentremove::installed;
use super::*;
use termcore::menu::{Menu, TAKE_CARD};

const REMOVE: &str = "remove notes-agent";
const QUESTION: &str =
    "pkg_remove(\"notes-agent\")? It stops, and what it was allowed goes with it.";

/// The card the panel's line waits on, as the terminal takes it.
fn card(shell: &mut Shell) -> Menu {
    let panel = shell.eval_panel(REMOVE);
    assert_eq!(
        panel,
        crate::PanelResult::Done(String::from(crate::deskask::ON_CARD))
    );
    let card = shell.eval_console(TAKE_CARD);
    Menu::decode(&card.to_wire()).expect("the remove's card")
}

fn removes_asked(host: &FakeHost) -> usize {
    requests(host)
        .iter()
        .filter(|r| r.contains("agent-remove"))
        .count()
}

/// One line from the panel removes nothing: it asks, and the Allow removes.
#[test]
fn a_remove_from_the_panel_asks_and_its_allow_removes() {
    let (host, mut shell) = installed();
    let menu = card(&mut shell);
    assert_eq!(menu.question(), QUESTION);
    assert_eq!(menu.selected(), termcore::menu::Answer::Deny);
    assert!(shell.roster_mut().by_name("notes-agent").is_some());
    assert_eq!(removes_asked(&host), 0);
    let once = host.mint(menu.id, menu.call());
    let ran = shell.eval_console(&format!("answer {} allow once={once}", menu.id));
    assert!(ran.ok, "{ran:?}");
    assert!(shell.roster_mut().by_name("notes-agent").is_none());
    assert_eq!(removes_asked(&host), 1);
}

/// Its Deny leaves the agent where it was.
#[test]
fn a_denied_remove_keeps_the_agent() {
    let (host, mut shell) = installed();
    let menu = card(&mut shell);
    let denied = shell.eval_console(&format!("answer {} deny", menu.id));
    assert!(!denied.text.contains("Removed"), "{denied:?}");
    assert!(shell.roster_mut().by_name("notes-agent").is_some());
    assert_eq!(removes_asked(&host), 0);
}

/// An Allow for an agent no longer on the roster at the badge asked about,
/// though its name is back as another, removes nothing.
#[test]
fn an_allow_after_the_agent_changed_removes_nothing() {
    let (host, mut shell) = installed();
    let menu = card(&mut shell);
    let agent = shell.roster_mut().by_name("notes-agent").unwrap().id();
    shell.retire_agent(agent).unwrap();
    // The same name again, as a new badge: not the agent the card asked about.
    let again = shell
        .install_agent(super::agentstep::manifest(), super::agentinstall::SHA)
        .unwrap();
    assert_ne!(again.badge(), agent.badge());
    let once = host.mint(menu.id, menu.call());
    let late = shell.eval_console(&format!("answer {} allow once={once}", menu.id));
    assert!(
        !late.ok
            && late
                .text
                .contains("no longer installed as the agent you were asked about"),
        "{late:?}"
    );
    assert_eq!(removes_asked(&host), 0);
    assert!(shell.roster_mut().by_name("notes-agent").is_some());
}

/// Removed another way while its card is up (typed at the console), the
/// agent's later Allow runs nothing, and says so plainly.
#[test]
fn an_allow_after_a_typed_remove_runs_nothing_and_says_so() {
    let (host, mut shell) = installed();
    let menu = card(&mut shell);
    let typed = shell.eval(REMOVE);
    assert!(typed.ok, "typed at the console, it runs: {typed:?}");
    assert_eq!(removes_asked(&host), 1);
    let once = host.mint(menu.id, menu.call());
    let late = shell.eval_console(&format!("answer {} allow once={once}", menu.id));
    assert_eq!(late, super::ok(crate::agentconsent::RETIRED));
    assert_eq!(removes_asked(&host), 1, "the typed remove's alone");
}
