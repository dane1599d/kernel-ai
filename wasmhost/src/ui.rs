//! `kai:ui@0.1.0` for `lifecycle 2` (ADR 0005 section 4): `view` served by a
//! `uikit::Ui` the instance owns, and `input` delivered to the app's `on-ui`.
//! A committed frame is kept as an [`Update`] until comphost takes it, so no
//! pixels and no window state enter the app's memory. Text is measured with
//! the measure comphost sets (`gfx2d`'s, through `uipaint`), or `uikit`'s
//! `FixedAdvance` until it does.

use crate::canonical::CoreInstance;
use crate::instance::{BYTES_PER_FUEL, HostState, READ_FUEL, WEIGHT_FUEL, charge};
use crate::link::WitFunc;
use crate::tables;
use crate::uival::{self, bool_of, layout, str_of, u16_of, u32_of, widget};
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use appabi::{Core, Guest, Trap, Val};
use livecore::{Fault, Reason};
use uikit::a11y::Action;
use uikit::geom::Rect;
use uikit::input::Input;
use uikit::layout::{FixedAdvance, Measure};
use uikit::widget::{UiError, UiEvent, Value, Widget};
use uikit::{ActError, Frame, Ui};
use wasmi::{Caller, Error, Extern};

/// The interface whose functions this module serves.
pub(crate) const VIEW: &str = "kai:ui/view";
/// The export events go to.
pub(crate) const INPUT: &str = "kai:ui/input";

/// Most updates kept for comphost; a window's frames coalesce, so this is a
/// window's worth plus its close.
pub const MAX_UPDATES: usize = 2 * uikit::MAX_WINDOWS;

/// What comphost shows next.
#[derive(Clone, Debug, PartialEq)]
pub enum Update {
    /// Everything committed since the window's last update, as one frame.
    Frame { window: u32, frame: Frame },
    /// The app closed the window.
    Closed(u32),
    /// A code view (`kai:code`) shows this many rows and cells now, or showed for
    /// the first time. The app is told in a call of its own
    /// ([`CoreInstance::code_size`]), since it cannot be told while it commits.
    CodeSize {
        window: u32,
        node: u32,
        rows: u16,
        cells: u16,
    },
}

/// An instance's windows and the updates comphost has not taken.
#[derive(Default)]
pub(crate) struct UiHost {
    pub(crate) ui: Ui,
    pub(crate) updates: Vec<Update>,
    /// What comphost should log about the windows (`uikit`'s notes).
    pub(crate) notes: Vec<String>,
    /// What each code view showed when last told, by (window, node).
    sizes: alloc::collections::BTreeMap<(u32, u32), (u16, u16)>,
    measure: Option<Box<dyn Measure>>,
    /// Whether the app may keep a window from the agent (`set-agent-private`):
    /// only one the system image grants it, as comphost says.
    pub(crate) may_be_private: bool,
    /// Fuel the commits since `view` last set it to 0 cost ([`commit_fuel`]),
    /// for `view` to charge to the guest's call.
    pub(crate) work: u64,
}

/// The measure the windows are laid out with.
fn measure(m: &Option<Box<dyn Measure>>) -> &dyn Measure {
    m.as_deref().unwrap_or(&FixedAdvance)
}

/// What a commit of `w` costs in fuel: everything it weighs and its title,
/// each laid out, painted, described and copied ([`WEIGHT_FUEL`]).
fn commit_fuel(w: &uikit::Window) -> u64 {
    let bytes = w.tree().bytes().saturating_add(w.title().len());
    (bytes as u64).saturating_mul(WEIGHT_FUEL)
}

impl UiHost {
    /// Keeps `frame`, merged into the window's pending frame if there is one: its
    /// damage joins the earlier damage, as one box past `MAX_DAMAGE`.
    fn shown(&mut self, window: u32, mut frame: Frame) {
        let pending = self.updates.iter_mut().find_map(|u| match u {
            Update::Frame { window: w, frame } if *w == window => Some(frame),
            _ => None,
        });
        if let Some(old) = pending {
            let mut damage = core::mem::take(&mut old.damage);
            damage.append(&mut frame.damage);
            frame.damage = merged(damage, frame.size);
            *old = frame;
            return;
        }
        self.updates.push(Update::Frame { window, frame });
    }

