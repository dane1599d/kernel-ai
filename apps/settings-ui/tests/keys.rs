//! The Settings window driven by keys through a real `uikit::Window`, as the OS
//! drives it: a key press reaches the focused control, the control gives the
//! model's intent, and the page is drawn again. The `app-settings` boot case
//! sends the same keys (QEMU's `tab`, `ret`, `right`, `spc`), so a person at the
//! keyboard changes a setting the way the case does.

use comp_settings::files::Appearance;
use comp_settings::{Intent, Page, RuleLine, RuleRef, Settings};
use comp_settings_ui::{
    Change, DEFAULT_WINDOW, Entry, SIZE, View, WINDOW_ON, build, diff, on_ui, redraw,
};
use uikit::input::{Input, Key, Mods};
use uikit::layout::FixedAdvance;
use uikit::window::Window;

/// A window and the model behind it, as the component keeps them.
struct Keyed {
    settings: Settings,
    view: View,
    window: Window,
    tree: Vec<Entry>,
}

impl Keyed {
    fn new(settings: Settings) -> Self {
        let mut view = View::default();
        let tree = build(&settings, &mut view);
        let mut window = Window::new("Settings", SIZE.0, SIZE.1);
        for e in &tree {
            window
                .put(e.id, e.parent, e.layout, e.widget.clone())
                .unwrap();
        }
        window.commit(&FixedAdvance);
        Keyed {
            settings,
            view,
            window,
            tree,
        }
    }

    /// The model takes `intent` (the OS said it was done) and the page is drawn.
    fn apply(&mut self, intent: &Intent) {
        self.settings.applied(intent);
        let next = build(&self.settings, &mut self.view);
        for change in redraw(&self.tree, &next, &mut self.view) {
            match change {
                Change::Put(e) => self.window.put(e.id, e.parent, e.layout, e.widget).unwrap(),
                Change::Remove(id) => self.window.remove(id).unwrap(),
            }
        }
        self.tree = next;
        self.window.commit(&FixedAdvance);
    }

    /// One key press and release; what the model is asked to do because of it.
    fn key(&mut self, key: Key) -> Vec<Intent> {
        let mut intents = Vec::new();
        let ev = Input::Key {
            key,
            down: true,
            mods: Mods::default(),
            text: String::new(),
        };
        for event in self.window.input(ev, &FixedAdvance) {
            let (draw, intent) = on_ui(&self.settings, &mut self.view, &event);
            intents.extend(intent);
            if draw {
                let next = build(&self.settings, &mut self.view);
                for change in redraw(&self.tree, &next, &mut self.view) {
                    match change {
                        Change::Put(e) => {
                            self.window.put(e.id, e.parent, e.layout, e.widget).unwrap()
                        }
                        Change::Remove(id) => self.window.remove(id).unwrap(),
                    }
                }
                self.tree = next;
                self.window.commit(&FixedAdvance);
            }
        }
        // Nothing but the keys drew it, so the diff to a fresh build is empty.
        assert!(diff(&self.tree, &build(&self.settings, &mut self.view)).is_empty());
        intents
    }
}

fn settings() -> Settings {
    Settings {
        appearance: Appearance::default(),
        ..Settings::default()
    }
}

#[test]
fn tab_then_tab_then_enter_presses_the_theme_button() {
    let mut w = Keyed::new(settings());
    assert!(w.key(Key::Tab).is_empty());
    assert!(w.key(Key::Tab).is_empty());
    let intents = w.key(Key::Enter);
    assert_eq!(intents.len(), 1, "{intents:?}");
    assert!(
        matches!(&intents[0], Intent::Appearance(a) if a.theme == look::THEMES[1].name),
        "{intents:?}"
    );
}

#[test]
fn the_restart_window_is_set_from_its_page_by_keys() {
    let mut w = Keyed::new(settings());
    // Tab to the page tabs, then Right to the Updates page.
    w.key(Key::Tab);
    let at = Page::ALL.iter().position(|p| *p == Page::Updates).unwrap();
    for _ in 0..at {
        assert!(w.key(Key::Right).is_empty());
    }
    assert_eq!(w.view.page, at);
    assert!(w.tree.iter().any(|e| e.id == WINDOW_ON));
    // Tab to the switch and press it.
    w.key(Key::Tab);
    let intents = w.key(Key::Space);
    assert_eq!(
        intents,
        [Intent::RestartWindow(Some(DEFAULT_WINDOW))],
        "{intents:?}"
    );
}

