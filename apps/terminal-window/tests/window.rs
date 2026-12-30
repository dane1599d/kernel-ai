//! The Terminal in its window on the host: a real `uikit::Window` it draws to.

use comp_terminal_ui::{INPUT, SIZE, TITLE};
use comp_terminal_window::TerminalWindow;
use comp_ui_bind::OnUi;
use compsdk::Component;
use uihost::Host;
use uikit::a11y::Action;
use uikit::layout::FixedAdvance;
use uikit::widget::{UiEvent, Value, Widget};
use uikit::window::Window;

#[path = "../../../testkit/uihost.rs"]
mod uihost;

/// The window's field holds what a person typed without the app sending it. A
/// line the terminal answers itself leaves the field in place, so it must be
/// sent empty.
#[test]
fn a_line_the_terminal_answers_itself_empties_the_field() {
    let mut window = Window::new(TITLE, SIZE.0, SIZE.1);
    let mut host = Host::of(&mut window);
    let mut app = TerminalWindow::init();
    app.present(&mut host).unwrap();
    let typed = Some(Value::Text(String::from(":clear")));
    let events = host
        .window
        .act(INPUT, Action::SetValue, typed, &FixedAdvance);
    for event in events.unwrap() {
        app.on_ui(&mut host, 1, &event).unwrap();
    }
    app.on_ui(&mut host, 1, &UiEvent::Submitted(INPUT)).unwrap();
    let field = &window.tree().get(INPUT).unwrap().widget;
    assert!(
        matches!(field, Widget::TextLine(f) if f.value.is_empty()),
        "{field:?}"
    );
}
