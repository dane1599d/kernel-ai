//! The Terminal app in the OS (P4 task 4): [`TerminalWindow`] is `comp-terminal`'s
//! model with the window `comp-terminal-ui` builds from it. It opens its window
//! when it starts, redraws after each event, and sends every line, a person's
//! Enter or the AI's `terminal_window_run`, to the shell as one effect, `shell_line`.
//! What the shell answers comes back as an `effect-done` event. A line whose
//! question waits for the desktop's card is answered with the card's menu, and
//! one more effect, `shell_card`, brings back what the card came to.
//!
//! Effects and the app's reply to them run in a transaction (`Host::serve_with`
//! for a window's input, a request for an action), so only calls can queue
//! them: the window opens in `init` and nothing is asked for until a call.

#![cfg_attr(target_family = "wasm", no_std)]

extern crate alloc;

#[cfg(target_family = "wasm")]
mod bind;

use alloc::string::String;
use alloc::vec::Vec;
use comp_terminal::Terminal;
use comp_terminal::os::Os;
use comp_terminal::state::{self, State};
use comp_terminal_ui::{View, on_ui};
use comp_ui_bind::{OnUi, Shown, Sink};
use compsdk::app::{Effect, Event, Events};
use compsdk::{Component, ImportError};
use uikit::widget::{UiError, UiEvent};

/// The component's state schema: the terminal's own.
pub const SCHEMA: u32 = state::SCHEMA;

/// The effect queue: `kai:app/effects`.
pub struct Effects;

impl Os for Effects {
    fn request(&mut self, name: &'static str, args: String) -> u32 {
        compsdk::app::request(Effect::Call {
            name: String::from(name),
            args,
        })
    }
}

pub struct TerminalWindow {
    pub term: Terminal,
    view: View,
    shown: Shown,
}

impl TerminalWindow {
    fn new(term: Terminal) -> Self {
        Self {
            term,
            view: View::default(),
            shown: Shown::new(),
        }
    }

    /// The open window's id.
    pub fn window(&self) -> Option<u32> {
        self.shown.id()
    }

    /// Draws the window through `sink`: opens it if it is closed.
    pub fn present(&mut self, sink: &mut dyn Sink) -> Result<(), UiError> {
        comp_terminal_ui::present(&mut self.shown, sink, &self.term, &self.view)
    }

    /// Draws the window, or logs why it could not.
    #[cfg(target_family = "wasm")]
    fn present_logged(&mut self) {
        if let Err(e) = self.present(&mut comp_ui_bind::bind::View) {
            compsdk::log(&alloc::format!("terminal window: {e:?}"));
        }
    }

    #[cfg(not(target_family = "wasm"))]
    fn present_logged(&mut self) {}

    /// `terminal_window_run`: types `line` into the input for a person to run, and
    /// redraws. Nothing is queued: the shell runs a line only for a person's key.
    pub fn type_line(&mut self, line: &str) -> Result<String, String> {
        let said = comp_terminal_ui::type_line(&mut self.term, &mut self.view, line);
        self.present_logged();
        said
    }

    /// `terminal_window_clear` runs `f` on the model, then redraws to show what it did.
    pub fn act(
        &mut self,
        f: impl FnOnce(&mut Terminal, &mut Effects) -> Result<String, String>,
    ) -> Result<String, String> {
        let said = f(&mut self.term, &mut Effects);
        self.present_logged();
        said
    }
}

impl OnUi for TerminalWindow {
    fn on_ui(&mut self, sink: &mut dyn Sink, window: u32, event: &UiEvent) -> Result<(), UiError> {
        if self.window() != Some(window) {
            return Ok(());
        }
        if *event == UiEvent::CloseRequested {
            return self.shown.closed(sink, window).map(|_| ());
        }
        self.shown.heard(event);
        match on_ui(&mut self.term, &mut Effects, &mut self.view, event) {
            true => self.present(sink),
            false => Ok(()),
        }
    }
}

impl Events for TerminalWindow {
    fn on_event(&mut self, event: Event) {
        match event {
            // Restored at a question on the card: ask again what came of it.
            Event::Started => {
                if self.term.resume(&mut Effects) {
                    self.present_logged();
                }
            }
            Event::EffectDone { ticket, outcome } => {
                if self.term.done(&mut Effects, ticket, outcome) {
                    self.present_logged();
                }
            }
        }
    }
}

impl Component for TerminalWindow {
    const SCHEMA: u32 = SCHEMA;

    /// A terminal that has said hello, in a window.
    fn init() -> Self {
        let mut app = Self::new(Terminal::new());
        app.present_logged();
        app
    }

    /// The scrollback the last version kept.
    fn import(bytes: &[u8], from_schema: u32) -> Result<Self, ImportError> {
        if from_schema != SCHEMA {
            return Err(ImportError::Unsupported);
        }
        let kept: State = compsdk::state::decode(bytes, SCHEMA).ok_or(ImportError::Bad)?;
        let mut app = Self::new(Terminal::from_state(kept));
        app.present_logged();
        Ok(app)
    }

    fn export(&self, schema: u32) -> Option<Vec<u8>> {
        (schema == SCHEMA).then(|| compsdk::state::encode(SCHEMA, &self.term.to_state()))
    }

    fn health(&self) -> u32 {
        0
    }

    fn self_test(&self) -> u32 {
        0
    }
}

compsdk::component!(TerminalWindow);
compsdk::events!(TerminalWindow);
#[cfg(target_family = "wasm")]
comp_ui_bind::input!(TerminalWindow);