/// The two key sequences the `app-settings` boot case sends, one after the
/// other in the same window: the theme, then back round to the tabs for the
/// restart window. QEMU names them `tab tab ret` and `tab tab tab tab right
/// right right right tab spc`: Theme, Legible, Reduce motion and the time zone
/// are the Appearance page's four stops.
#[test]
fn the_boot_cases_two_key_sequences_in_one_session() {
    let mut w = Keyed::new(settings());
    let mut sent = Vec::new();
    for key in [Key::Tab, Key::Tab, Key::Enter] {
        sent.extend(w.key(key));
    }
    // The model has not taken the theme (the OS has not answered), so the
    // window is still on Appearance, with the Theme button focused.
    assert_eq!(w.view.page, 0);
    for key in [Key::Tab, Key::Tab, Key::Tab, Key::Tab] {
        sent.extend(w.key(key));
    }
    for key in [Key::Right, Key::Right, Key::Right, Key::Right] {
        sent.extend(w.key(key));
    }
    for key in [Key::Tab, Key::Space] {
        sent.extend(w.key(key));
    }
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert!(matches!(&sent[0], Intent::Appearance(_)), "{sent:?}");
    assert_eq!(sent[1], Intent::RestartWindow(Some(DEFAULT_WINDOW)));
}

/// The keys that revoke an app's row in Settings and give it back, as the boot
/// case sends them: `tab right tab tab ret` to the Revoke button of the first
/// app, which the page has chosen without a key, then, once the row shows
/// withheld, `tab tab tab ret` to Restore.
#[test]
fn a_row_is_revoked_and_restored_by_keys() {
    let access = comp_settings::access::parse("fixture-window\tfs_list\tallowed\n").unwrap();
    let mut w = Keyed::new(Settings {
        access,
        ..settings()
    });
    let mut sent = Vec::new();
    for key in [Key::Tab, Key::Right, Key::Tab, Key::Tab, Key::Enter] {
        sent.extend(w.key(key));
    }
    let revoke = Intent::Revoke {
        app: "fixture-window".into(),
        row: "fs_list".into(),
    };
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0], revoke);
    w.apply(&revoke);
    // The Revoke button is gone, and focus with it; Tab starts again.
    let mut sent = Vec::new();
    for key in [Key::Tab, Key::Tab, Key::Tab, Key::Enter] {
        sent.extend(w.key(key));
    }
    assert_eq!(
        sent,
        [Intent::Restore {
            app: "fixture-window".into(),
            row: "fs_list".into(),
        }]
    );
}

/// With two apps listed the page starts on the first, and Down in the list
/// moves to the second and its rows: the Revoke button that follows names it.
#[test]
fn down_in_the_list_moves_to_the_next_app_and_its_rows() {
    let access =
        comp_settings::access::parse("alpha\talpha_row\tallowed\nbeta\tbeta_row\tallowed\n")
            .unwrap();
    let mut w = Keyed::new(Settings {
        access,
        ..settings()
    });
    for key in [Key::Tab, Key::Right, Key::Tab] {
        assert!(w.key(key).is_empty());
    }
    assert_eq!(w.view.app.as_deref(), Some("alpha"));
    assert!(w.key(Key::Down).is_empty());
    assert_eq!(w.view.app.as_deref(), Some("beta"));
    let mut sent = Vec::new();
    for key in [Key::Tab, Key::Enter] {
        sent.extend(w.key(key));
    }
    assert_eq!(
        sent,
        [Intent::Revoke {
            app: "beta".into(),
            row: "beta_row".into(),
        }]
    );
}

