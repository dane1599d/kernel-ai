//! Drag and drop, as the desktop holds it. The desktop does the hit test and
//! the button reading; this is what is true between them.
//!
//! * [`Dnd::press`] arms a drag with its offer (checked there, once).
//! * [`Dnd::motion`] carries the pointer and the window the desktop saw it over;
//!   past [`THRESHOLD`] pixels from the press the drag starts. Leaving every
//!   window cancels it.
//! * [`Dnd::release`] carries the window the desktop saw the release over. A
//!   drop counts only there, only on a window that said it accepts the offer's
//!   kind, and never on the source.
//! * [`Dnd::take`] hands the data to the target, once.
//!
//! What each side learns: a hovered target gets [`Event::Enter`] with the
//! offer's [`Kind`] and nothing else, and only if it accepts that kind; the
//! source learns [`Event::source_sees`]: dropped or cancelled.

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod offer;

use alloc::collections::BTreeMap;
pub use offer::{HOME, Kind, MAX_FILES, MAX_PATH, MAX_TEXT, Offer, Refused};

/// A drag starts once the pointer is more than this many pixels from the press.
pub const THRESHOLD: i32 = 4;
/// Most windows that have said what they accept.
pub const MAX_TARGETS: usize = 256;

/// A window, by the desktop's own number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Win(pub u32);

/// What a window takes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Accepts {
    pub text: bool,
    pub files: bool,
}

impl Accepts {
    fn has(self, k: Kind) -> bool {
        match k {
            Kind::Text => self.text,
            Kind::Files => self.files,
        }
    }
}

/// What the desktop is told after an input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// Nothing changed.
    None,
    /// The drag began (to be drawn; nobody is told yet).
    Started,
    /// The pointer entered a window that accepts what is carried: the target
    /// is told the kind.
    Enter { window: Win, kind: Kind },
    /// The pointer left a window it had entered.
    Leave { window: Win },
    /// The drop is made; the target may [`Dnd::take`] the data.
    Dropped { target: Win },
    /// The drag ended without a drop.
    Cancelled,
}

/// What the source of a drag may learn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Dropped,
    Cancelled,
}

impl Event {
    /// The only thing the source window is told: how it ended.
    pub fn source_sees(&self) -> Option<Outcome> {
        match self {
            Event::Dropped { .. } => Some(Outcome::Dropped),
            Event::Cancelled => Some(Outcome::Cancelled),
            _ => None,
        }
    }
}

/// Why a call was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The offer is not one a drag may carry.
    Offer(Refused),
    /// A drag is under way; one at a time.
    Busy,
    /// Too many windows have registered.
    TooMany,
    /// There is no drop for this window to take.
    NoDrop,
}

enum State {
    Idle,
    Armed {
        source: Win,
        at: (i32, i32),
        offer: Offer,
    },
    Dragging {
        source: Win,
        offer: Offer,
        entered: Option<Win>,
    },
    Dropped {
        target: Win,
        offer: Offer,
    },
}

/// The machine.
pub struct Dnd {
    state: State,
    targets: BTreeMap<Win, Accepts>,
}

impl Default for Dnd {
    fn default() -> Self {
        Self::new()
    }
}

impl Dnd {
    pub fn new() -> Self {
        Dnd {
            state: State::Idle,
            targets: BTreeMap::new(),
        }
    }

    /// Says what `window` accepts (nothing, to stop accepting). At most
    /// [`MAX_TARGETS`] windows at once; a window that closes is dropped by
    /// [`Dnd::window_closed`].
    pub fn set_accepts(&mut self, window: Win, a: Accepts) -> Result<(), Error> {
        if !self.targets.contains_key(&window) && self.targets.len() >= MAX_TARGETS {
            return Err(Error::TooMany);
        }
        self.targets.insert(window, a);
        Ok(())
    }

    fn accepts(&self, w: Win, k: Kind) -> bool {
        self.targets.get(&w).is_some_and(|a| a.has(k))
    }

    /// The button went down in `source` at `at` with `offer`. Refused while a
    /// drag is under way, or when the offer is not one a drag may carry. A drop
    /// nobody took is discarded.
    pub fn press(&mut self, source: Win, at: (i32, i32), offer: Offer) -> Result<(), Error> {
        if matches!(self.state, State::Dragging { .. }) {
            return Err(Error::Busy);
        }
        offer.check().map_err(Error::Offer)?;
        self.state = State::Armed { source, at, offer };
        Ok(())
    }

