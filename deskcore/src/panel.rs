//! The AI's line (ADR 0005 §8): the `kai>` input in the Kai pane, which is
//! also the launcher. Keys come from [`crate::desk::Desk`]
//! as `PanelKey` while the panel has focus; Enter queues the line for the agent
//! core (the shell), which takes it with a call to `desktop` and reports what it
//! is doing back the same way: calls go one way (ADR 0005 §7), so `desktop`
//! never calls the shell. The state shown on the right is the shell's, never
//! read from reply text.
//!
//! The line [`APPS`] is the launcher's own: it opens the Apps sheet (P4 task 3)
//! in `desktop` and never reaches the shell. What the sheet asks for comes back
//! as a line, [`Panel::send`], so it goes the way a typed one does.

use crate::keymap;
use alloc::collections::VecDeque;
use alloc::string::String;
use termcore::keys::Key;
use termcore::line::{Line, Outcome};

/// The longest line the panel takes, in characters.
pub const MAX_LINE: usize = 400;
/// Requests waiting for the shell, at most: an agent that stopped taking them
/// does not make the panel grow without bound.
pub(crate) const MAX_WAITING: usize = 8;
/// Enter, on the main keys and the keypad.
const ENTER: u16 = 0x28;
const KEYPAD_ENTER: u16 = 0x58;
/// The line that opens the Apps sheet.
pub const APPS: &str = "apps";

/// What the panel shows on its right, as the shell last reported it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// Nothing running: the placeholder and the model's dot.
    Idle,
    /// A request was sent and is being worked on since `since_ms`; Esc stops it.
    Thinking { since_ms: u64 },
    /// A row is running: its call in mono, and what it acts on.
    Acting { call: String, target: String },
    /// Finished: code's result line, with undo offered.
    Done { line: String },
    /// Refused or failed: the reason, under an `error` bar.
    Refused { reason: String },
}

/// What the shell takes from the panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    /// A line typed and sent with Enter.
    Line(String),
    /// Esc while thinking: stop the request in flight.
    Stop,
}

/// How long after an `undo` is queued a Stop on the pane is taken as the
/// same click again (the Stop item covers the held send's undo link).
pub const UNDO_GUARD_MS: u64 = 500;

/// Whether `line` is an `undo`, bare or of an entry: the panel never takes
/// one back, nor lets a newer request push it out.
fn is_undo(line: &str) -> bool {
    let line = line.trim();
    line == "undo" || line.starts_with("undo ")
}

pub struct Panel {
    line: Line,
    pub(crate) state: State,
    focused: bool,
    /// Shift and Ctrl, as held.
    held: keymap::Held,
    /// Caps Lock, as the desk says ([`Panel::set_caps`]).
    caps: bool,
    /// The log entry the done line's undo takes back ([`Panel::set_done`]).
    pub(crate) entry: Option<u64>,
    /// Sends the shell holds before they go, oldest first (`crate::sends`):
    /// apart from `state`, so a new line does not drop them.
    pub(crate) sends: alloc::vec::Vec<crate::sends::HeldSend>,
    /// The state shows what a send came to (`Panel::send_ended`): the held
    /// sends behind it may show in its place.
    pub(crate) send_state: bool,
    waiting: VecDeque<Request>,
    /// [`APPS`] was sent and the sheet has not been opened for it yet.
    apps: bool,
    /// Whether the model is warm, as the shell last said; `None` before it
    /// has said, as with no model.
    ready: Option<bool>,
    /// Esc on a line the shell took: `desktop` interrupts the shell's line.
    interrupt: bool,
    /// Esc with nothing of the panel's running: the focus goes back to the
    /// window it came from ([`Panel::take_leave`]).
    leave: bool,
    /// The running model's name, as the shell said it (`panel model`),
    /// cleaned at the boundary.
    model: Option<String>,
    /// The agents the header names and how each stands, as the shell said
    /// (`panel agents`); none when none shows.
    agents: alloc::vec::Vec<(String, crate::panel_agents::AgentState)>,
    /// When the last `undo` line was queued ([`Panel::send`]): a Stop that
    /// comes within [`UNDO_GUARD_MS`] of it is the same click again, over
    /// the undo link's place, and is ignored.
    undo_at_ms: Option<u64>,
    /// Start's Ask Kai took an Enter that is still held: its repeats and
    /// release are not this input's, so they never send the kept draft.
    enter_held: bool,
}

