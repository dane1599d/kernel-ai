//! The shared window loop on the host: `Shown` opens a window once, sends only
//! what changed, keeps the tree the host holds when a change is refused or a
//! person uses a control, and forgets a closed window; and the diff, against a
//! real `uikit::Window` driven through a `Sink`.

use comp_ui_bind::tree::{Change, Entry, column, diff, entry, label, row, wide};
use comp_ui_bind::{Shown, Sink};
use uikit::a11y::Action;
use uikit::layout::FixedAdvance as M;
use uikit::style::{Tone, TypeStyle};
use uikit::widget::{Axis, Insets, Layout, NodeId, ROOT, TextField, UiError, Value, Widget};
use uikit::{Frame, Window};

/// `kai:ui/view` over a real window, counting what the app asked.
#[derive(Default)]
struct Host {
    window: Option<Window>,
    opened: u32,
    puts: u32,
    removes: u32,
    commits: u32,
    closed: u32,
    /// How often the unsaved flag was set.
    unsaved_calls: u32,
    /// Changes the host still takes before it refuses one, once.
    takes: Option<usize>,
}

impl Host {
    fn refuses(&mut self) -> bool {
        let refused = self.takes == Some(0);
        self.takes = self.takes.and_then(|n| n.checked_sub(1));
        refused
    }
}

impl Sink for Host {
    fn open(&mut self, title: &str, width: u16, height: u16) -> Result<u32, UiError> {
        self.opened += 1;
        self.window = Some(Window::new(title, width, height));
        Ok(7)
    }

    fn put(&mut self, window: u32, e: &Entry) -> Result<(), UiError> {
        assert_eq!(window, 7);
        if self.refuses() {
            return Err(UiError::TooBig);
        }
        self.puts += 1;
        let w = self.window.as_mut().ok_or(UiError::NoWindow)?;
        w.put(e.id, e.parent, e.layout, e.widget.clone())
    }

    fn remove(&mut self, _: u32, node: NodeId) -> Result<(), UiError> {
        if self.refuses() {
            return Err(UiError::NoWindow);
        }
        self.removes += 1;
        self.window.as_mut().ok_or(UiError::NoWindow)?.remove(node)
    }

    fn commit(&mut self, _: u32) -> Result<(), UiError> {
        self.commits += 1;
        Ok(())
    }

    fn close(&mut self, _: u32) -> Result<(), UiError> {
        self.closed += 1;
        self.window = None;
        Ok(())
    }

    fn focus(&mut self, _: u32, node: NodeId) -> Result<(), UiError> {
        self.window.as_mut().ok_or(UiError::NoWindow)?.focus(node)
    }

    fn set_unsaved(&mut self, _: u32, unsaved: bool) -> Result<(), UiError> {
        self.unsaved_calls += 1;
        self.window
            .as_mut()
            .ok_or(UiError::NoWindow)?
            .set_unsaved(unsaved);
        Ok(())
    }
}

fn frame(host: &mut Host) -> Frame {
    host.window.as_mut().unwrap().commit(&M)
}

fn tree(n: u32, title: &str) -> Vec<Entry> {
    let mut tree = vec![
        entry(1, ROOT, column(8, 4), Widget::Stack { axis: Axis::Column }),
        entry(2, 1, wide(), label(title, TypeStyle::Heading, Tone::Normal)),
        entry(3, 1, wide(), row()),
    ];
    for i in 0..n {
        tree.push(entry(
            10 + i,
            3,
            Layout::FIT,
            label(&format!("item {i}"), TypeStyle::Body, Tone::Muted),
        ));
    }
    tree
}