/// Everything the boot case sends to Settings' window, in its order, with the
/// OS's answers applied between: the removal of the rule the case added, the
/// revoke and the restore of the fixture's row, then the theme, then the restart
/// window. QEMU names them `tab right right tab ret`, `tab left tab tab ret`,
/// `tab tab tab ret`, `tab left tab ret` and `tab tab tab tab right right right
/// right tab spc`.
#[test]
fn the_boot_cases_whole_session_in_settings_window() {
    let access = comp_settings::access::parse("fixture-window\tfs_list\tallowed\n").unwrap();
    let mut w = Keyed::new(Settings {
        access,
        rules: vec![RuleLine {
            id: RuleRef::Instruction(1),
            text: "on time(22:00) -> app_suspend(game)".into(),
        }],
        ..settings()
    });
    let run = |w: &mut Keyed, keys: &[Key]| -> Vec<Intent> {
        keys.iter().flat_map(|k| w.key(*k)).collect()
    };
    let one = |sent: Vec<Intent>| -> Intent {
        assert_eq!(sent.len(), 1, "{sent:?}");
        sent.into_iter().next().unwrap()
    };
    // The standing rule the case added: the Rules page's Remove button.
    let remove = one(run(
        &mut w,
        &[Key::Tab, Key::Right, Key::Right, Key::Tab, Key::Enter],
    ));
    assert_eq!(remove, Intent::RemoveRule(RuleRef::Instruction(1)));
    w.apply(&remove);
    assert_eq!(w.view.page, 2);
    // Back one page, to what apps can do.
    let revoke = one(run(
        &mut w,
        &[Key::Tab, Key::Left, Key::Tab, Key::Tab, Key::Enter],
    ));
    assert!(matches!(revoke, Intent::Revoke { .. }), "{revoke:?}");
    w.apply(&revoke);
    let restore = one(run(&mut w, &[Key::Tab, Key::Tab, Key::Tab, Key::Enter]));
    assert!(matches!(restore, Intent::Restore { .. }), "{restore:?}");
    w.apply(&restore);
    // Back to the Appearance page and its Theme button.
    let theme = one(run(&mut w, &[Key::Tab, Key::Left, Key::Tab, Key::Enter]));
    assert!(matches!(theme, Intent::Appearance(_)), "{theme:?}");
    assert_eq!(w.view.page, 0);
    // Round to the page tabs, past the time zone, the Updates page and its
    // switch.
    let window = one(run(
        &mut w,
        &[
            Key::Tab,
            Key::Tab,
            Key::Tab,
            Key::Tab,
            Key::Right,
            Key::Right,
            Key::Right,
            Key::Right,
            Key::Tab,
            Key::Space,
        ],
    ));
    assert_eq!(window, Intent::RestartWindow(Some(DEFAULT_WINDOW)));
}

/// The `net-grant` boot case's keys in a freshly started Settings: Tab to the
/// page tabs, Right six times to Network (the last tab), Tab to the first
/// grant's Revoke and Enter revokes that grant, the first listed.
#[test]
fn the_net_grant_cases_keys_revoke_the_first_network_grant() {
    use comp_settings::NetLine;
    let line = |id: u32, host: &str| NetLine {
        id,
        text: format!("net-fixture: {host} (this session)"),
    };
    let mut w = Keyed::new(Settings {
        net: vec![
            line(4, "updates.kai.test"),
            line(7, "assets.kai.test"),
            line(9, "releases.kai.test"),
        ],
        ..settings()
    });
    let mut sent = Vec::new();
    for key in [
        Key::Tab,
        Key::Right,
        Key::Right,
        Key::Right,
        Key::Right,
        Key::Right,
        Key::Right,
        Key::Tab,
        Key::Enter,
    ] {
        sent.extend(w.key(key));
    }
    assert_eq!(sent, [Intent::RevokeNet(4)]);
}

