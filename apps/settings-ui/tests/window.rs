//! The Settings window on the host, through a real `uikit::Window`: every
//! page's tree is one `uikit` takes, switching pages sends only what changed,
//! and each control gives the model's intent.

use comp_settings::access;
use comp_settings::files::Apps;
use comp_settings::{About, Intent, NetLine, Page, RuleLine, RuleRef, Settings};
use comp_settings_ui::{
    APP_LIST, Change, END, Entry, KEEP, LEGIBLE, NET_REVOKE, PROFILES, REMOVE, RESTORE, REVOKE,
    SIZE, START, TABS, THEME, View, WINDOW_ON, ZONE, build, clock, diff, on_ui, zone_label,
};
use comp_ui_bind::Shown;
use uihost::Host;
use uikit::a11y::Action;
use uikit::layout::FixedAdvance;
use uikit::widget::{UiEvent, Value, Widget};
use uikit::window::Window;

#[path = "../../../testkit/uihost.rs"]
mod uihost;

const GRANTS: &str = "notes\tnotes_add\tallowed\nbrowser\tnet_fetch\tallowed\n";

fn settings() -> Settings {
    let mut apps = Apps::default();
    apps.set("notes", true);
    Settings {
        access: access::parse(GRANTS).unwrap(),
        rules: vec![
            RuleLine {
                id: RuleRef::Rule(3),
                text: "Always stop build-3 when asked".into(),
            },
            RuleLine {
                id: RuleRef::Instruction(2),
                text: "When a build finishes, tell me".into(),
            },
        ],
        profiles: vec!["normal".into(), "focus".into()],
        profile: Some("normal".into()),
        nappable: vec!["files".into(), "notes".into()],
        apps,
        about: About {
            version: "0.1.0-dev".into(),
            commit: "abc".into(),
            licence: "MPL-2.0".into(),
            source: "https://github.com/dane1599d/kernel-ai".into(),
            notices: "54 crates; see NOTICES.txt".into(),
        },
        memories: vec![
            comp_settings::MemoryLine {
                id: 2,
                text: "My sister is Ana".into(),
            },
            comp_settings::MemoryLine {
                id: 1,
                text: "I use metric units".into(),
            },
        ],
        ..Settings::default()
    }
}

/// Puts a whole tree into a fresh window, as the component's first draw does,
/// and returns the names the window's accessibility tree gives.
fn names(tree: &[Entry]) -> Vec<String> {
    let mut w = Window::new("Settings", SIZE.0, SIZE.1);
    for e in tree {
        w.put(e.id, e.parent, e.layout, e.widget.clone())
            .unwrap_or_else(|err| panic!("{err:?} putting {e:?}"));
    }
    w.commit(&FixedAdvance)
        .a11y
        .into_iter()
        .map(|n| n.name)
        .collect()
}

#[test]
fn every_page_is_a_tree_uikit_takes() {
    let s = settings();
    for page in 0..Page::ALL.len() {
        for app in [None, Some("notes"), Some("browser"), Some("gone")] {
            let mut view = View::page(page);
            view.app = app.map(String::from);
            let tree = build(&s, &mut view);
            let shown = names(&tree);
            assert!(
                shown.iter().any(|n| n == Page::ALL[page].title()),
                "{shown:?}"
            );
        }
    }
    let at = Page::ALL.iter().position(|p| *p == Page::About).unwrap();
    let about = names(&build(&s, &mut View::page(at)));
    assert!(about.iter().any(|n| n == "Licence: MPL-2.0"), "{about:?}");
}