    /// Lays out and paints `window`, and keeps its frame for comphost.
    fn commit(&mut self, window: u32) -> Result<(), UiError> {
        let m = measure(&self.measure);
        let w = self.ui.window(window)?;
        self.work = self.work.saturating_add(commit_fuel(w));
        let frame = w.commit(m);
        for &(node, rows, cells) in &frame.code_sizes {
            self.sized(window, node, rows, cells);
        }
        self.shown(window, frame);
        Ok(())
    }

    /// Commits `window` if input changed what uikit itself holds (a field's
    /// text, a caret, hover, focus) and the app did not commit since: an app
    /// that takes a typed key without sending a tree (the Terminal's input
    /// line: "the field already shows it") would otherwise never show it.
    fn commit_if_changed(&mut self, window: u32) {
        if self.ui.window(window).is_ok_and(|w| w.needs_frame()) {
            let _ = self.commit(window);
        }
    }

    fn closed(&mut self, window: u32) {
        self.updates.retain(|u| {
            !matches!(
                u,
                Update::Frame { window: w, .. } | Update::CodeSize { window: w, .. } if *w == window
            )
        });
        self.sizes.retain(|(w, _), _| *w != window);
        self.updates.push(Update::Closed(window));
    }

    /// Notes what a code view shows, as an update when it changed; a newer size
    /// for the same view replaces one comphost has not taken.
    fn sized(&mut self, window: u32, node: u32, rows: u16, cells: u16) {
        if self.sizes.insert((window, node), (rows, cells)) == Some((rows, cells)) {
            return;
        }
        self.updates.retain(|u| {
            !matches!(
                u,
                Update::CodeSize { window: w, node: n, .. } if (*w, *n) == (window, node)
            )
        });
        self.updates.push(Update::CodeSize {
            window,
            node,
            rows,
            cells,
        });
    }
}

/// `damage` cut to the window, as one box when there are too many rectangles.
fn merged(damage: Vec<Rect>, (w, h): (i32, i32)) -> Vec<Rect> {
    let window = Rect::new(0, 0, w, h);
    let damage: Vec<Rect> = damage
        .iter()
        .map(|d| window.intersect(d))
        .filter(|d| !d.is_empty())
        .collect();
    if damage.len() <= uikit::window::MAX_DAMAGE {
        return damage;
    }
    let all = damage.iter().skip(1).fold(damage[0], |a, d| a.union(d));
    vec![all]
}

/// The guest seen from inside a host function: its memory, for lifting the
/// arguments and storing the result.
pub(crate) struct InCall<'a, 'b> {
    pub(crate) caller: &'a mut Caller<'b, HostState>,
    /// What reading the guest's memory has cost so far, in fuel, for the host
    /// function to [`charge`]: one lift reads at most `appabi::MAX_LIFT_UNITS`,
    /// but the guest can call again and again.
    pub(crate) fuel: u64,
}

impl<'a, 'b> InCall<'a, 'b> {
    pub(crate) fn new(caller: &'a mut Caller<'b, HostState>) -> Self {
        Self { caller, fuel: 0 }
    }

    fn memory(&self) -> Result<wasmi::Memory, Trap> {
        self.caller
            .get_export("memory")
            .and_then(Extern::into_memory)
            .ok_or_else(|| Trap("no memory".into()))
    }
}

impl Guest for InCall<'_, '_> {
    fn read(&mut self, at: u32, len: u32) -> Result<Vec<u8>, Trap> {
        self.fuel = self
            .fuel
            .saturating_add(READ_FUEL + u64::from(len) / BYTES_PER_FUEL);
        let start = at as usize;
        let end = start
            .checked_add(len as usize)
            .ok_or_else(|| Trap("read past memory".into()))?;
        self.memory()?
            .data(&*self.caller)
            .get(start..end)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| Trap("read past memory".into()))
    }

    fn write(&mut self, at: u32, bytes: &[u8]) -> Result<(), Trap> {
        self.memory()?
            .write(&mut *self.caller, at as usize, bytes)
            .map_err(|_| Trap("write past memory".into()))
    }

    fn realloc(&mut self, _: u32, _: u32, _: u32, _: u32) -> Result<u32, Trap> {
        Err(Trap("kai:ui/view returns nothing that needs memory".into()))
    }

    fn call(&mut self, export: &str, _: &[Core]) -> Result<Vec<Core>, Trap> {
        Err(Trap(format!("no calls into the guest from {export}")))
    }

    fn has_export(&mut self, _: &str) -> bool {
        false
    }

    fn rep(&mut self, _: u32) -> Result<u32, Trap> {
        Err(Trap("kai:ui has no resources".into()))
    }
}