    /// The pointer moved to `at`, over `over` (the window the desktop saw it in;
    /// `None` if none).
    pub fn motion(&mut self, at: (i32, i32), over: Option<Win>) -> Event {
        match &mut self.state {
            State::Armed { at: from, .. } => {
                let (dx, dy) = (
                    i128::from(at.0) - i128::from(from.0),
                    i128::from(at.1) - i128::from(from.1),
                );
                // i128: a difference of two i32 is 33 bits, its square 66.
                let far = i128::from(THRESHOLD);
                if dx * dx + dy * dy <= far * far {
                    return Event::None;
                }
                let State::Armed { source, offer, .. } =
                    core::mem::replace(&mut self.state, State::Idle)
                else {
                    return Event::None;
                };
                // Past the threshold off every window: the press never became a
                // drag, and nothing was started.
                if over.is_none() {
                    return Event::None;
                }
                self.state = State::Dragging {
                    source,
                    offer,
                    entered: None,
                };
                // The next motion (any, even in place) enters a window.
                Event::Started
            }
            State::Dragging { .. } => {
                if over.is_none() {
                    self.state = State::Idle;
                    return Event::Cancelled;
                }
                self.hover(over)
            }
            _ => Event::None,
        }
    }

    /// Enter or leave, from where the pointer is. A window enters only if it
    /// accepts the kind; the source never does.
    fn hover(&mut self, over: Option<Win>) -> Event {
        let State::Dragging {
            source,
            offer,
            entered,
        } = &self.state
        else {
            return Event::None;
        };
        let kind = offer.kind();
        let now = over.filter(|w| w != source && self.accepts(*w, kind));
        if now == *entered {
            return Event::None;
        }
        let was = *entered;
        let State::Dragging { entered, .. } = &mut self.state else {
            return Event::None;
        };
        *entered = now;
        match (was, now) {
            (_, Some(window)) => Event::Enter { window, kind },
            (Some(window), None) => Event::Leave { window },
            (None, None) => Event::None,
        }
    }

    /// The button went up over `over` (as the desktop saw it). A drop only if a
    /// drag is under way, `over` is a window other than the source that accepts
    /// the offer's kind; any other release of a drag ends it as cancelled. A
    /// release with no drag does nothing.
    pub fn release(&mut self, over: Option<Win>) -> Event {
        match core::mem::replace(&mut self.state, State::Idle) {
            State::Armed { .. } => Event::None,
            State::Dragging { source, offer, .. } => match over {
                Some(w) if w != source && self.accepts(w, offer.kind()) => {
                    self.state = State::Dropped { target: w, offer };
                    Event::Dropped { target: w }
                }
                _ => Event::Cancelled,
            },
            other => {
                self.state = other;
                Event::None
            }
        }
    }

    /// Esc: cancels a drag, or a press that has not become one.
    pub fn escape(&mut self) -> Event {
        match self.state {
            State::Dragging { .. } => {
                self.state = State::Idle;
                Event::Cancelled
            }
            State::Armed { .. } => {
                self.state = State::Idle;
                Event::None
            }
            _ => Event::None,
        }
    }

    /// A window is gone. The source closing cancels the drag; a target closing
    /// takes its place away (the drag goes on, and a release over it cancels); a
    /// drop its closed target had not taken is discarded.
    pub fn window_closed(&mut self, window: Win) -> Event {
        self.targets.remove(&window);
        match &mut self.state {
            State::Dragging { source, .. } if *source == window => {
                self.state = State::Idle;
                Event::Cancelled
            }
            State::Dragging { entered, .. } if *entered == Some(window) => {
                *entered = None;
                Event::Leave { window }
            }
            State::Armed { source, .. } if *source == window => {
                self.state = State::Idle;
                Event::None
            }
            State::Dropped { target, .. } if *target == window => {
                self.state = State::Idle;
                Event::None
            }
            _ => Event::None,
        }
    }

    /// The target's one read of the data, after [`Event::Dropped`]: only the
    /// target that was dropped on gets it, and only once.
    pub fn take(&mut self, window: Win) -> Result<Offer, Error> {
        match &self.state {
            State::Dropped { target, .. } if *target == window => {}
            _ => return Err(Error::NoDrop),
        }
        match core::mem::replace(&mut self.state, State::Idle) {
            State::Dropped { offer, .. } => Ok(offer),
            _ => Err(Error::NoDrop),
        }
    }

    /// Whether a drag is under way (past the threshold, button still down).
    pub fn dragging(&self) -> bool {
        matches!(self.state, State::Dragging { .. })
    }
}