#[test]
fn switching_pages_sends_only_what_changed() {
    let s = settings();
    let mut view = View::default();
    let first = build(&s, &mut view);
    let (redraw, intent) = on_ui(&s, &mut view, &UiEvent::Changed(TABS, Value::Index(3)));
    assert!(redraw && intent.is_none());
    let second = build(&s, &mut view);
    let changes = diff(&first, &second);
    // The tabs and the page's own nodes change; the column stays.
    assert!(
        !changes
            .iter()
            .any(|c| matches!(c, Change::Put(e) if e.id == comp_settings_ui::COLUMN))
    );
    assert!(
        changes
            .iter()
            .any(|c| matches!(c, Change::Put(e) if e.id == KEEP))
    );
    // Applying the changes to the first tree gives the second.
    let mut w = Window::new("Settings", SIZE.0, SIZE.1);
    for e in &first {
        w.put(e.id, e.parent, e.layout, e.widget.clone()).unwrap();
    }
    for c in changes {
        match c {
            Change::Put(e) => w.put(e.id, e.parent, e.layout, e.widget).unwrap(),
            Change::Remove(id) => w.remove(id).unwrap(),
        }
    }
    let applied: Vec<String> = w
        .commit(&FixedAdvance)
        .a11y
        .into_iter()
        .map(|n| n.name)
        .collect();
    assert_eq!(applied, names(&second));
}

#[test]
fn appearance_controls_give_appearance_set() {
    let s = settings();
    let mut view = View::default();
    let (_, intent) = on_ui(&s, &mut view, &UiEvent::Pressed(THEME));
    assert!(matches!(intent, Some(Intent::Appearance(ref a)) if a.theme == look::THEMES[1].name));
    let (_, intent) = on_ui(&s, &mut view, &UiEvent::Changed(LEGIBLE, Value::On(true)));
    assert!(matches!(intent, Some(Intent::Appearance(ref a)) if a.legible));
    let (_, intent) = on_ui(&s, &mut view, &UiEvent::Changed(LEGIBLE, Value::On(false)));
    assert_eq!(intent, None);
}

/// The time zone's menu offers UTC-12 to UTC+14 in whole hours, names the
/// zone set, and a choice gives the appearance with that zone; the zone set
/// already, or past the last item, gives nothing.
#[test]
fn the_time_zone_menu_gives_the_zone_chosen() {
    let mut s = settings();
    s.appearance.time_zone_min = 330;
    let tree = build(&s, &mut View::default());
    let zone = tree.iter().find(|e| e.id == ZONE).expect("the zone's row");
    let Widget::Menu { label, items } = &zone.widget else {
        panic!("{:?}", zone.widget);
    };
    assert_eq!(label, "Time zone: UTC+5:30");
    assert_eq!(items.len(), 27);
    assert_eq!((items[0].as_str(), items[12].as_str()), ("UTC-12", "UTC"));
    assert_eq!(items[26], "UTC+14");
    let mut view = View::default();
    let (_, intent) = on_ui(&s, &mut view, &UiEvent::Changed(ZONE, Value::Index(14)));
    assert!(
        matches!(intent, Some(Intent::Appearance(ref a)) if a.time_zone_min == 120),
        "{intent:?}"
    );
    assert_eq!(
        on_ui(&s, &mut view, &UiEvent::Changed(ZONE, Value::Index(27))).1,
        None
    );
    s.appearance.time_zone_min = 120;
    assert_eq!(
        on_ui(&s, &mut view, &UiEvent::Changed(ZONE, Value::Index(14))).1,
        None
    );
    assert_eq!(zone_label(-570), "UTC-9:30");
}

/// Which app the list highlights, if any.
fn highlighted(tree: &[Entry]) -> Option<u32> {
    tree.iter().find_map(|e| match e.widget {
        Widget::ItemList { selected, .. } if e.id == APP_LIST => Some(selected),
        _ => None,
    })?
}