pub(crate) fn core_of(v: &wasmi::Val) -> Result<Core, Error> {
    Ok(match v {
        wasmi::Val::I32(v) => Core::I32(*v),
        wasmi::Val::I64(v) => Core::I64(*v),
        wasmi::Val::F32(v) => Core::F32((*v).into()),
        wasmi::Val::F64(v) => Core::F64((*v).into()),
        _ => return Err(Error::new("a parameter outside the core types")),
    })
}

/// One `kai:ui/view` call: lifts the arguments, runs it on the instance's
/// `Ui`, and stores the result where the guest asked.
pub(crate) fn view(
    mut caller: Caller<'_, HostState>,
    entry: &'static WitFunc,
    params: &[wasmi::Val],
) -> Result<(), Error> {
    let core = params.iter().map(core_of).collect::<Result<Vec<_>, _>>()?;
    let func = entry.func(String::new());
    let mut guest = InCall::new(&mut caller);
    let (args, ret) = appabi::lift_args(&mut guest, &func, &core).map_err(|t| Error::new(t.0))?;
    // The host's work is the guest's call's, in fuel: the lift, then what the
    // call did with it (a commit lays the whole window out again).
    let lifted = guest.fuel;
    charge(guest.caller, lifted)?;
    let host = &mut guest.caller.data_mut().ui;
    host.work = 0;
    let result = run_in(host, entry.interface, entry.name, &args)
        .map_err(|why| Error::new(format!("{VIEW} {}: {why}", entry.name)))?;
    let work = core::mem::take(&mut guest.caller.data_mut().ui.work);
    charge(guest.caller, work)?;
    let value = match result {
        Ok(Some(id)) => Val::Result(Ok(Some(Box::new(Val::U32(id))))),
        Ok(None) => Val::Result(Ok(None)),
        Err(e) => Val::Result(Err(Some(Box::new(Val::Enum(e as u32))))),
    };
    let (Some(ty), Some(at)) = (func.result.as_ref(), ret) else {
        return Err(Error::new("a kai:ui/view result with nowhere to go"));
    };
    appabi::store_result(&mut guest, &value, ty, at).map_err(|t| Error::new(t.0))
}

/// The call itself: `Ok(Ok(id))` for `open`, `Ok(Ok(None))` for the rest, the
/// app's error, or why its arguments make no sense (a trap).
#[cfg(test)]
pub(crate) fn run(
    host: &mut UiHost,
    name: &str,
    args: &[Val],
) -> Result<Result<Option<u32>, UiError>, String> {
    run_in(host, VIEW, name, args)
}

/// [`run`] for a function of `interface`: `kai:ui/view` or `kai:code/code`, whose
/// `put` takes a code view.
pub(crate) fn run_in(
    host: &mut UiHost,
    interface: &str,
    name: &str,
    args: &[Val],
) -> Result<Result<Option<u32>, UiError>, String> {
    if host.updates.len() >= MAX_UPDATES {
        return Err("too many window updates before comphost took them".into());
    }
    if name == "open" {
        let title = str_of(args.first())?;
        let (w, h) = (u16_of(args.get(1))?, u16_of(args.get(2))?);
        if w.max(h) > crate::desk::MAX_WINDOW_PX {
            return Ok(Err(UiError::TooBig));
        }
        return Ok(host.ui.open(&title, w, h).map(Some));
    }
    let window = u32_of(args.first())?;
    let node = || u32_of(args.get(1));
    let done = match name {
        "set-title" => {
            let title = str_of(args.get(1))?;
            host.ui.window(window).map(|w| w.set_title(&title))
        }
        "put" => {
            let (node, parent) = (node()?, u32_of(args.get(2))?);
            // `kai:code/code.put` takes a code view where `view.put` takes a widget.
            let widget = if interface == crate::code::CODE {
                Widget::Code(uival::code_view(args.get(4))?)
            } else {
                widget(args.get(4))?
            };
            let layout = layout(args.get(3))?;
            host.ui
                .window(window)
                .and_then(|w| w.put(node, parent, layout, widget))
        }
        "remove" => {
            let node = node()?;
            host.ui.window(window).and_then(|w| w.remove(node))
        }
        "focus" => {
            let node = node()?;
            host.ui.window(window).and_then(|w| w.focus(node))
        }
        "commit" => host.commit(window),
        "close" => host.ui.close(window).map(|()| host.closed(window)),
        "set-unsaved" => {
            let unsaved = bool_of(args.get(1))?;
            host.ui.window(window).map(|w| w.set_unsaved(unsaved))
        }
        "set-agent-private" => {
            let private = bool_of(args.get(1))?;
            if !host.may_be_private {
                return Err("set-agent-private needs the system image's grant".into());
            }
            host.ui.window(window).map(|w| w.set_agent_private(private))
        }
        other => return Err(format!("{other} is not a view function")),
    };
    Ok(done.map(|()| None))
}