#[test]
fn present_opens_once_sends_the_diff_and_commits() {
    let mut host = Host::default();
    let mut shown = Shown::new();
    assert_eq!(shown.id(), None);
    shown
        .present(&mut host, "Demo", (200, 100), tree(2, "a"))
        .unwrap();
    assert_eq!((host.opened, host.puts, host.commits), (1, 5, 1));
    assert_eq!(shown.id(), Some(7));

    // The same tree again sends nothing, but still commits.
    shown
        .present(&mut host, "Demo", (200, 100), tree(2, "a"))
        .unwrap();
    assert_eq!(
        (host.opened, host.puts, host.removes, host.commits),
        (1, 5, 0, 2)
    );

    // A change sends that node alone; a shorter list removes the extra.
    shown
        .present(&mut host, "Demo", (200, 100), tree(2, "b"))
        .unwrap();
    assert_eq!(host.puts, 6);
    shown
        .present(&mut host, "Demo", (200, 100), tree(1, "b"))
        .unwrap();
    assert_eq!(host.removes, 1);

    // What the host holds is what a window built from the tree draws.
    let mut fresh = Host::default();
    Shown::new()
        .present(&mut fresh, "Demo", (200, 100), tree(1, "b"))
        .unwrap();
    assert_eq!(frame(&mut host).list, frame(&mut fresh).list);
}

#[test]
fn the_unsaved_flag_is_sent_once_when_it_changes_and_a_new_window_is_told_again() {
    let mut host = Host::default();
    let mut shown = Shown::new();
    let show = |shown: &mut Shown, host: &mut Host| {
        shown
            .present(host, "Demo", (200, 100), tree(1, "a"))
            .unwrap();
    };
    // An app that never says sends nothing.
    show(&mut shown, &mut host);
    assert_eq!(host.unsaved_calls, 0);
    assert!(!frame(&mut host).unsaved);

    // Said once, and in the frame the same present commits.
    shown.mark_unsaved(true);
    show(&mut shown, &mut host);
    show(&mut shown, &mut host);
    assert_eq!(host.unsaved_calls, 1);
    assert!(frame(&mut host).unsaved);

    shown.mark_unsaved(false);
    show(&mut shown, &mut host);
    assert_eq!(host.unsaved_calls, 2);
    assert!(!frame(&mut host).unsaved);

    // A window opened again starts with none: it is told what the app wants.
    shown.mark_unsaved(true);
    show(&mut shown, &mut host);
    let id = shown.id().unwrap();
    assert!(shown.closed(&mut host, id).unwrap());
    show(&mut shown, &mut host);
    assert_eq!(host.unsaved_calls, 4);
    assert!(frame(&mut host).unsaved);
}

/// A sink that does not say it can keep a window from the agent refuses, so an
/// app that needs a private window is never shown shared by one that cannot.
#[test]
fn a_sink_that_cannot_keep_a_window_private_refuses() {
    let mut host = Host::default();
    assert_eq!(host.set_agent_private(7, true), Err(UiError::NoWindow));
    assert_eq!(host.set_agent_private(7, false), Err(UiError::NoWindow));
}

#[test]
fn a_window_that_cannot_open_is_an_error_and_a_closed_one_is_forgotten() {
    struct Full;
    impl Sink for Full {
        fn open(&mut self, _: &str, _: u16, _: u16) -> Result<u32, UiError> {
            Err(UiError::TooManyWindows)
        }
        fn put(&mut self, _: u32, _: &Entry) -> Result<(), UiError> {
            unreachable!()
        }
        fn remove(&mut self, _: u32, _: NodeId) -> Result<(), UiError> {
            unreachable!()
        }
        fn commit(&mut self, _: u32) -> Result<(), UiError> {
            unreachable!()
        }
        fn close(&mut self, _: u32) -> Result<(), UiError> {
            unreachable!()
        }
    }
    let mut shown = Shown::new();
    assert_eq!(
        shown.present(&mut Full, "Demo", (1, 1), tree(1, "a")),
        Err(UiError::TooManyWindows)
    );
    assert_eq!(shown.id(), None);

    let mut host = Host::default();
    shown
        .present(&mut host, "Demo", (200, 100), tree(1, "a"))
        .unwrap();
    // Someone else's window is not ours to close.
    assert_eq!(shown.closed(&mut host, 99), Ok(false));
    assert_eq!(host.closed, 0);
    assert_eq!(shown.closed(&mut host, 7), Ok(true));
    assert_eq!((host.closed, shown.id()), (1, None));
    // Presenting again opens a new window with the whole tree.
    shown
        .present(&mut host, "Demo", (200, 100), tree(1, "a"))
        .unwrap();
    assert_eq!(host.opened, 2);
}