#[test]
fn revoke_needs_a_drawn_app_and_names_its_row() {
    let s = settings();
    let mut view = View::page(1);
    // Before the page is drawn nothing is shown, so a press names nothing.
    assert_eq!(on_ui(&s, &mut view, &UiEvent::Pressed(REVOKE)).1, None);
    // Drawn, it shows the first app (browser, by name) and that app's rows.
    build(&s, &mut view);
    assert_eq!(view.app.as_deref(), Some("browser"));
    assert_eq!(
        on_ui(&s, &mut view, &UiEvent::Pressed(REVOKE)).1,
        Some(Intent::Revoke {
            app: "browser".into(),
            row: "net_fetch".into()
        })
    );
    // A choice moves to another app and its rows.
    on_ui(&s, &mut view, &UiEvent::Changed(APP_LIST, Value::Index(1)));
    assert_eq!(view.app.as_deref(), Some("notes"));
    build(&s, &mut view);
    assert_eq!(
        on_ui(&s, &mut view, &UiEvent::Pressed(REVOKE)).1,
        Some(Intent::Revoke {
            app: "notes".into(),
            row: "notes_add".into()
        })
    );
    assert_eq!(on_ui(&s, &mut view, &UiEvent::Pressed(REVOKE + 1)).1, None);
    // A row that is allowed has no Restore to press.
    assert_eq!(on_ui(&s, &mut view, &UiEvent::Pressed(RESTORE)).1, None);
    on_ui(&s, &mut view, &UiEvent::Changed(APP_LIST, Value::Index(9)));
    assert_eq!(view.app, None);
}

#[test]
fn the_first_app_is_chosen_and_highlighted_until_another_is() {
    let s = settings();
    let mut view = View::page(1);
    let tree = build(&s, &mut view);
    assert_eq!(view.app.as_deref(), Some("browser"));
    assert_eq!(highlighted(&tree), Some(0));
    assert!(names(&tree).iter().any(|n| n == "net_fetch: allowed"));
    // An app chosen earlier stays chosen across draws.
    on_ui(&s, &mut view, &UiEvent::Changed(APP_LIST, Value::Index(1)));
    let tree = build(&s, &mut view);
    assert_eq!(view.app.as_deref(), Some("notes"));
    assert_eq!(highlighted(&tree), Some(1));
    // One that has gone from the list falls back to the first.
    view.app = Some("gone".into());
    let tree = build(&s, &mut view);
    assert_eq!(view.app.as_deref(), Some("browser"));
    assert_eq!(highlighted(&tree), Some(0));
}

#[test]
fn no_apps_means_the_plain_line_and_no_chosen_app() {
    let s = Settings::default();
    let mut view = View::page(1);
    view.app = Some("notes".into());
    let tree = build(&s, &mut view);
    assert_eq!(view.app, None);
    assert_eq!(highlighted(&tree), None);
    assert!(
        names(&tree)
            .iter()
            .any(|n| n == "No app has anything to allow or withhold.")
    );
}

const MORE_GRANTS: &str = "notes\tnotes_add\tallowed\n\
browser\tnet_fetch\tallowed\n\
notes\tfs_write\tallowed\n";

fn pick(s: &Settings, view: &mut View, app: &str) {
    let at = s.access.iter().position(|a| a.app == app).unwrap();
    on_ui(
        s,
        view,
        &UiEvent::Changed(APP_LIST, Value::Index(at as u32)),
    );
    assert_eq!(view.app.as_deref(), Some(app));
    build(s, view);
}

fn press(s: &Settings, view: &mut View, id: u32) -> Option<Intent> {
    on_ui(s, view, &UiEvent::Pressed(id)).1
}

