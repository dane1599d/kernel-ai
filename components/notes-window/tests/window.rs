//! Notes in its window on the host: a real `uikit::Window` the app draws to.

use comp_notes::Actions;
use comp_notes_ui::{EDITOR, NEW};
use comp_notes_window::NotesWindow;
use comp_ui_bind::OnUi;
use compsdk::Component;
use uihost::Host;
use uikit::layout::FixedAdvance;
use uikit::widget::UiEvent;
use uikit::window::Window;

#[path = "../../../testkit/uihost.rs"]
mod uihost;

#[test]
fn it_sends_only_what_changed() {
    let mut window = Window::new("Notes", 640, 420);
    let mut host = Host::of(&mut window);
    let mut app = NotesWindow::init();
    app.present(&mut host).unwrap();
    host.sent.clear();
    app.present(&mut host).unwrap();
    assert!(host.sent.is_empty());
    app.notes.add("milk and eggs").unwrap();
    app.present(&mut host).unwrap();
    let shown = window.commit(&FixedAdvance).a11y;
    assert!(shown.iter().any(|n| n.name.contains("milk")));
}

#[test]
fn a_click_adds_a_note_and_a_close_request_closes() {
    let mut window = Window::new("Notes", 640, 420);
    let mut host = Host::of(&mut window);
    let mut app = NotesWindow::init();
    app.present(&mut host).unwrap();
    let w = app.window().unwrap();
    app.on_ui(&mut host, w, &UiEvent::Pressed(NEW)).unwrap();
    assert_eq!(app.count().notes, 1);
    // The new note's text has the keyboard: typing goes there.
    assert_eq!(host.window.focus_node(), Some(EDITOR));
    // Another window's events are not this one's.
    app.on_ui(&mut host, w + 1, &UiEvent::Pressed(NEW)).unwrap();
    assert_eq!(app.count().notes, 1);
    app.on_ui(&mut host, w, &UiEvent::CloseRequested).unwrap();
    assert_eq!(app.window(), None);
    // Shown again, it reopens with the whole tree.
    host.sent.clear();
    app.present(&mut host).unwrap();
    assert!(app.window().is_some() && host.sent.len() > 5);
}