impl Default for Panel {
    fn default() -> Self {
        Self::new()
    }
}

impl Panel {
    pub fn new() -> Self {
        Self {
            line: Line::new(MAX_LINE),
            state: State::Idle,
            focused: false,
            held: keymap::Held::default(),
            caps: false,
            entry: None,
            sends: alloc::vec::Vec::new(),
            send_state: false,
            waiting: VecDeque::new(),
            apps: false,
            ready: None,
            interrupt: false,
            leave: false,
            model: None,
            agents: alloc::vec::Vec::new(),
            undo_at_ms: None,
            enter_held: false,
        }
    }

    pub fn text(&self) -> &str {
        self.line.text()
    }

    /// The cursor, in characters from the start of the text.
    pub fn cursor(&self) -> usize {
        self.line.cursor()
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    /// Whether the panel has the keyboard: listening, with the ember caret.
    pub fn focused(&self) -> bool {
        self.focused
    }

    /// Focus came to the panel or left it. Modifiers held then are forgotten:
    /// their releases may go elsewhere.
    pub fn set_focus(&mut self, focused: bool) -> bool {
        self.held = keymap::Held::default();
        // The focus coming back (Ask Kai's own move to the pane) keeps it.
        if !focused {
            self.enter_held = false;
        }
        let changed = self.focused != focused;
        self.focused = focused;
        changed
    }

    /// Caps Lock turned on or off (`Effect::Locks`).
    pub fn set_caps(&mut self, caps: bool) {
        self.caps = caps;
    }

    /// The shell's report of what it is doing.
    pub fn set_state(&mut self, state: State) -> bool {
        let changed = self.state != state;
        self.state = state;
        self.entry = None;
        self.send_state = false;
        changed
    }

    /// The running model's name, as the shell said it; true when it changed.
    pub fn set_model(&mut self, name: String) -> bool {
        let changed = self.model.as_deref() != Some(name.as_str());
        self.model = Some(name);
        changed
    }

    /// The agents the header names; true when they changed.
    pub fn set_agents(
        &mut self,
        agents: alloc::vec::Vec<(String, crate::panel_agents::AgentState)>,
    ) -> bool {
        let changed = self.agents != agents;
        self.agents = agents;
        changed
    }

    /// The agents the header names and how each stands.
    pub fn agents(&self) -> &[(String, crate::panel_agents::AgentState)] {
        &self.agents
    }

    /// The running model's name, once the shell said it.
    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }

    /// The shell's report of whether the model is warm; true when it changed.
    pub fn set_ready(&mut self, ready: bool) -> bool {
        let changed = self.ready != Some(ready);
        self.ready = Some(ready);
        changed
    }

    /// Whether the panel says "Kai is getting ready": the shell said the
    /// model is not warm yet.
    pub fn getting_ready(&self) -> bool {
        self.ready == Some(false)
    }

    /// The log entry the done line's undo takes back, with the state that
    /// shows it: the panel draws its undo and show links only with one.
    pub fn set_done(&mut self, state: State, entry: Option<u64>) -> bool {
        let changed = self.set_state(state) || entry.is_some();
        self.entry = entry.filter(|_| matches!(self.state, State::Done { .. }));
        changed
    }

    /// The log entry the done line's undo takes back, if it names one.
    pub fn entry(&self) -> Option<u64> {
        self.entry
    }

    /// A key while the panel has focus, at `now_ms`; true when the panel
    /// changed and needs drawing.
    pub fn key(&mut self, code: u16, down: bool, now_ms: u64) -> bool {
        // A held key's repeats are more downs than ups: a count of them
        // would stay held after the release (#23 of the bug hunt).
        if self.held.key(code, down) {
            return false;
        }
        match code {
            ENTER | KEYPAD_ENTER if self.enter_held => {
                self.enter_held = down;
                return false;
            }
            // Any other key: that Enter is over, wherever its release went.
            _ if down => self.enter_held = false,
            _ if !down => return false,
            _ => {}
        }
        let Some(key) = keymap::key_of(code, self.held.shift(), self.held.ctrl(), self.caps) else {
            return false;
        };
        if key == Key::Esc {
            return self.escape();
        }
        self.apply(key, now_ms)
    }