/// A press that comes again after its row changed (a double-click, a repeated
/// Enter, the agent retrying) never does the opposite, and never names another
/// row: Revoke and Restore are separate buttons, and each sits in its row's slot.
#[test]
fn a_second_press_after_a_revoke_never_undoes_it_or_names_another_row() {
    let mut s = Settings {
        access: access::parse(MORE_GRANTS).unwrap(),
        ..settings()
    };
    let mut view = View::page(1);
    build(&s, &mut view);
    pick(&s, &mut view, "browser");
    let revoke = press(&s, &mut view, REVOKE).unwrap();
    assert_eq!(
        revoke,
        Intent::Revoke {
            app: "browser".into(),
            row: "net_fetch".into()
        }
    );
    s.applied(&revoke);
    let tree = build(&s, &mut view);
    // The row stays, withheld: its button is Restore now.
    assert!(!tree.iter().any(|e| e.id == REVOKE));
    assert!(tree.iter().any(|e| e.id == RESTORE));
    assert_eq!(press(&s, &mut view, REVOKE), None);
    let restore = press(&s, &mut view, RESTORE).unwrap();
    assert_eq!(
        restore,
        Intent::Restore {
            app: "browser".into(),
            row: "net_fetch".into()
        }
    );
    s.applied(&restore);
    let tree = build(&s, &mut view);
    assert!(tree.iter().any(|e| e.id == REVOKE));
    assert!(!tree.iter().any(|e| e.id == RESTORE));
    assert_eq!(press(&s, &mut view, RESTORE), None);

    // Within one app: each button names only its own row.
    pick(&s, &mut view, "notes");
    let first = press(&s, &mut view, REVOKE).unwrap();
    let Intent::Revoke { ref row, .. } = first else {
        panic!("{first:?}");
    };
    assert_eq!(row, "notes_add");
    s.applied(&first);
    build(&s, &mut view);
    assert_eq!(press(&s, &mut view, REVOKE), None);
    assert_eq!(press(&s, &mut view, RESTORE + 1), None);
    assert_eq!(
        press(&s, &mut view, REVOKE + 1),
        Some(Intent::Revoke {
            app: "notes".into(),
            row: "fs_write".into()
        })
    );
    assert!(matches!(
        press(&s, &mut view, RESTORE),
        Some(Intent::Restore { .. })
    ));
}

/// The row says whether the app may call it, and the app says nothing the shell
/// did not list.
#[test]
fn a_row_says_allowed_or_withheld() {
    let s = Settings {
        access: access::parse("notes\tnotes_add\tallowed\nnotes\tfs_write\twithheld\n").unwrap(),
        ..Settings::default()
    };
    let mut view = View::page(1);
    view.app = Some("notes".into());
    build(&s, &mut view);
    let tree = build(&s, &mut view);
    let shown = names(&tree);
    assert!(shown.iter().any(|n| n == "notes_add: allowed"), "{shown:?}");
    assert!(shown.iter().any(|n| n == "fs_write: withheld"), "{shown:?}");
    assert!(shown.iter().any(|n| n == "Revoke"), "{shown:?}");
    assert!(shown.iter().any(|n| n == "Restore"), "{shown:?}");
}

#[test]
fn a_second_press_after_a_rule_is_removed_never_names_another_rule() {
    let mut s = settings();
    let mut view = View::page(2);
    build(&s, &mut view);
    let remove = on_ui(&s, &mut view, &UiEvent::Pressed(REMOVE)).1;
    assert_eq!(remove, Some(Intent::RemoveRule(RuleRef::Rule(3))));
    s.rules.remove(0);
    build(&s, &mut view);
    assert_eq!(on_ui(&s, &mut view, &UiEvent::Pressed(REMOVE)).1, None);
    assert_eq!(
        on_ui(&s, &mut view, &UiEvent::Pressed(REMOVE + 1)).1,
        Some(Intent::RemoveRule(RuleRef::Instruction(2)))
    );
}

/// `uikit` moves a slider or a toggle itself; when the model does not follow,
/// the next draw puts the control back to what the model holds, once.
#[test]
fn a_refused_change_puts_the_control_back() {
    let mut s = settings();
    s.updates.restart_window = Some((120, 300));
    let mut view = View::page(4);
    let (mut window, mut shown) = (Window::new("Settings", SIZE.0, SIZE.1), Shown::new());
    let draw = |shown: &mut Shown, window: &mut Window, view: &mut View| {
        let mut host = Host::of(window);
        shown
            .present(&mut host, "Settings", SIZE, build(&s, view))
            .unwrap();
        host.sent
    };
    let first = draw(&mut shown, &mut window, &mut view);
    // The end of the window: a start there would leave it empty.
    let moved = Some(Value::Number(300));
    let events = window.act(START, Action::SetValue, moved, &FixedAdvance);
    for event in events.unwrap() {
        shown.heard(&event);
        assert_eq!(on_ui(&s, &mut view, &event), (true, None));
    }
    let put = draw(&mut shown, &mut window, &mut view);
    assert_eq!(put.len(), 1, "{put:?}");
    assert!(first.contains(&put[0]) && matches!(&put[0], Change::Put(e) if e.id == START));
    assert!(draw(&mut shown, &mut window, &mut view).is_empty());
}

