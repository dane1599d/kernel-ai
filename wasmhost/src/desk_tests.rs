//! comphost's requests served by `deskcore`'s own connection code, as `desktop`
//! serves them, and `desktop`'s events read back.

use crate::desk::{self, Desk, Told};
use alloc::string::String;
use alloc::vec::Vec;
use deskcore::desk::{Desk as Screen, Effect, Focus};
use deskcore::server::{Client, Need};
use surfabi::proto::{Interface, Request};
use uikit::layout::FixedAdvance;
use uikit::widget::{Layout, ROOT, Widget};
use uikit::{Frame, Window};

fn frame(title: &str, w: u16, h: u16, label: &str) -> Frame {
    let mut win = Window::new(title, w, h);
    let button = Widget::Button {
        text: label.into(),
        action: None,
    };
    win.put(1, ROOT, Layout::FIT, button).unwrap();
    win.commit(&FixedAdvance)
}

/// Makes `calls` on `client`, the first with the pool's handle when `pool`.
fn serve(client: &mut Client, screen: &mut Screen, calls: &[Vec<u8>], pool: bool) -> Vec<Need> {
    let mut needs = Vec::new();
    for (n, call) in calls.iter().enumerate() {
        assert!(call.len() <= kabi::MAX_MESSAGE);
        let got = client.handle(screen, call, pool && n == 0).unwrap();
        needs.extend(got);
    }
    needs
}

#[test]
fn a_window_opens_shows_new_pictures_and_closes() {
    let mut screen = Screen::new(1280, 800);
    let mut client = Client::new(7, "notes-window");
    let mut d = Desk::new();
    // The registry's globals come first: a greeting, not a restart.
    let hello = client.take_events(8192);
    assert_eq!(d.told(&hello), []);
    let Err(open) = d.frame(1, &frame("Notes", 320, 200, "Go")) else {
        panic!("a first frame opens a window");
    };
    assert_eq!(open.pool_bytes, 4096 + 2 * 320 * 200 * 4);
    assert_eq!(open.target.offset, 4096);
    let needs = serve(&mut client, &mut screen, &open.calls, true);
    let [
        Need::MapPool { pool, size },
        Need::Show { window, buffer, .. },
    ] = needs[..]
    else {
        panic!("{needs:?}");
    };
    assert_eq!(
        (size, buffer.offset, buffer.width),
        (open.pool_bytes, 4096, 320)
    );
    client.pool_mapped(pool);
    assert_eq!(screen.window(window).unwrap().title, "Notes");
    // The next frame goes to the other buffer, with its damage.
    let Ok(show) = d.frame(1, &frame("Notes", 320, 200, "Go on")) else {
        panic!("an open window takes new pictures");
    };
    assert_eq!(show.target.offset, 4096 + 320 * 200 * 4);
    assert!(!show.damage.is_empty());
    let needs = serve(&mut client, &mut screen, &show.calls, false);
    assert!(
        matches!(needs[..], [Need::Show { buffer, .. }] if buffer.offset == show.target.offset)
    );
    // The focus reaches the app (the app nap's use), and its loss too: a
    // window that has it never naps, one that lost it may. Each is told once.
    client.take_events(8192);
    client.apply(&[Effect::Focus(Focus::Panel)]);
    client.take_events(8192);
    client.apply(&[Effect::Focus(Focus::Window(window))]);
    assert_eq!(d.told(&client.take_events(8192)), [Told::Focus(1)]);
    client.apply(&[Effect::Focus(Focus::Window(window))]);
    assert!(d.told(&client.take_events(8192)).is_empty());
    client.apply(&[Effect::Focus(Focus::Panel)]);
    assert_eq!(d.told(&client.take_events(8192)), [Told::Blur(1)]);
    client.apply(&[Effect::Focus(Focus::Panel)]);
    assert!(d.told(&client.take_events(8192)).is_empty());
    // The user asks to close it; the app's close ends it on the desk.
    client.apply(&[Effect::Close { window }]);
    assert_eq!(d.told(&client.take_events(8192)), [Told::Close(1)]);
    let needs = serve(&mut client, &mut screen, &[d.closed(1)], false);
    assert_eq!(needs, [Need::Closed { window }]);
    assert!(d.windows().is_empty() && screen.window(window).is_none());
    // The desktop's theme reaches the app by name, and is no new greeting.
    client.theme("light");
    assert_eq!(
        d.told(&client.take_events(8192)),
        [Told::Theme(String::from("light"))]
    );
    // The whole appearance is no greeting either, and replaces the theme's name
    // when the same reply carries both.
    let look = "kai-appearance 1
theme = light
text_size = 150
legible = on
";
    client.look(look);
    assert_eq!(
        d.told(&client.take_events(8192)),
        [Told::Look(String::from(look))]
    );
    client.theme("light");
    client.look(look);
    assert_eq!(
        d.told(&client.take_events(8192)),
        [Told::Look(String::from(look))]
    );
    // Another desktop's greeting is a restart.
    let again = Client::new(8, "notes-window").take_events(8192);
    assert_eq!(d.told(&again), [Told::Restarted]);
}

