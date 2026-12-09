//! Screenshots, the host half: what to capture ([`Picker`]), the pixels
//! ([`frame::crop`], [`frame::png`]) and the file's name ([`name`]).
//!
//! All coordinates are physical pixels, `(0, 0)` the screen's top left. The
//! caller owns the screen, the window list and the clock; nothing here reads
//! any of them.

pub mod frame;
pub mod name;

/// A rectangle: `x`, `y` may be anywhere (a window can hang off the screen),
/// the size is unsigned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    /// The part of `self` inside a `screen`-sized rectangle at the origin,
    /// `None` when nothing of it is.
    pub fn clip(&self, screen: (u32, u32)) -> Option<Rect> {
        let x0 = i64::from(self.x).max(0);
        let y0 = i64::from(self.y).max(0);
        let x1 = (i64::from(self.x) + i64::from(self.w)).min(i64::from(screen.0));
        let y1 = (i64::from(self.y) + i64::from(self.h)).min(i64::from(screen.1));
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        // All four are in 0..=u32::MAX here.
        Some(Rect {
            x: x0 as i32,
            y: y0 as i32,
            w: (x1 - x0) as u32,
            h: (y1 - y0) as u32,
        })
    }

    fn contains(&self, x: i32, y: i32) -> bool {
        let (x, y) = (i64::from(x), i64::from(y));
        x >= i64::from(self.x)
            && y >= i64::from(self.y)
            && x < i64::from(self.x) + i64::from(self.w)
            && y < i64::from(self.y) + i64::from(self.h)
    }
}

/// What is being picked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// A drag from one corner to the other, in any direction.
    Region,
    /// A click on a window.
    Window,
    /// A click anywhere: the whole screen.
    Screen,
}

/// An input to the picker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Down(i32, i32),
    Move(i32, i32),
    Up(i32, i32),
    Esc,
}

/// What the picker says after an event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Nothing to show.
    Idle,
    /// A rectangle to outline now (a drag in progress, or the window under the
    /// pointer); always inside the screen and not empty.
    Preview(Rect),
    /// The pick is made, once. Inside the screen, not empty.
    Done(Rect),
    /// Esc, once.
    Cancelled,
    /// A drag ended with nothing in it (a click with no drag, or all off the
    /// screen).
    /// The picker is ready for another.
    Empty,
}

/// Why a picker or a capture could not be made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// A screen or a rectangle with no area.
    Empty,
    /// The rectangle is not inside the frame.
    Outside,
    /// The row stride is less than the width times 4 (or is not countable).
    Stride,
    /// The pixel buffer is shorter than the frame says.
    Short,
    /// The frame is too big to encode.
    TooBig,
    /// The PNG could not be written.
    Encode,
    /// A time that has no name: before 1970, past year 9999, or an offset of a
    /// day or more.
    Time,
    /// "(2)" to "(99)" are all taken as well.
    Taken,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Error::Empty => "nothing to capture",
            Error::Outside => "the rectangle is not inside the screen",
            Error::Stride => "the stride is less than a row of pixels",
            Error::Short => "the pixel buffer is shorter than the frame",
            Error::TooBig => "the picture is too big",
            Error::Encode => "the PNG could not be written",
            Error::Time => "the time has no file name",
            Error::Taken => "the name and its 98 numbered forms are all taken",
        })
    }
}

impl std::error::Error for Error {}

#[derive(Clone, Copy, Debug)]
enum State {
    Idle,
    Dragging(i32, i32),
    Over,
}

/// The state machine. Windows are given back to front: the last one that holds
/// the point is the topmost, and wins.
pub struct Picker<'a> {
    screen: (u32, u32),
    mode: Mode,
    windows: &'a [Rect],
    state: State,
}