#[test]
fn rules_profiles_and_keep_running_give_their_intents() {
    let s = settings();
    let mut view = View::page(2);
    build(&s, &mut view);
    assert_eq!(
        on_ui(&s, &mut view, &UiEvent::Pressed(REMOVE)).1,
        Some(Intent::RemoveRule(RuleRef::Rule(3)))
    );
    assert_eq!(
        on_ui(&s, &mut view, &UiEvent::Pressed(REMOVE + 1)).1,
        Some(Intent::RemoveRule(RuleRef::Instruction(2)))
    );
    assert_eq!(
        on_ui(&s, &mut view, &UiEvent::Changed(PROFILES, Value::Index(1))).1,
        Some(Intent::UseProfile("focus".into()))
    );
    assert_eq!(
        on_ui(&s, &mut view, &UiEvent::Changed(PROFILES, Value::Index(0))).1,
        None
    );
    let mut view = View::page(3);
    build(&s, &mut view);
    assert_eq!(
        on_ui(&s, &mut view, &UiEvent::Changed(KEEP, Value::On(true))).1,
        Some(Intent::KeepRunning {
            app: "files".into(),
            on: true
        })
    );
    assert_eq!(
        on_ui(&s, &mut view, &UiEvent::Changed(KEEP + 1, Value::On(true))).1,
        None
    );
}

#[test]
fn the_restart_window_turns_on_and_moves_in_quarter_hours() {
    let mut s = settings();
    let mut view = View::page(4);
    let (_, on) = on_ui(&s, &mut view, &UiEvent::Changed(WINDOW_ON, Value::On(true)));
    assert_eq!(on, Some(Intent::RestartWindow(Some((120, 300)))));
    s.applied(&on.unwrap());
    let tree = names(&build(&s, &mut view));
    assert!(tree.iter().any(|n| n.contains(&clock(120))), "{tree:?}");
    assert_eq!(
        on_ui(&s, &mut view, &UiEvent::Changed(END, Value::Number(360))).1,
        Some(Intent::RestartWindow(Some((120, 360))))
    );
    // A start equal to the end is no window, and a negative minute is ignored.
    assert_eq!(
        on_ui(&s, &mut view, &UiEvent::Changed(START, Value::Number(300))).1,
        None
    );
    assert_eq!(
        on_ui(&s, &mut view, &UiEvent::Changed(START, Value::Number(-15))).1,
        None
    );
    assert_eq!(
        on_ui(
            &s,
            &mut view,
            &UiEvent::Changed(WINDOW_ON, Value::On(false))
        )
        .1,
        Some(Intent::RestartWindow(None))
    );
}

#[test]
fn every_page_at_its_limit_has_unique_ids_and_fits_one_window() {
    use comp_settings::access::{Access, AppAccess};
    use comp_settings_ui::MAX_ROWS;
    let n = MAX_ROWS + 5;
    let s = Settings {
        access: vec![AppAccess {
            app: "many".into(),
            access: (0..n)
                .map(|i| Access {
                    row: format!("row{i}"),
                    allowed: i % 2 == 0,
                })
                .collect(),
        }],
        rules: (0..n as u32)
            .map(|i| RuleLine {
                id: RuleRef::Rule(i),
                text: format!("Always allow rule {i:0>200}"),
            })
            .collect(),
        profiles: (0..n).map(|i| format!("p{i}")).collect(),
        nappable: (0..n).map(|i| format!("a{i}")).collect(),
        ..Settings::default()
    };
    for page in 0..Page::ALL.len() {
        let mut view = View::page(page);
        view.app = Some("many".into());
        let tree = build(&s, &mut view);
        // uikit takes it whole: within 4,096 nodes and 256 KiB.
        let shown = names(&tree);
        if page == 1 || page == 2 {
            assert!(
                shown.iter().any(|n| n.ends_with("more not shown")),
                "page {page}"
            );
        }
        let mut ids: Vec<u32> = tree.iter().map(|e| e.id).collect();
        let total = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), total, "page {page} reuses an id");
        // Every parent is a node put before it.
        for (i, e) in tree.iter().enumerate().skip(1) {
            assert!(
                tree[..i].iter().any(|p| p.id == e.parent),
                "page {page}: {} before its parent {}",
                e.id,
                e.parent
            );
        }
    }
}