#[test]
fn a_late_modifiers_message_never_changes_the_keys_already_in_the_ring() {
    let mut screen = Screen::new(1280, 800);
    let mut client = Client::new(7, "editor");
    let mut d = Desk::new();
    d.told(&client.take_events(8192));
    let Err(open) = d.frame(1, &frame("Editor", 320, 200, "Go")) else {
        panic!("a first frame opens a window");
    };
    let needs = serve(&mut client, &mut screen, &open.calls, true);
    let [Need::MapPool { pool, .. }, Need::Show { window, .. }] = needs[..] else {
        panic!("{needs:?}");
    };
    client.pool_mapped(pool);
    client.take_events(8192);
    // Ctrl-B, as `desktop` hands it over: each key into the ring, and Ctrl's
    // press and release as `seat.modifiers` messages too.
    let key = |usage, down| Effect::Key {
        window,
        usage,
        down,
    };
    // The desk tells every client the modifiers before the key that changed them.
    client.apply(&[
        Effect::Modifiers(2),
        key(0xE0, true),
        key(0x05, true),
        key(0x05, false),
        Effect::Modifiers(0),
        key(0xE0, false),
    ]);
    let ring: Vec<_> = client.take_posts().into_iter().map(|(_, e)| e).collect();
    assert_eq!(ring.len(), 4);
    // The app reads Ctrl's press from the ring, then is busy while the rest
    // come, and reads both messages, the release last, before the ring's B.
    d.seat_state.input(&ring[0]);
    d.told(&client.take_events(8192));
    let b = d.seat_state.input(&ring[1]);
    let Some(uikit::input::Input::Key { mods, down, .. }) = b else {
        panic!("{b:?}");
    };
    assert!(down && mods.0 & uikit::input::Mods::CTRL != 0, "{mods:?}");
}

#[test]
fn a_new_size_keeps_the_window_and_a_restart_forgets_them() {
    let mut d = Desk::new();
    assert!(d.frame(1, &frame("a", 100, 100, "x")).is_err());
    assert!(d.frame(1, &frame("a", 100, 100, "y")).is_ok());
    // Another size is the same window on a pool of the new size: nothing ends
    // its toplevel.
    let Err(bigger) = d.frame(1, &frame("a", 200, 100, "y")) else {
        panic!("a new size needs a new pool");
    };
    assert_eq!(bigger.pool_bytes, 4096 + 2 * 200 * 100 * 4);
    let is_end = |r: &Request<'_>| matches!(r, Request::ToplevelDestroy);
    assert_eq!(position(&bigger.calls.concat(), is_end), None);
    assert_eq!(d.windows(), [1]);
    d.reset();
    assert!(d.windows().is_empty());
    assert!(d.frame(1, &frame("a", 100, 100, "x")).is_err());
}