/// Applies `changes` to a window.
fn apply(w: &mut Window, changes: &[Change]) {
    for c in changes {
        match c {
            Change::Put(e) => w.put(e.id, e.parent, e.layout, e.widget.clone()).unwrap(),
            Change::Remove(id) => w.remove(*id).unwrap(),
        }
    }
}

/// Trees that differ in a text, a list's length, a field and a layout.
fn trees() -> Vec<Vec<Entry>> {
    let field = |value: &str| {
        let field = TextField {
            label: String::from("Name"),
            value: String::from(value),
            placeholder: String::new(),
            max_len: 20,
        };
        entry(4, 1, wide(), Widget::TextLine(field))
    };
    let mut trees: Vec<Vec<Entry>> = vec![Vec::new(), tree(0, "x"), tree(3, "x"), tree(1, "y")];
    let mut with_field = tree(2, "z");
    with_field.insert(3, field("hi"));
    trees.push(with_field.clone());
    with_field[3] = field("hello");
    trees.push(with_field);
    let padded = Layout {
        padding: Insets::all(3),
        ..Layout::FILL
    };
    let mut moved = tree(2, "z");
    moved[2] = entry(3, 1, padded, row());
    trees.push(moved);
    trees
}

/// A window with `new` diffed onto `old` draws what one built from `new` does.
fn diffs_to(old: &[Entry], new: &[Entry]) -> Vec<Change> {
    let mut w = Window::new("T", 200, 100);
    apply(&mut w, &diff(&[], old));
    w.commit(&M);
    let changes = diff(old, new);
    apply(&mut w, &changes);
    let mut fresh = Window::new("T", 200, 100);
    apply(&mut fresh, &diff(&[], new));
    assert_eq!(w.tree().preorder(), fresh.tree().preorder());
    assert_eq!(w.commit(&M).list, fresh.commit(&M).list);
    changes
}

#[test]
fn the_diff_rebuilds_the_new_tree_from_any_old_one() {
    for old in &trees() {
        for new in &trees() {
            assert_eq!(diffs_to(old, new).is_empty(), old == new);
        }
    }
}

/// A list near the most a window holds: rolling it by a row sends that
/// row's two changes, and a new first row puts every later one after it again.
#[test]
fn a_large_list_sends_only_the_rows_that_changed() {
    let list = |rows: std::ops::Range<u32>| {
        let mut list = tree(0, "log");
        let item = |i| label(&format!("line {i}"), TypeStyle::Mono, Tone::Normal);
        list.extend(rows.map(|i| entry(10 + i, 3, Layout::FIT, item(i))));
        list
    };
    let old = list(1..3001);
    assert_eq!(diffs_to(&old, &list(2..3002)).len(), 2);
    assert_eq!(diffs_to(&old, &list(0..3001)).len(), 6001);
}

/// The host takes each change as it comes: whichever one it refuses, the next
/// present sends what it lacks and never a remove it has done, whether the app
/// still wants the new tree or has gone back to the old one.
#[test]
fn a_change_refused_at_any_point_leaves_the_next_present_what_the_host_lacks() {
    let present = |shown: &mut Shown, host: &mut Host, tree: &[Entry]| {
        shown.present(host, "Demo", (200, 100), tree.to_vec())
    };
    for old in &trees() {
        for new in &trees() {
            for taken in 0..diff(old, new).len() {
                for next in [new, old] {
                    let (mut host, mut shown) = (Host::default(), Shown::new());
                    present(&mut shown, &mut host, old).unwrap();
                    host.takes = Some(taken);
                    assert!(present(&mut shown, &mut host, new).is_err());
                    present(&mut shown, &mut host, next).unwrap();
                    let mut fresh = Host::default();
                    present(&mut Shown::new(), &mut fresh, next).unwrap();
                    let ids = |host: &Host| host.window.as_ref().unwrap().tree().preorder();
                    assert_eq!(ids(&host), ids(&fresh));
                    assert_eq!(frame(&mut host).list, frame(&mut fresh).list);
                }
            }
        }
    }
}