    /// Follows a desk effect that moves the keys: `Focus` or Start opening
    /// or closing. The pane's input listens while the panel has the focus
    /// and Start does not have it. True when the panel changed.
    pub fn follow_focus(&mut self, effect: &crate::desk::Effect, desk: &crate::desk::Desk) -> bool {
        use crate::desk::{Effect, Focus};
        match *effect {
            Effect::Focus(focus) => {
                let start = desk.start().is_some();
                self.set_focus(focus == Focus::Panel && !start)
            }
            Effect::Start(open) => self.set_focus(desk.focus() == Focus::Panel && !open),
            _ => false,
        }
    }

    /// Start's Ask Kai sent a line with an Enter still held: the panel
    /// drops that Enter's repeats and its release.
    pub fn hold_enter(&mut self) {
        self.enter_held = true;
    }

    /// The pane's send item, clicked: exactly Esc while Kai thinks (it is
    /// Stop then), else Enter.
    pub fn send_item(&mut self, now_ms: u64) -> bool {
        match self.state {
            // The Stop item lies where a held send's undo was drawn: a click
            // just after the undo is the same person's second click on it.
            State::Thinking { .. }
                if self
                    .undo_at_ms
                    .is_some_and(|at| now_ms.saturating_sub(at) < UNDO_GUARD_MS) =>
            {
                false
            }
            State::Thinking { .. } => self.escape(),
            _ => self.apply(Key::Enter, now_ms),
        }
    }

    fn apply(&mut self, key: Key, now_ms: u64) -> bool {
        match self.line.apply(key) {
            Outcome::Unchanged => false,
            Outcome::Changed => true,
            Outcome::Cleared(_) => true,
            Outcome::Submitted(text) => {
                match text.trim() {
                    "" => {}
                    APPS => self.apps = true,
                    _ => self.send(text, now_ms),
                }
                true
            }
        }
    }

    /// Queues `text` for the shell as though it was typed and sent: the Apps
    /// sheet's `install <name>`.
    pub fn send(&mut self, text: String, now_ms: u64) {
        if is_undo(&text) {
            self.undo_at_ms = Some(now_ms);
        }
        self.queue(Request::Line(text));
        self.state = State::Thinking { since_ms: now_ms };
    }

    /// Whether [`APPS`] was sent since the last look.
    pub fn take_apps(&mut self) -> bool {
        core::mem::take(&mut self.apps)
    }

    /// Esc: stops the panel's own request being thought about; with none,
    /// asks for the focus to go back where it came from, keeping the line.
    fn escape(&mut self) -> bool {
        if matches!(self.state, State::Thinking { .. }) {
            // A line still waiting never reaches the shell; one it took is
            // told to stop. An `undo` is never taken back: it may be the only
            // thing between a held send and its post.
            match self.waiting.back() {
                Some(Request::Line(line)) if is_undo(line) => return false,
                Some(Request::Line(_)) => {
                    self.waiting.pop_back();
                }
                // The shell took it: `desktop` interrupts it now
                // ([`Panel::take_interrupt`]), and the Stop stays queued for
                // a build in the background.
                _ => {
                    self.queue(Request::Stop);
                    self.interrupt = true;
                }
            }
            self.state = State::Idle;
            return true;
        }
        self.leave = true;
        false
    }

    /// Whether Esc asked for the focus to go back, once.
    pub fn take_leave(&mut self) -> bool {
        core::mem::take(&mut self.leave)
    }

    /// Queues `request`; when full, the oldest that is not an `undo` makes
    /// room, and with only undos waiting a new request other than an undo is
    /// dropped.
    fn queue(&mut self, request: Request) {
        if self.waiting.len() == MAX_WAITING {
            let undo = |r: &Request| matches!(r, Request::Line(l) if is_undo(l));
            match self.waiting.iter().position(|r| !undo(r)) {
                Some(at) => {
                    self.waiting.remove(at);
                }
                None if undo(&request) => {
                    self.waiting.pop_front();
                }
                None => return,
            }
        }
        self.waiting.push_back(request);
    }