/// The desk maximizes the window: it is configured, comphost hears the size,
/// and the same window shows at it, acknowledged, still maximized.
#[test]
fn a_configure_resizes_the_open_window_in_place() {
    let mut screen = Screen::new(1280, 800);
    let mut client = Client::new(7, "notes-window");
    let mut d = Desk::new();
    assert_eq!(d.told(&client.take_events(8192)), []);
    let Err(open) = d.frame(1, &frame("Notes", 320, 200, "Go")) else {
        panic!("a first frame opens a window");
    };
    let needs = serve(&mut client, &mut screen, &open.calls, true);
    let [Need::MapPool { pool, .. }, Need::Show { window, .. }] = needs[..] else {
        panic!("{needs:?}");
    };
    client.pool_mapped(pool);
    client.take_events(8192);
    // As `Desk::toggle_maximize` tells it.
    client.apply(&[Effect::Configure {
        window,
        size: deskcore::geom::Size { w: 896, h: 700 },
        maximized: true,
        activated: true,
    }]);
    assert_eq!(
        d.told(&client.take_events(8192)),
        [Told::Resize {
            window: 1,
            width: 896,
            height: 700
        }]
    );
    let Err(grown) = d.frame(1, &frame("Notes", 896, 700, "Go")) else {
        panic!("a new size needs a new pool");
    };
    let all = grown.calls.concat();
    let acked = |r: &Request<'_>| matches!(r, Request::AckConfigure { .. });
    let committed = |r: &Request<'_>| matches!(r, Request::Commit);
    assert!(position(&all, acked).unwrap() < position(&all, committed).unwrap());
    let needs = serve(&mut client, &mut screen, &grown.calls, true);
    let [
        Need::MapPool { pool, .. },
        Need::Show {
            window: same,
            buffer,
            ..
        },
    ] = needs[..]
    else {
        panic!("{needs:?}");
    };
    client.pool_mapped(pool);
    assert_eq!((same, buffer.width, buffer.height), (window, 896, 700));
    assert_eq!(screen.windows().len(), 1);
    let content = screen.window(window).unwrap().content();
    assert_eq!((content.w, content.h), (896, 700));
    // The next picture goes to the other buffer, and is not acknowledged twice.
    let Ok(show) = d.frame(1, &frame("Notes", 896, 700, "Go on")) else {
        panic!("an open window takes new pictures");
    };
    assert_eq!(position(&show.calls.concat(), acked), None);
}

#[test]
fn requests_split_into_calls_at_message_boundaries() {
    let mut d = Desk::new();
    // A big tree: many buttons.
    let mut win = Window::new("t", 600, 400);
    for n in 1..200 {
        let b = Widget::Button {
            text: alloc::format!("button {n}"),
            action: None,
        };
        win.put(n, ROOT, Layout::FIT, b).unwrap();
    }
    let Err(open) = d.frame(1, &win.commit(&FixedAdvance)) else {
        panic!()
    };
    let all: Vec<u8> = open.calls.concat();
    assert!(open.calls.iter().all(|c| c.len() <= kabi::MAX_MESSAGE));
    assert_eq!(desk::calls(&all).concat(), all);
}

/// A window whose one button runs `action`, holding unsaved changes or not.
fn bound(win: &mut Window, action: Option<&str>, unsaved: bool) -> Frame {
    let button = Widget::Button {
        text: "Save".into(),
        action: action.map(Into::into),
    };
    win.put(1, ROOT, Layout::FIT, button).unwrap();
    win.set_unsaved(unsaved);
    win.commit(&FixedAdvance)
}

#[test]
fn desktop_learns_a_buttons_action_and_the_windows_unsaved_changes() {
    let mut screen = Screen::new(1280, 800);
    let mut client = Client::new(7, "notes-window");
    let mut d = Desk::new();
    client.take_events(8192);
    let mut win = Window::new("Notes", 320, 200);
    let Err(open) = d.frame(1, &bound(&mut win, Some("notes_save"), false)) else {
        panic!("a first frame opens a window");
    };
    let needs = serve(&mut client, &mut screen, &open.calls, true);
    let [Need::MapPool { pool, .. }, Need::Show { window, .. }] = needs[..] else {
        panic!("{needs:?}");
    };
    client.pool_mapped(pool);
    let button = crate::surface::wire_id(1);
    assert_eq!(client.bound_action(window, button), Some("notes_save"));
    assert!(!client.unsaved(window));
    // An edit: the app says it holds changes; the binding is not sent again.
    let Ok(show) = d.frame(1, &bound(&mut win, Some("notes_save"), true)) else {
        panic!("an open window takes new pictures");
    };
    serve(&mut client, &mut screen, &show.calls, false);
    assert!(client.unsaved(window));
    assert_eq!(client.bound_action(window, button), Some("notes_save"));
    // Saved, and the button runs nothing declared any more.
    let Ok(show) = d.frame(1, &bound(&mut win, None, false)) else {
        panic!("an open window takes new pictures");
    };
    serve(&mut client, &mut screen, &show.calls, false);
    assert!(!client.unsaved(window));
    assert_eq!(client.bound_action(window, button), None);
}