/// Why the agent's action did not reach the app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActRefused {
    NoWindow,
    Node(ActError),
}

impl CoreInstance {
    /// Lays the app's windows out with `measure` from now on: the fonts
    /// comphost draws with.
    pub fn set_measure(&mut self, measure: Box<dyn Measure>) {
        self.store.data_mut().ui.measure = Some(measure);
    }

    /// Lays every window out again with the measure now set (the type changed),
    /// paints each whole (its frame's damage is the whole window: the same box
    /// holds text in another size) and keeps the frames for comphost.
    pub fn ui_relayout(&mut self) {
        let host = &mut self.store.data_mut().ui;
        let windows: Vec<u32> = host.ui.ids().collect();
        for window in windows {
            if let Ok(w) = host.ui.window(window) {
                w.repaint_all();
            }
            // Cannot fail for an id the windows list just gave, but a later
            // error is a note comphost logs, never lost.
            if let Err(why) = host.commit(window) {
                host.notes.push(format!(
                    "window {window} could not be laid out again: {why:?}"
                ));
            }
        }
    }

    /// `desktop` configured `window` to `width` by `height` logical px (a
    /// maximize, a restore, an edge drag): the tree lays out again at that
    /// size and its whole picture is kept for comphost. The app is not asked
    /// anything: its tree is retained and uikit lays it out, so a layout of
    /// `fill` nodes follows the window; only a code view's grid is told to the
    /// app afterwards, as for any commit. A window the app has closed is
    /// ignored; the size is as `view.open` bounds it.
    pub fn ui_resize(&mut self, window: u32, width: u16, height: u16) {
        let host = &mut self.store.data_mut().ui;
        let Ok(w) = host.ui.window(window) else {
            return;
        };
        w.resize(width.max(1), height.max(1));
        if let Err(why) = host.commit(window) {
            host.notes
                .push(format!("window {window} could not be resized: {why:?}"));
        }
    }

    /// Lets the app keep its windows from the agent (`set-agent-private`), for
    /// an app the system image grants it, never from its own manifest. Without
    /// it, the call traps.
    pub fn allow_agent_private(&mut self, allowed: bool) {
        self.store.data_mut().ui.may_be_private = allowed;
    }

    /// What comphost should log about the app's windows, oldest first.
    pub fn take_ui_notes(&mut self) -> Vec<String> {
        core::mem::take(&mut self.store.data_mut().ui.notes)
    }

    /// What comphost shows next, oldest first; taking them empties the list.
    pub fn take_ui(&mut self) -> Vec<Update> {
        core::mem::take(&mut self.store.data_mut().ui.updates)
    }

    /// The windows the app has open.
    pub fn ui_windows(&self) -> Vec<u32> {
        self.store.data().ui.ui.ids().collect()
    }

    /// Routes one input to a window and gives the app what it caused. Input for
    /// a window the app has closed is dropped.
    pub fn ui_input(&mut self, window: u32, input: Input) -> Result<(), Fault> {
        let host = &mut self.store.data_mut().ui;
        let m = measure(&host.measure);
        let events = host.ui.window(window).map(|w| {
            let events = w.input(input, m);
            (events, w.take_notes())
        });
        let Ok((events, notes)) = events else {
            return Ok(());
        };
        host.notes.extend(notes);
        let result = self.ui_events_user(window, &events);
        // What the input changed in the window shows, whether or not the app
        // committed (the founder's VirtualBox test, 2026-11-14: typed text
        // never drew in the Terminal's input line).
        self.store.data_mut().ui.commit_if_changed(window);
        result
    }