#[test]
fn the_network_page_lists_each_host_and_its_revoke_names_that_grant() {
    let mut s = settings();
    s.net = vec![
        NetLine {
            id: 4,
            text: "weather: api.weather.example (this session)".into(),
        },
        NetLine {
            id: 9,
            text: "weather: maps.weather.example (always)".into(),
        },
    ];
    let at = Page::ALL.iter().position(|p| *p == Page::Network).unwrap();
    let mut view = View::page(at);
    let shown = names(&build(&s, &mut view));
    assert!(
        shown
            .iter()
            .any(|n| n == "weather: maps.weather.example (always)"),
        "{shown:?}"
    );
    let (_, intent) = on_ui(&s, &mut view, &UiEvent::Pressed(NET_REVOKE + 1));
    assert_eq!(intent, Some(Intent::RevokeNet(9)));
    // Once it is gone, a late press on its slot does nothing.
    s.applied(&Intent::RevokeNet(9));
    build(&s, &mut view);
    let (_, intent) = on_ui(&s, &mut view, &UiEvent::Pressed(NET_REVOKE + 1));
    assert_eq!(intent, None);
    let (_, intent) = on_ui(&s, &mut view, &UiEvent::Pressed(NET_REVOKE));
    assert_eq!(intent, Some(Intent::RevokeNet(4)));
}

#[path = "../../../testkit/appview.rs"]
mod appview;

/// The agent's view of Settings, on each page: whole, within 300 tokens, and
/// the committed ones (`tests/golden/view-settings-<page>.txt`).
#[test]
fn the_agents_view_of_every_settings_page_is_whole_and_fits_300_tokens() {
    let s = settings();
    for (n, page) in Page::ALL.iter().enumerate() {
        let mut view = View::page(n);
        view.app = Some(String::from("notes"));
        let mut w = Window::new("Settings", SIZE.0, SIZE.1);
        for e in build(&s, &mut view) {
            w.put(e.id, e.parent, e.layout, e.widget.clone()).unwrap();
        }
        let f = w.commit(&FixedAdvance);
        let name = format!("settings-{}", page.title().to_lowercase().replace(' ', "-"));
        appview::check(&name, "settings", "Settings", &f);
        appview::goldens(&name, &f);
        if n == 0 {
            appview::paints("settings", &f);
        }
    }
}

