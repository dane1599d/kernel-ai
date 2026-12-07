//! Start's Agents heading (P4d): agents come after the apps under their own
//! heading, are never pinned, and their rows send `install <name>` or,
//! installed, `remove <name>`.

use crate::catalog::tests::app;
use crate::catalog::{App, Pick as SheetPick, Sheet, Slot, Source};
use crate::chat::Chat;
use crate::geom::{Point, Rect};
use crate::paint_start::{agent_summary, click};
use crate::start::{Pick, Start, View};
use alloc::string::String;
use alloc::vec::Vec;
use deskgeom::start as geo;

const ENTER: u16 = 0x28;
const DOWN: u16 = 0x51;

fn agent(source: Source, name: &str, actions: usize) -> App {
    App {
        kind: "agent".into(),
        grants: alloc::vec![alloc::format!("actions:{actions}")],
        ..app(source, name, None, "Tidies the notes folder")
    }
}

/// `pkg`'s order: installed by name (an agent among them), then offers.
fn rows() -> Vec<App> {
    alloc::vec![
        agent(Source::Installed, "agentask", 1),
        app(Source::Installed, "files", None, "Files"),
        app(Source::Installed, "notes", None, "Notes"),
        agent(Source::Image, "tidy", 3),
        app(Source::Image, "weather", None, "Weather"),
    ]
}

/// Start at `area` big enough for every row All apps shows.
fn area() -> Rect {
    Rect::new(0, 0, 640, 2_000)
}

fn names(sheet: &Sheet) -> Vec<&str> {
    sheet.apps().iter().map(|a| a.name.as_str()).collect()
}

/// The agents follow the apps, the heading before the first, and Enter on
/// an installed agent asks to remove it, on an offered one to install it.
#[test]
fn agents_come_after_the_apps_under_their_heading() {
    let mut sheet = Sheet::new(rows());
    assert_eq!(
        names(&sheet),
        ["files", "notes", "weather", "agentask", "tidy"]
    );
    assert_eq!(
        sheet.slots(),
        [
            Slot::App(0),
            Slot::App(1),
            Slot::App(2),
            Slot::Agents,
            Slot::App(3),
            Slot::App(4),
        ]
    );
    assert_eq!(sheet.slot_of(2), 2);
    assert_eq!(sheet.slot_of(3), 4);
    for _ in 0..3 {
        sheet.key(DOWN);
    }
    assert_eq!(
        sheet.key(ENTER).1,
        Some(SheetPick::Remove("agentask".into()))
    );
    sheet.key(DOWN);
    assert_eq!(sheet.key(ENTER).1, Some(SheetPick::Install("tidy".into())));
    // With no agent, no heading.
    let apps = Sheet::new(rows().into_iter().filter(|a| !a.is_agent()).collect());
    assert!(!apps.slots().contains(&Slot::Agents));
}

/// An installed agent is never pinned, and never search's default: its name
/// then Enter asks Kai, never for a remove (r265). Chosen with an arrow, its
/// row asks for `remove <name>`, which the shell asks about on the card.
#[test]
fn an_agent_is_never_pinned_nor_searchs_default() {
    let mut start = Start::new(rows(), false);
    let pinned: Vec<&str> = start
        .pinned()
        .iter()
        .map(|&i| start.apps()[i].name.as_str())
        .collect();
    assert_eq!(pinned, ["files", "notes"]);
    start.set_text("agentask");
    assert_eq!(start.view(), View::Search);
    assert_eq!(start.selected(), 0, "Ask Kai, not the agent");
    assert_eq!(start.key(ENTER, true).1, Some(Pick::Ask("agentask".into())));
    start.key(DOWN, true);
    assert_eq!(
        start.key(ENTER, true).1,
        Some(Pick::Remove("agentask".into()))
    );
    // An offered agent may be the default: its install asks on its card.
    start.set_text("tidy");
    assert_eq!(start.selected(), 1);
}

/// All apps keeps the selected row in view past the heading, a click on the
/// heading asks for nothing, and one on an agent's row removes it.
#[test]
fn the_heading_takes_a_rows_place_and_picks_nothing() {
    let mut many: Vec<App> = (0..8)
        .map(|n| app(Source::Installed, &alloc::format!("app{n}"), None, ""))
        .collect();
    many.push(agent(Source::Installed, "agentask", 1));
    let mut start = Start::new(many, true);
    let shown = geo::all_rows(area());
    assert_eq!(shown, 9, "eight apps, the heading and the agent are ten");
    for _ in 0..8 {
        start.key(DOWN, true);
    }
    let chat = Chat::default();
    let last = geo::all_row(area(), shown - 1);
    let at = Point {
        x: last.x + 20,
        y: last.y + 10,
    };
    assert_eq!(
        click(&mut start, area(), at, &chat).1,
        Some(Pick::Remove("agentask".into())),
        "the selected agent is in view, in the last row"
    );
    let heading = geo::all_row(area(), shown - 2);
    let at = Point {
        x: heading.x + 20,
        y: heading.y + 10,
    };
    assert_eq!(click(&mut start, area(), at, &chat).1, None);
}

/// An agent's row says how many actions it may ask for, in plain words,
/// then its summary as data; an app's row has no such line.
#[test]
fn an_agents_row_says_its_actions() {
    let one = agent(Source::Image, "agentask", 1);
    assert_eq!(
        agent_summary(&one).as_deref(),
        Some("1 action \u{b7} Tidies the notes folder")
    );
    let three = agent(Source::Image, "tidy", 3);
    assert!(agent_summary(&three).unwrap().starts_with("3 actions"));
    let mut odd = one.clone();
    odd.grants = alloc::vec![String::from("storage")];
    assert!(
        agent_summary(&odd)
            .unwrap()
            .starts_with("its actions unknown")
    );
    assert_eq!(agent_summary(&app(Source::Image, "notes", None, "")), None);
}