/// A key that types `c` into the focused field, as the OS sends one.
fn typed(w: &mut Keyed, text: &str) -> Vec<Intent> {
    let mut intents = Vec::new();
    for c in text.chars() {
        let key = if c == ' ' {
            Key::Space
        } else {
            Key::Other(0x04)
        };
        let ev = Input::Key {
            key,
            down: true,
            mods: Mods::default(),
            text: String::from(c),
        };
        for event in w.window.input(ev, &FixedAdvance) {
            let (draw, intent) = on_ui(&w.settings, &mut w.view, &event);
            intents.extend(intent);
            if draw {
                let next = build(&w.settings, &mut w.view);
                for change in redraw(&w.tree, &next, &mut w.view) {
                    match change {
                        Change::Put(e) => w.window.put(e.id, e.parent, e.layout, e.widget).unwrap(),
                        Change::Remove(id) => w.window.remove(id).unwrap(),
                    }
                }
                w.tree = next;
                w.window.commit(&FixedAdvance);
            }
        }
    }
    intents
}

/// The keys the `mem-settings` boot case sends on "What Kernel AI
/// remembers": `tab`, `right` to the last tab, `tab` into the words, the
/// words, `tab tab ret` to Change on memory 1; then `tab ret` to its Forget.
#[test]
fn a_memory_is_changed_then_forgotten_by_keys() {
    let memories = vec![comp_settings::MemoryLine {
        id: 1,
        text: "I use metric units".into(),
    }];
    let mut w = Keyed::new(Settings {
        memories,
        ..settings()
    });
    let mut sent = w.key(Key::Tab);
    let at = Page::ALL.iter().position(|p| *p == Page::Memories).unwrap();
    assert_eq!(at, Page::ALL.len() - 1, "the last tab");
    for _ in 0..at {
        sent.extend(w.key(Key::Right));
    }
    assert_eq!(w.view.page, at);
    sent.extend(w.key(Key::Tab));
    sent.extend(typed(&mut w, "i use imperial units"));
    for key in [Key::Tab, Key::Tab, Key::Enter] {
        sent.extend(w.key(key));
    }
    assert_eq!(
        sent,
        [Intent::EditMemory {
            id: 1,
            text: "i use imperial units".into(),
        }]
    );
    // The edit waits for the shell's card; the page is unchanged.
    w.apply(&sent[0]);
    let mut sent = Vec::new();
    for key in [Key::Tab, Key::Enter] {
        sent.extend(w.key(key));
    }
    assert_eq!(sent, [Intent::ForgetMemory(1)]);
}

/// Twenty memories by keys: Next is the page's last stop, and each press
/// shows the next seven, Next keeping the focus; turning the page asks the
/// system nothing. From Next, Tab goes round to the second page's first
/// Forget, which names the eighth memory.
#[test]
fn keys_page_through_twenty_memories() {
    let memories = (1..=20)
        .map(|id| comp_settings::MemoryLine {
            id,
            text: format!("memory number {id}"),
        })
        .collect();
    let mut w = Keyed::new(Settings {
        memories,
        ..settings()
    });
    let mut sent = w.key(Key::Tab);
    for _ in 0..Page::ALL.len() - 1 {
        sent.extend(w.key(Key::Right));
    }
    // The words, Forget all, seven rows of Change and Forget, then Next.
    for _ in 0..1 + 1 + 14 + 1 {
        sent.extend(w.key(Key::Tab));
    }
    sent.extend(w.key(Key::Enter));
    assert_eq!(w.view.memory_page, 1);
    assert!(sent.is_empty(), "{sent:?}");
    // Round from Next: the tabs, the words, Forget all, Change, Forget.
    for _ in 0..5 {
        sent.extend(w.key(Key::Tab));
    }
    sent.extend(w.key(Key::Enter));
    assert_eq!(sent, [Intent::ForgetMemory(8)]);
    // On from that Forget, past six rows and Previous, to Next and the last
    // page; Previous brings the second back.
    let mut sent = Vec::new();
    for _ in 0..12 + 1 + 1 {
        sent.extend(w.key(Key::Tab));
    }
    sent.extend(w.key(Key::Enter));
    assert_eq!(w.view.memory_page, 2);
    assert!(sent.is_empty(), "{sent:?}");
    let previous = uikit::widget::UiEvent::Pressed(comp_settings_ui::MEMORY_PREVIOUS);
    assert_eq!(on_ui(&w.settings, &mut w.view, &previous), (true, None));
    assert_eq!(w.view.memory_page, 1);
}