#[test]
fn desktop_learns_a_private_window_before_its_contents() {
    let mut screen = Screen::new(1280, 800);
    let mut client = Client::new(7, "settings-window");
    let mut d = Desk::new();
    client.take_events(8192);
    let mut win = Window::new("Settings", 320, 200);
    win.set_agent_private(true);
    let first = bound(&mut win, None, false);
    let Err(open) = d.frame(1, &first) else {
        panic!("a first frame opens a window");
    };
    // The flag comes before the tree: no message holds the contents first.
    let all: Vec<u8> = open.calls.concat();
    let tree = crate::surface::tree_update(&first).encode();
    let flag = position(&all, |m| m == &Request::SetAgentPrivate(true)).expect("the flag");
    let tree = position(&all, |m| m == &Request::TreeUpdate(&tree)).expect("the tree");
    assert!(flag < tree, "flag is message {flag}, tree {tree}");
    let needs = serve(&mut client, &mut screen, &open.calls, true);
    let [Need::MapPool { pool, .. }, Need::Show { window, .. }] = needs[..] else {
        panic!("{needs:?}");
    };
    client.pool_mapped(pool);
    assert!(client.agent_private(window));
    // Shared again: told once, not on every frame.
    win.set_agent_private(false);
    let Ok(show) = d.frame(1, &bound(&mut win, None, false)) else {
        panic!("an open window takes new pictures");
    };
    serve(&mut client, &mut screen, &show.calls, false);
    assert!(!client.agent_private(window));
    let Ok(show) = d.frame(1, &bound(&mut win, None, false)) else {
        panic!("an open window takes new pictures");
    };
    let shared = |m: &Request<'_>| m == &Request::SetAgentPrivate(false);
    assert_eq!(position(&show.calls.concat(), shared), None);
}