impl<'a> Picker<'a> {
    /// A picker for a `screen`-sized display. `windows` is used by
    /// [`Mode::Window`] only; a rectangle off the screen can never be picked,
    /// and one half off is cut to the screen.
    pub fn new(screen: (u32, u32), mode: Mode, windows: &'a [Rect]) -> Result<Self, Error> {
        if screen.0 == 0 || screen.1 == 0 {
            return Err(Error::Empty);
        }
        // Corners are i32, so a screen side past i32::MAX could not be named.
        if screen.0 > i32::MAX as u32 || screen.1 > i32::MAX as u32 {
            return Err(Error::TooBig);
        }
        Ok(Picker {
            screen,
            mode,
            windows,
            state: State::Idle,
        })
    }

    fn whole(&self) -> Rect {
        Rect {
            x: 0,
            y: 0,
            w: self.screen.0,
            h: self.screen.1,
        }
    }

    /// The topmost window at a point, cut to the screen. A window is hit only
    /// where it is on the screen.
    fn window_at(&self, x: i32, y: i32) -> Option<Rect> {
        let on = |r: &&Rect| r.clip(self.screen).is_some_and(|c| c.contains(x, y));
        self.windows.iter().rev().find(on)?.clip(self.screen)
    }

    /// The rectangle a drag from `a` to `b` covers, either way round: both
    /// corner pixels are in it (a drag from 0 to 799 is 800 wide, all of an
    /// 800-pixel screen, and a pointer that clamps at the last pixel can
    /// reach it). A press and release at one point is a click, not a drag, and
    /// is nothing. A drag with both ends off the same side covers nothing; one
    /// end off the screen is cut at the edge.
    fn between(&self, a: (i32, i32), b: (i32, i32)) -> Option<Rect> {
        if a == b {
            return None;
        }
        // One axis: the first pixel and the count, or none.
        let span = |p: i32, q: i32, side: u32| -> Option<(i64, u32)> {
            let (p, q) = (i64::from(p), i64::from(q));
            let side = i64::from(side);
            let (lo, hi) = (p.min(q), p.max(q));
            if hi < 0 || lo >= side {
                return None;
            }
            let (lo, hi) = (lo.max(0), hi.min(side - 1));
            Some((lo, (hi - lo + 1) as u32))
        };
        let (x, w) = span(a.0, b.0, self.screen.0)?;
        let (y, h) = span(a.1, b.1, self.screen.1)?;
        // Inside the screen, and `new` kept the screen inside i32.
        Some(Rect {
            x: x as i32,
            y: y as i32,
            w,
            h,
        })
    }

    /// Takes one event. After a pick (`Done`) or a `Cancelled` the picker is
    /// over and every event is `Idle`, so a caller that acts on each `Done` acts
    /// once.
    pub fn event(&mut self, ev: Event) -> Step {
        if matches!(self.state, State::Over) {
            return Step::Idle;
        }
        self.next(ev)
    }

    fn next(&mut self, ev: Event) -> Step {
        let show = |r: Option<Rect>| r.map_or(Step::Idle, Step::Preview);
        match (self.mode, ev) {
            (_, Event::Esc) => {
                self.state = State::Over;
                Step::Cancelled
            }
            (Mode::Screen, Event::Down(..)) => {
                self.state = State::Over;
                Step::Done(self.whole())
            }
            (Mode::Screen, Event::Move(..)) => Step::Preview(self.whole()),
            (Mode::Window, Event::Move(x, y)) => show(self.window_at(x, y)),
            (Mode::Window, Event::Down(x, y)) => match self.window_at(x, y) {
                Some(r) => {
                    self.state = State::Over;
                    Step::Done(r)
                }
                None => Step::Idle,
            },
            (Mode::Region, Event::Down(x, y)) => {
                self.state = State::Dragging(x, y);
                Step::Idle
            }
            (Mode::Region, Event::Move(x, y)) => match self.state {
                State::Dragging(x0, y0) => show(self.between((x0, y0), (x, y))),
                _ => Step::Idle,
            },
            (Mode::Region, Event::Up(x, y)) => match self.state {
                State::Dragging(x0, y0) => {
                    self.state = State::Idle;
                    match self.between((x0, y0), (x, y)) {
                        Some(r) => {
                            self.state = State::Over;
                            Step::Done(r)
                        }
                        None => Step::Empty,
                    }
                }
                _ => Step::Idle,
            },
            _ => Step::Idle,
        }
    }
}