    /// As [`CoreInstance::ui_events`], for events a person caused with a real key
    /// or click: while the app handles them, a granted import can tell they are
    /// the person's (`HostState::user_input`). [`CoreInstance::ui_input`] is this
    /// for the input comphost routes from desktop; the agent's `ui_act` and every
    /// other source go through `ui_events`, so they are never taken for a
    /// person's.
    pub fn ui_events_user(&mut self, window: u32, events: &[UiEvent]) -> Result<(), Fault> {
        self.store.data_mut().user_input = true;
        let result = self.ui_events(window, events);
        self.store.data_mut().user_input = false;
        result
    }

    /// The agent's AccessKit action on a node, which reaches the app as the same
    /// events a user's input would.
    pub fn ui_act(
        &mut self,
        window: u32,
        node: u32,
        action: Action,
        value: Option<Value>,
    ) -> Result<Result<(), ActRefused>, Fault> {
        let host = &mut self.store.data_mut().ui;
        let m = measure(&host.measure);
        let acted = host
            .ui
            .window(window)
            .map(|w| w.act(node, action, value, m));
        let Ok(acted) = acted else {
            return Ok(Err(ActRefused::NoWindow));
        };
        match acted {
            Ok(events) => {
                let result = self.ui_events(window, &events).map(Ok);
                // The agent's typing shows as a person's does.
                self.store.data_mut().ui.commit_if_changed(window);
                result
            }
            Err(e) => Ok(Err(ActRefused::Node(e))),
        }
    }

    /// Gives the app `events` from `window`, one `on-ui` call each. An app that
    /// does not export `kai:ui/input` gets none.
    pub fn ui_events(&mut self, window: u32, events: &[UiEvent]) -> Result<(), Fault> {
        let on_ui = match self.on_ui.clone() {
            Some(export) => {
                let entry = tables::EXPORTS
                    .iter()
                    .find(|f| f.interface == INPUT && f.name == "on-ui")
                    .ok_or_else(|| Fault::new(Reason::Host, "no kai:ui/input table"))?;
                Some(entry.func(export))
            }
            None => None,
        };
        for e in events {
            // A code view's key, click or wheel goes to `kai:code/code-input`.
            let Some(event) = uival::event(window, e) else {
                self.code_event(window, e)?;
                continue;
            };
            if let Some(func) = &on_ui {
                livecore::Instance::call(self, func, &[Val::U32(window), event])?;
            }
        }
        Ok(())
    }
}

/// What the OS tells an app (`kai:app/events`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppEvent {
    /// The app started.
    Started,
    /// The effect with this ticket finished: its result or why not.
    EffectDone {
        ticket: u32,
        outcome: Result<String, String>,
    },
}

impl AppEvent {
    fn val(&self) -> Val {
        match self {
            Self::Started => Val::Variant(0, None),
            Self::EffectDone { ticket, outcome } => {
                let text = |s: &String| Some(Box::new(Val::String(s.clone())));
                let outcome = Val::Result(match outcome {
                    Ok(s) => Ok(text(s)),
                    Err(s) => Err(text(s)),
                });
                let result = Val::Record(vec![Val::U32(*ticket), outcome]);
                Val::Variant(1, Some(Box::new(result)))
            }
        }
    }
}

impl CoreInstance {
    /// Tells the app `event` with one `on-event` call. An app that does not
    /// export `kai:app/events` gets nothing. Run it inside a transaction
    /// ([`livecore::Host::serve_with`]), so what the app does about it, storage
    /// writes and more effects, is kept.
    pub fn deliver_event(&mut self, event: &AppEvent) -> Result<(), Fault> {
        let Some(export) = self.on_event.clone() else {
            return Ok(());
        };
        let entry = tables::EXPORTS
            .iter()
            .find(|f| f.interface == "kai:app/events" && f.name == "on-event")
            .ok_or_else(|| Fault::new(Reason::Host, "no kai:app/events table"))?;
        let func = entry.func(export);
        livecore::Instance::call(self, &func, &[event.val()])?;
        Ok(())
    }
}