/// The index of the first message in `calls` that `is` picks, as `desktop`
/// would read it on whichever object it went to.
fn position(calls: &[u8], is: impl Fn(&Request<'_>) -> bool) -> Option<usize> {
    let mut rest = calls;
    let mut index = 0;
    while !rest.is_empty() {
        let (header, args, after) = surfabi::wire::split(rest).ok()?;
        let picked = INTERFACES.iter().any(|&interface| {
            Request::decode(interface, header.opcode, args).is_ok_and(|m| {
                m.encode(header.object)
                    .is_ok_and(|bytes| bytes.len() == header.size as usize)
                    && is(&m)
            })
        });
        if picked {
            return Some(index);
        }
        (rest, index) = (after, index + 1);
    }
    None
}

const INTERFACES: [Interface; 3] = [Interface::Toplevel, Interface::A11y, Interface::Surface];

/// A client told 1.25x opens its window with buffers 1.25 times as big,
/// declares the scale before the first buffer, and `desktop` lays out the
/// window at its logical size. A desktop at 1x says nothing and nothing
/// changes; a new desktop at 1x puts the client back to 1x.
#[test]
fn a_client_told_the_scale_draws_at_it_and_the_desk_sizes_the_window_in_logical_px() {
    let mut screen = Screen::new(1280, 800);
    let mut client = Client::new(7, "notes-window");
    client.scale(150);
    let mut d = Desk::new();
    assert_eq!(d.told(&client.take_events(8192)), []);
    assert_eq!(d.scale(), 150);
    let Err(open) = d.frame(1, &frame("Notes", 320, 200, "Go")) else {
        panic!("a first frame opens a window");
    };
    // 320x200 logical at 1.25x: 400x250 px.
    assert_eq!(open.pool_bytes, 4096 + 2 * 400 * 250 * 4);
    assert_eq!((open.target.width, open.target.height), (400, 250));
    let needs = serve(&mut client, &mut screen, &open.calls, true);
    let [
        Need::MapPool { pool, .. },
        Need::Show {
            window,
            buffer,
            scale,
        },
    ] = needs[..]
    else {
        panic!("{needs:?}");
    };
    assert_eq!((buffer.width, buffer.height, scale), (400, 250, 150));
    client.pool_mapped(pool);
    let content = screen.window(window).unwrap().content();
    assert_eq!((content.w, content.h), (320, 200));
    // A new picture goes to the other buffer, damage in buffer px.
    let Ok(show) = d.frame(1, &frame("Notes", 320, 200, "Go on")) else {
        panic!("an open window takes new pictures");
    };
    assert_eq!((show.target.width, show.target.height), (400, 250));
    assert!(
        show.damage
            .iter()
            .all(|r| r.x + r.w <= 400 && r.y + r.h <= 250)
    );
    // The scale changing under an open window is told to the app; a new
    // desktop at 1x (a greeting, no scale) puts it back.
    client.take_events(8192);
    client.scale(180);
    assert_eq!(d.told(&client.take_events(8192)), [Told::Scale]);
    assert_eq!(d.scale(), 180);
    let Err(reopened) = d.frame(1, &frame("Notes", 320, 200, "Go")) else {
        panic!("a window at another scale opens again");
    };
    assert_eq!((reopened.target.width, reopened.target.height), (480, 300));
    let restarted = Client::new(8, "notes-window").take_events(8192);
    assert_eq!(d.told(&restarted), [Told::Restarted]);
    assert_eq!(d.scale(), 120);
    // A scale no surface may take is not drawn at.
    client.scale(9_999);
    assert!(d.told(&client.take_events(8192)).is_empty());
    assert_eq!(d.scale(), 120);
}

/// H3-26: `desktop` forgot the connection while nothing of the app's was on
/// the desk, and comphost, which polls only while a window is open, never
/// heard. It asks before it opens: the greeting comes then, this side starts
/// again, and the window opens once.
#[test]
fn a_show_after_desktop_forgot_the_connection_opens_one_window() {
    let mut screen = Screen::new(1280, 800);
    let mut client = Client::new(7, "notes-window");
    let mut d = Desk::new();
    assert!(d.ask_before_open(), "no greeting yet");
    assert_eq!(
        d.told_before_open(&client.take_events(8192)),
        (Vec::new(), false)
    );
    let Err(open) = d.frame(1, &frame("Notes", 320, 200, "Go")) else {
        panic!("a first frame opens a window");
    };
    let needs = serve(&mut client, &mut screen, &open.calls, true);
    let Some(Need::MapPool { pool, .. }) = needs.first().copied() else {
        panic!("{needs:?}");
    };
    client.pool_mapped(pool);
    assert!(!d.ask_before_open(), "a window is open, so comphost polls");
    // The person closes it: comphost hides it and stops polling.
    serve(&mut client, &mut screen, &[d.closed(1)], false);
    assert!(d.ask_before_open());
    // `desktop` forgets the connection: a new desk, a new client for the pid.
    let mut screen = Screen::new(1280, 800);
    let mut client = Client::new(7, "notes-window");
    // The show's empty call first: its reply is the new greeting.
    serve(&mut client, &mut screen, &[Vec::new()], false);
    let (told, anew) = d.told_before_open(&client.take_events(8192));
    assert!(anew && !told.contains(&Told::Restarted), "{told:?}");
    let Err(open) = d.frame(1, &frame("Notes", 320, 200, "Go")) else {
        panic!("the show opens the window again");
    };
    let needs = serve(&mut client, &mut screen, &open.calls, true);
    let Some(Need::MapPool { pool, .. }) = needs.first().copied() else {
        panic!("{needs:?}");
    };
    client.pool_mapped(pool);
    // The open's reply is no greeting: nothing reopens the window.
    assert!(!d.told(&client.take_events(8192)).contains(&Told::Restarted));
    assert_eq!(client.windows().count(), 1);
    assert_eq!(screen.windows().len(), 1);
}

/// H3-27: a window opened and closed many times (an app hidden and shown, or
/// resized) costs `desktop`'s connection nothing: its pool, surface and a11y
/// end with it, so the 340th open is not refused for a full table.
#[test]
fn opening_and_closing_a_window_for_ever_never_fills_the_connection() {
    let mut screen = Screen::new(1280, 800);
    let mut client = Client::new(7, "notes-window");
    let mut d = Desk::new();
    d.told(&client.take_events(8192));
    for round in 0..1100 {
        let Err(open) = d.frame(1, &frame("Notes", 320, 200, "Go")) else {
            panic!("round {round}: a closed window opens anew");
        };
        let needs = serve(&mut client, &mut screen, &open.calls, true);
        let Some(Need::MapPool { pool, .. }) = needs.first().copied() else {
            panic!("round {round}: {needs:?}");
        };
        client.pool_mapped(pool);
        let needs = serve(&mut client, &mut screen, &[d.closed(1)], false);
        assert!(
            matches!(needs[..], [Need::Closed { .. }]),
            "round {round}: {needs:?}"
        );
        // `desktop` lets an unused pool go (`pools::after_closed`).
        client.pool_gone(pool);
        client.take_events(8192);
    }
    assert_eq!(client.windows().count(), 0);
    assert!(screen.windows().is_empty());
}

/// A window bigger than any buffer `desktop` takes: its buffers are cut to the
/// most a window may be, never past a u32 (bug hunt 2, H2-11). Before, these
/// sizes overflowed `w * h * 4` and `BUFFERS * ...` and aborted comphost.
#[test]
fn a_window_too_big_for_a_buffer_is_cut_to_the_largest() {
    assert_eq!(desk::MAX_BUFFER_PX, deskcore::server::MAX_BUFFER_PX);
    for (w, h) in [(32768, 32768), (65535, 8193), (65535, 65535)] {
        let mut d = Desk::new();
        let Err(open) = d.frame(1, &frame("x", w, h, "Go")) else {
            panic!("a first picture opens a window");
        };
        let side = u32::from(desk::MAX_WINDOW_PX);
        assert_eq!(open.target.width, side.min(u32::from(w)));
        assert_eq!(open.target.height, side.min(u32::from(h)));
        assert!(open.pool_bytes > 2 * open.target.stride * open.target.height);
    }
}

/// H3-26 (review follow-up): a poll's reply, not an open's, carries a new
/// desktop's greeting while every window is hidden (a pending effect keeps
/// comphost polling). comphost's `reopen` resets the desk then, though it has
/// no frames to show, so the next open binds the seat on the new desktop and
/// the window hears its focus there.
#[test]
fn a_restart_heard_with_every_window_hidden_binds_the_seat_again() {
    let mut screen = Screen::new(1280, 800);
    let mut client = Client::new(7, "notes-window");
    let mut d = Desk::new();
    assert!(d.told(&client.take_events(8192)).is_empty());
    let Err(open) = d.frame(1, &frame("Notes", 320, 200, "Go")) else {
        panic!("a first frame opens a window");
    };
    let needs = serve(&mut client, &mut screen, &open.calls, true);
    let Some(Need::MapPool { pool, .. }) = needs.first().copied() else {
        panic!("{needs:?}");
    };
    client.pool_mapped(pool);
    serve(&mut client, &mut screen, &[d.closed(1)], false);
    assert!(d.windows().is_empty());
    // A new desktop; the poll's empty call is answered with its greeting.
    let mut screen = Screen::new(1280, 800);
    let mut client = Client::new(7, "notes-window");
    serve(&mut client, &mut screen, &[Vec::new()], false);
    assert!(d.told(&client.take_events(8192)).contains(&Told::Restarted));
    // What comphost's `reopen` does before its empty-frames return.
    d.reset();
    let Err(open) = d.frame(1, &frame("Notes", 320, 200, "Go")) else {
        panic!("the show opens the window again");
    };
    let needs = serve(&mut client, &mut screen, &open.calls, true);
    let [Need::MapPool { pool, .. }, Need::Show { window, .. }] = needs[..] else {
        panic!("{needs:?}");
    };
    client.pool_mapped(pool);
    client.take_events(8192);
    client.apply(&[Effect::Focus(Focus::Panel)]);
    client.take_events(8192);
    client.apply(&[Effect::Focus(Focus::Window(window))]);
    assert_eq!(d.told(&client.take_events(8192)), [Told::Focus(1)]);
}