    /// Whether Esc asked to interrupt the line the shell took, once.
    pub fn take_interrupt(&mut self) -> bool {
        core::mem::take(&mut self.interrupt)
    }

    /// Requests the shell has not taken yet.
    pub fn waiting(&self) -> usize {
        self.waiting.len()
    }

    /// The newest request waiting.
    pub fn newest(&self) -> Option<&Request> {
        self.waiting.back()
    }

    /// The oldest request the shell has not taken.
    pub fn take(&mut self) -> Option<Request> {
        self.waiting.pop_front()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desk::usage;

    /// Presses and releases each usage.
    fn tap(panel: &mut Panel, codes: &[u16]) {
        for &code in codes {
            panel.key(code, true, 1_000);
            panel.key(code, false, 1_000);
        }
    }

    #[test]
    fn a_typed_line_goes_to_the_shell_on_enter_and_the_panel_thinks() {
        let mut panel = Panel::new();
        panel.set_focus(true);
        // "Hi" with Shift held for the H, then Enter.
        panel.key(usage::LEFT_SHIFT, true, 0);
        tap(&mut panel, &[0x0B]);
        panel.key(usage::LEFT_SHIFT, false, 0);
        tap(&mut panel, &[0x0C, 0x28]);
        assert_eq!(panel.take(), Some(Request::Line("Hi".into())));
        assert_eq!(panel.take(), None);
        assert_eq!(panel.text(), "");
        assert_eq!(panel.state(), &State::Thinking { since_ms: 1_000 });
    }

    /// A Shift or Ctrl held past the keyboard's typematic delay repeats its
    /// make: its one release still lets it go (#23 of the bug hunt).
    #[test]
    fn a_repeating_shift_or_ctrl_is_let_go_by_its_release() {
        let mut panel = Panel::new();
        panel.set_focus(true);
        for _ in 0..3 {
            panel.key(usage::LEFT_SHIFT, true, 0);
        }
        panel.key(usage::LEFT_SHIFT, false, 0);
        for _ in 0..2 {
            panel.key(usage::LEFT_CTRL, true, 0);
        }
        panel.key(usage::LEFT_CTRL, false, 0);
        tap(&mut panel, &[0x04, 0x28]);
        assert_eq!(panel.take(), Some(Request::Line("a".into())));
    }

    /// Esc on a line the shell took asks `desktop` to interrupt it, once;
    /// on a line still waiting, nothing needs interrupting.
    #[test]
    fn esc_on_a_taken_line_asks_to_interrupt_the_shell() {
        let mut panel = Panel::new();
        tap(&mut panel, &[0x0B, 0x28]);
        assert!(matches!(panel.take(), Some(Request::Line(_))));
        tap(&mut panel, &[0x29]);
        assert!(panel.take_interrupt());
        assert!(!panel.take_interrupt());
        let mut waiting = Panel::new();
        tap(&mut waiting, &[0x0B, 0x28, 0x29]);
        assert!(!waiting.take_interrupt());
    }

    /// Esc interrupts only the panel's own request; otherwise it gives the
    /// focus back and keeps the line.
    #[test]
    fn esc_stops_a_request_and_otherwise_gives_the_focus_back() {
        let mut panel = Panel::new();
        tap(&mut panel, &[0x0B, 0x28]);
        assert!(matches!(panel.take(), Some(Request::Line(_))));
        tap(&mut panel, &[0x29]);
        assert_eq!(panel.take(), Some(Request::Stop));
        assert_eq!(panel.state(), &State::Idle);
        assert!(!panel.take_leave());
        tap(&mut panel, &[0x0B, 0x0C]);
        tap(&mut panel, &[0x29]);
        assert_eq!(panel.text(), "hi");
        assert_eq!(panel.take(), None);
        assert!(panel.take_leave());
        assert!(!panel.take_leave(), "once per Esc");
    }

    /// The send item sends the line, and is Stop while Kai thinks.
    #[test]
    fn the_send_item_sends_and_then_stops() {
        let mut panel = Panel::new();
        tap(&mut panel, &[0x0B]);
        assert!(panel.send_item(5));
        assert_eq!(panel.take(), Some(Request::Line("h".into())));
        assert_eq!(panel.state(), &State::Thinking { since_ms: 5 });
        assert!(panel.send_item(6));
        assert_eq!(panel.take(), Some(Request::Stop));
        assert_eq!(panel.state(), &State::Idle);
        assert!(!panel.take_leave());
    }

    #[test]
    fn esc_before_the_shell_takes_a_line_takes_it_back() {
        let mut panel = Panel::new();
        tap(&mut panel, &[0x0B, 0x28]);
        tap(&mut panel, &[0x29]);
        assert_eq!(panel.take(), None);
        assert_eq!(panel.state(), &State::Idle);
    }

    #[test]
    fn a_blank_line_sends_nothing_and_the_queue_is_bounded() {
        let mut panel = Panel::new();
        tap(&mut panel, &[0x2C, 0x28]);
        assert_eq!(panel.take(), None);
        for _ in 0..20 {
            tap(&mut panel, &[0x04, 0x28]);
        }
        assert_eq!(core::iter::from_fn(|| panel.take()).count(), MAX_WAITING);
    }

    #[test]
    fn apps_opens_the_sheet_and_never_reaches_the_shell() {
        let mut panel = Panel::new();
        // "apps", then Enter.
        tap(&mut panel, &[0x04, 0x13, 0x13, 0x16, 0x28]);
        assert!(panel.take_apps());
        assert!(!panel.take_apps(), "once per Enter");
        assert_eq!(panel.take(), None);
        assert_eq!(panel.state(), &State::Idle);
        assert_eq!(panel.text(), "");
        panel.send("install notes".into(), 7);
        assert_eq!(panel.take(), Some(Request::Line("install notes".into())));
        assert_eq!(panel.state(), &State::Thinking { since_ms: 7 });
    }

    /// Start's Ask Kai, sent with an Enter still held: its repeats and
    /// release never send the pane's kept draft; the next Enter does.
    #[test]
    fn a_held_enter_from_start_never_sends_the_draft() {
        let mut panel = Panel::new();
        panel.set_focus(true);
        tap(&mut panel, &[0x0B]);
        panel.hold_enter();
        for _ in 0..5 {
            panel.key(0x28, true, 0);
        }
        panel.key(0x28, false, 0);
        assert_eq!(panel.take(), None, "a repeat sent the draft");
        assert_eq!(panel.text(), "h");
        tap(&mut panel, &[0x28]);
        assert_eq!(panel.take(), Some(Request::Line("h".into())));
    }

    /// The held Enter never sticks: another key, or the focus moving, ends
    /// it even if its release went elsewhere.
    #[test]
    fn a_held_enter_ends_with_another_key_or_a_focus_change() {
        let mut panel = Panel::new();
        panel.set_focus(true);
        panel.hold_enter();
        tap(&mut panel, &[0x0B]);
        tap(&mut panel, &[0x28]);
        assert_eq!(panel.take(), Some(Request::Line("h".into())));
        panel.hold_enter();
        panel.set_focus(false);
        panel.set_focus(true);
        tap(&mut panel, &[0x0B, 0x28]);
        assert_eq!(panel.take(), Some(Request::Line("h".into())));
    }

    /// Start's Ask Kai in `desktop`'s order: the hold, then the focus moving
    /// to the pane (its effect delivered after), then the held Enter's
    /// repeats and release: none sends the kept draft.
    #[test]
    fn a_held_enter_survives_the_move_to_the_pane() {
        let mut panel = Panel::new();
        tap(&mut panel, &[0x0B]);
        panel.hold_enter();
        panel.set_focus(true);
        for _ in 0..3 {
            panel.key(0x28, true, 0);
        }
        panel.key(0x28, false, 0);
        assert_eq!(panel.take(), None, "the draft went to Kai");
        assert_eq!(panel.text(), "h");
    }

    #[test]
    fn a_modifier_held_across_focus_does_not_stick() {
        let mut panel = Panel::new();
        panel.key(usage::LEFT_SHIFT, true, 0);
        panel.set_focus(true);
        tap(&mut panel, &[0x04, 0x28]);
        assert_eq!(panel.take(), Some(Request::Line("a".into())));
    }
}