/// With more memories than the window holds, each page's rows are inside
/// the window, the paging line says which they are, and nothing off the
/// window is built to take focus.
#[test]
fn twenty_memories_show_seven_a_page_every_page_inside_the_window() {
    use comp_settings_ui::{
        MEMORY_FORGET, MEMORY_NEXT, MEMORY_PREVIOUS, MEMORY_ROWS_SHOWN, MORE_MEMORIES,
    };
    let s = Settings {
        memories: (1..=20)
            .map(|id| comp_settings::MemoryLine {
                id,
                text: format!("memory number {id}"),
            })
            .collect(),
        ..settings()
    };
    let at = Page::ALL.iter().position(|p| *p == Page::Memories).unwrap();
    for (page, shown, rows) in [
        (0, "1-7 of 20", 7),
        (1, "8-14 of 20", 7),
        (2, "15-20 of 20", 6),
    ] {
        let mut view = View::page(at);
        view.memory_page = page;
        let tree = build(&s, &mut view);
        let mut w = Window::new("Settings", SIZE.0, SIZE.1);
        for e in &tree {
            w.put(e.id, e.parent, e.layout, e.widget.clone()).unwrap();
        }
        let f = w.commit(&FixedAdvance);
        for n in &f.a11y {
            let b = n.bounds;
            assert!(
                b.x + b.w <= i32::from(SIZE.0) && b.y + b.h <= i32::from(SIZE.1),
                "page {page}: {} {:?} is off the window",
                n.id,
                n.name
            );
        }
        let has = |id| tree.iter().any(|e| e.id == id);
        let forgets = tree
            .iter()
            .filter(|e| (MEMORY_FORGET..MEMORY_FORGET + 1000).contains(&e.id))
            .count();
        assert!(forgets == rows && rows <= MEMORY_ROWS_SHOWN, "page {page}");
        let line = f.a11y.iter().find(|n| n.id == MORE_MEMORIES).unwrap();
        assert_eq!(line.name, shown);
        assert_eq!(has(MEMORY_PREVIOUS), page > 0, "page {page}");
        assert_eq!(has(MEMORY_NEXT), page < 2, "page {page}");
    }
    // A page past the last, after memories went, shows the last.
    let mut view = View::page(at);
    view.memory_page = 9;
    build(&s, &mut view);
    assert_eq!(view.memory_page, 2);
}

/// Past the 64 a list once kept: with 300 memories the last page is reached,
/// and it too is inside the window.
#[test]
fn the_last_of_three_hundred_memories_is_on_a_page_inside_the_window() {
    use comp_settings_ui::{MEMORY_NEXT, MORE_MEMORIES};
    let s = Settings {
        memories: (1..=300)
            .map(|id| comp_settings::MemoryLine {
                id,
                text: format!("memory number {id}"),
            })
            .collect(),
        ..settings()
    };
    let at = Page::ALL.iter().position(|p| *p == Page::Memories).unwrap();
    let mut view = View::page(at);
    view.memory_page = usize::MAX;
    let tree = build(&s, &mut view);
    assert_eq!(view.memory_page, 42);
    let mut w = Window::new("Settings", SIZE.0, SIZE.1);
    for e in &tree {
        w.put(e.id, e.parent, e.layout, e.widget.clone()).unwrap();
    }
    let f = w.commit(&FixedAdvance);
    for n in &f.a11y {
        let b = n.bounds;
        assert!(b.y + b.h <= i32::from(SIZE.1), "{} {:?}", n.id, n.name);
    }
    let line = f.a11y.iter().find(|n| n.id == MORE_MEMORIES).unwrap();
    assert_eq!(line.name, "295-300 of 300");
    assert!(f.a11y.iter().any(|n| n.name == "300: memory number 300"));
    assert!(!tree.iter().any(|e| e.id == MEMORY_NEXT));
}

/// The memories page's last control is the switch for Kai's memory
/// proposals: it shows the saved state, and turning it asks the system for
/// the change only when it is one.
#[test]
fn the_memory_proposals_switch_shows_and_turns_the_setting() {
    use comp_settings::files::Memory;
    use comp_settings_ui::MEMORY_PROPOSALS;
    let at = Page::ALL.iter().position(|p| *p == Page::Memories).unwrap();
    for on in [true, false] {
        let s = Settings {
            memory: Memory { proposals: on },
            ..settings()
        };
        let mut view = View::page(at);
        let tree = build(&s, &mut view);
        let last = tree.last().unwrap();
        assert_eq!(last.id, MEMORY_PROPOSALS);
        assert!(
            matches!(&last.widget, Widget::Toggle { on: shown, .. } if *shown == on),
            "{:?}",
            last.widget
        );
        assert_eq!(
            on_ui(
                &s,
                &mut view,
                &UiEvent::Changed(MEMORY_PROPOSALS, Value::On(!on))
            )
            .1,
            Some(Intent::MemoryProposals(!on))
        );
        assert_eq!(
            on_ui(
                &s,
                &mut view,
                &UiEvent::Changed(MEMORY_PROPOSALS, Value::On(on))
            )
            .1,
            None
        );
    }
}