/// A window changes a control itself as a person uses it. If the app does not
/// follow, the next present puts that control back; if it does, nothing is sent.
#[test]
fn a_control_a_person_moved_is_put_back_only_if_the_app_did_not_follow() {
    let tree = |on: bool, value: i32, text: &str, picked: u32| {
        let label = |s: &str| String::from(s);
        let slider = Widget::Slider {
            label: label("Start"),
            min: 0,
            max: 9,
            step: 1,
            value,
        };
        let field = TextField {
            label: label("Name"),
            value: label(text),
            placeholder: String::new(),
            max_len: 20,
        };
        let tabs = |selected| Widget::Tabs {
            labels: vec![label("a"), label("b")],
            selected,
        };
        let table = |selected| Widget::Table {
            label: label("Rows"),
            columns: vec![label("c")],
            rows: vec![vec![label("0")], vec![label("1")]],
            selected: Some(selected),
        };
        let toggle = Widget::Toggle {
            label: label("Keep"),
            on,
        };
        let list = Widget::ItemList {
            label: label("Profiles"),
            selected: Some(picked),
        };
        [
            toggle,
            slider,
            Widget::TextLine(field),
            tabs(picked),
            table(picked),
            list,
        ]
        .into_iter()
        .enumerate()
        .map(|(i, widget)| entry(1 + i as u32, ROOT, wide(), widget))
        .chain([7, 8].map(|item| entry(item, 6, wide(), row())))
        .collect::<Vec<_>>()
    };
    let used = [
        (1, None),
        (2, Some(Value::Number(5))),
        (3, Some(Value::Text(String::from("typed")))),
        (4, Some(Value::Index(1))),
        (5, Some(Value::Index(1))),
        (6, Some(Value::Index(1))),
    ];
    let (before, after) = (tree(false, 1, "", 0), tree(true, 5, "typed", 1));
    for (next, puts) in [(&before, used.len() as u32), (&after, 0)] {
        let (mut host, mut shown) = (Host::default(), Shown::new());
        let size = (200, 400);
        shown
            .present(&mut host, "Demo", size, before.clone())
            .unwrap();
        for (node, value) in used.clone() {
            let w = host.window.as_mut().unwrap();
            let action = value.as_ref().map_or(Action::Click, |_| Action::SetValue);
            for event in w.act(node, action, value, &M).unwrap() {
                shown.heard(&event);
            }
        }
        let sent = host.puts;
        shown
            .present(&mut host, "Demo", size, next.clone())
            .unwrap();
        assert_eq!((host.puts - sent, host.removes), (puts, 0));
        let window = host.window.as_ref().unwrap();
        for e in next {
            assert_eq!(window.tree().get(e.id).unwrap().widget, e.widget);
        }
    }
}

/// The focus an app asks for waits for a present that gets there, and is not
/// asked for a node the tree no longer has.
#[test]
fn the_focus_waits_for_a_present_the_host_takes() {
    let field = trees()[4].clone();
    let focused = |host: &Host| host.window.as_ref().unwrap().focus_node();
    let (mut host, mut shown) = (Host::default(), Shown::new());
    let show = |shown: &mut Shown, host: &mut Host, tree: &[Entry]| {
        shown.present(host, "Demo", (200, 100), tree.to_vec())
    };
    // The field is put, and a change after it is refused.
    host.takes = Some(field.len() - 1);
    shown.focus(4);
    assert!(show(&mut shown, &mut host, &field).is_err());
    assert_eq!((shown.holds(4), focused(&host)), (true, None));
    show(&mut shown, &mut host, &field).unwrap();
    assert_eq!(focused(&host), Some(4));
    // Asked for a field that is gone by then, it is dropped.
    shown.focus(4);
    show(&mut shown, &mut host, &tree(2, "z")).unwrap();
    show(&mut shown, &mut host, &field).unwrap();
    assert_eq!(focused(&host), None);
}
