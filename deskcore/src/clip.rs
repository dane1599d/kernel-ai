//! The clipboard `desktop` holds (D-1, the host half). A copy puts one thing
//! on it: UTF-8 text, an RGBA picture, or a list of files under `/home/user`.
//! It records which app copied, and a serial. A read is allowed only against a
//! paste grant: a paste key `desktop` itself saw, for the window that had
//! focus. A grant buys one read, once, of what was on the clipboard when the
//! key was pressed: a copy after it voids it ([`Error::Stale`]), and so does
//! the window losing focus ([`Clip::focus_changed`]). A window that never saw
//! the key reads nothing, and the clipboard is cleared, and shut to copies and
//! grants, while the screen is locked.
//!
//! What `desktop` must do when it wires this in: call [`Clip::grant`] for each
//! paste key it sees (the serial it returns is the one a read presents), call
//! [`Clip::focus_changed`] on every change of focus (to a window, to none, to
//! the ask card and to the pane included), [`Clip::window_closed`] when a
//! window goes, and [`Clip::lock`] and [`Clip::unlock`] with the screen.

use crate::desk::WindowId;
use crate::files;
use alloc::string::String;
use alloc::vec::Vec;

/// Most bytes of text, after normalising.
pub const MAX_TEXT: usize = 1 << 20;
/// Most pixels on a side of a picture.
pub const MAX_SIDE: u32 = 8192;
/// Most bytes of picture (`stride * h`).
pub const MAX_IMAGE: usize = 16 << 20;
/// Most files in a list.
pub const MAX_FILES: usize = 256;
/// Most bytes a row's stride may pass `w * 4`.
pub const MAX_PAD: u32 = 64;
/// Grants kept at once: the oldest goes when another comes.
pub const MAX_GRANTS: usize = 8;

/// What is on the clipboard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Content {
    Text(String),
    /// `rgba` is `h` rows of `stride` bytes; the first `w * 4` of a row are pixels.
    Image {
        w: u32,
        h: u32,
        stride: u32,
        rgba: Vec<u8>,
    },
    Files(Vec<String>),
}

/// The kind a read asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Image,
    Files,
}

impl Content {
    pub fn kind(&self) -> Kind {
        match self {
            Content::Text(_) => Kind::Text,
            Content::Image { .. } => Kind::Image,
            Content::Files(_) => Kind::Files,
        }
    }
}

/// Why a copy or a read was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// The window writing is closing.
    Closing,
    /// Text with a NUL in it.
    Nul,
    /// Over the cap for its kind.
    TooBig,
    /// A picture that is not what its numbers say.
    Image(ImageFault),
    /// A path that is not a plain absolute one under `/home/user`.
    Path,
    /// An empty list of files.
    Empty,
    /// A read with no grant for this window and serial (none, used, or another's).
    NoGrant,
    /// The grant was for a window that no longer has focus.
    NotFocused,
    /// Nothing on the clipboard, or not of the kind asked for.
    NoContent,
    /// The clipboard changed after the grant was made.
    Stale,
    /// The screen is locked.
    Locked,
}

/// What is wrong with a picture's numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageFault {
    /// A width or height of 0.
    ZeroSide,
    /// A stride under a row of `w * 4` bytes.
    Stride,
    /// A stride that is not a multiple of 4.
    Align,
    /// A stride more than [`MAX_PAD`] past a row.
    Padding,
    /// A length that is not `stride * h`.
    Length,
}

#[derive(Clone, Copy, Debug)]
struct Grant {
    window: WindowId,
    serial: u64,
    /// The copy serial the clipboard had when the key was pressed.
    copied: u64,
}

/// The clipboard, its owner and the grants.
#[derive(Debug, Default)]
pub struct Clip {
    content: Option<Content>,
    owner: Option<String>,
    /// Counts copies.
    copied: u64,
    grants: Vec<Grant>,
    /// Counts grants; each is minted here, so no caller's serial can wedge it.
    minted: u64,
    locked: bool,
}

impl Clip {
    pub fn new() -> Self {
        Self::default()
    }

    /// The app that copied what is held, and the copy's serial (from 1).
    pub fn owner(&self) -> Option<(&str, u64)> {
        let app = self.owner.as_deref()?;
        Some((app, self.copied))
    }

    pub fn is_empty(&self) -> bool {
        self.content.is_none()
    }

    /// What kind is held, which anyone may know; the contents need a grant.
    pub fn kind(&self) -> Option<Kind> {
        self.content.as_ref().map(Content::kind)
    }

    /// `app` copies `content`. `closing` is the caller's word that the writing
    /// window is on its way out (`deskcore` has no such state yet: `Desk::close`
    /// removes a window at once; the wiring decides whether this becomes the
    /// writer's `WindowId`, refused after `window_closed`). The previous content
    /// goes only once the new one is checked. Returns the copy's serial. A copy
    /// is not gated by a grant, and leaves the grants alone: each is void
    /// against the new content instead ([`Error::Stale`]).
    pub fn copy(&mut self, app: &str, content: Content, closing: bool) -> Result<u64, Error> {
        if self.locked {
            return Err(Error::Locked);
        }
        if closing {
            return Err(Error::Closing);
        }
        let content = check(content)?;
        self.content = Some(content);
        self.owner = Some(app.into());
        self.copied = self.copied.wrapping_add(1).max(1);
        Ok(self.copied)
    }

    /// `desktop` saw a paste key, and `focused` had focus. Returns the serial the
    /// window reads with: one per window (a later key replaces an earlier one),
    /// good for one read of what is on the clipboard now.
    pub fn grant(&mut self, focused: Option<WindowId>) -> Result<u64, Error> {
        if self.locked {
            return Err(Error::Locked);
        }
        let window = focused.ok_or(Error::NotFocused)?;
        self.minted = self.minted.saturating_add(1);
        let serial = self.minted;
        self.grants.retain(|g| g.window != window);
        if self.grants.len() >= MAX_GRANTS {
            self.grants.remove(0);
        }
        self.grants.push(Grant {
            window,
            serial,
            copied: self.copied,
        });
        Ok(serial)
    }

    /// Focus is now with `now` (none, or the ask card or the pane, is `None`):
    /// only its grants stand. A grant made in a window does not wait for its
    /// focus to come back.
    pub fn focus_changed(&mut self, now: Option<WindowId>) {
        self.grants.retain(|g| Some(g.window) == now);
    }

    /// `window` reads, with the grant `serial`, while `focused` has focus. The
    /// grant is spent by the attempt (whatever the answer) once `window` holds
    /// it, so a replay finds none; another window's try cannot spend it. A copy
    /// since the grant makes the read [`Error::Stale`].
    pub fn read(
        &mut self,
        window: WindowId,
        focused: Option<WindowId>,
        serial: u64,
        want: Kind,
    ) -> Result<&Content, Error> {
        let at = self
            .grants
            .iter()
            .position(|g| g.window == window && g.serial == serial)
            .ok_or(Error::NoGrant)?;
        let grant = self.grants.remove(at);
        if focused != Some(window) {
            return Err(Error::NotFocused);
        }
        if grant.copied != self.copied || self.locked {
            return Err(Error::Stale);
        }
        match &self.content {
            Some(c) if c.kind() == want => Ok(c),
            _ => Err(Error::NoContent),
        }
    }

    /// A window went away: its grants go with it.
    pub fn window_closed(&mut self, window: WindowId) {
        self.grants.retain(|g| g.window != window);
    }

    /// The screen locked: nothing is held, no grant stands, and no copy or
    /// grant is taken until [`unlock`](Self::unlock). The copy counter carries
    /// on, so a grant from before cannot be read after.
    pub fn lock(&mut self) {
        self.content = None;
        self.owner = None;
        self.grants.clear();
        self.locked = true;
    }

    /// The screen is unlocked.
    pub fn unlock(&mut self) {
        self.locked = false;
    }

    pub fn locked(&self) -> bool {
        self.locked
    }
}

/// `text` as the clipboard holds it: CR LF and a lone CR are LF.
fn normalise(text: String) -> Result<String, Error> {
    if text.len() > MAX_TEXT {
        return Err(Error::TooBig);
    }
    if text.contains('\0') {
        return Err(Error::Nul);
    }
    if !text.contains('\r') {
        // Nothing to change: the caller's own buffer is kept, not copied.
        return Ok(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(c);
        }
    }
    // All CR LF text is half as long as it came: do not hold the rest.
    if out.capacity() - out.len() > out.len() / 4 {
        out.shrink_to_fit();
    }
    Ok(out)
}

fn check(content: Content) -> Result<Content, Error> {
    match content {
        Content::Text(t) => Ok(Content::Text(normalise(t)?)),
        Content::Image { w, h, stride, rgba } => {
            if w == 0 || h == 0 {
                return Err(Error::Image(ImageFault::ZeroSide));
            }
            if w > MAX_SIDE || h > MAX_SIDE {
                return Err(Error::TooBig);
            }
            let row = w * 4;
            if stride < row {
                return Err(Error::Image(ImageFault::Stride));
            }
            if stride % 4 != 0 {
                return Err(Error::Image(ImageFault::Align));
            }
            if stride - row > MAX_PAD {
                return Err(Error::Image(ImageFault::Padding));
            }
            let total = u64::from(stride) * u64::from(h);
            if total > MAX_IMAGE as u64 {
                return Err(Error::TooBig);
            }
            if rgba.len() as u64 != total {
                return Err(Error::Image(ImageFault::Length));
            }
            Ok(Content::Image { w, h, stride, rgba })
        }
        Content::Files(list) => {
            if list.is_empty() {
                return Err(Error::Empty);
            }
            if list.len() > MAX_FILES {
                return Err(Error::TooBig);
            }
            for p in &list {
                // Nothing that draws nothing (a reversing mark makes `gnp.exe`
                // read as `exe.png`): the display filters' one list, less the
                // prepended marks, which Arabic and Syriac names carry.
                let hidden = |c: char| textsafe::draws_nothing(c) && !textsafe::prepended_mark(c);
                if files::check_path(p).is_err() || p.chars().any(hidden) {
                    return Err(Error::Path);
                }
            }
            Ok(Content::Files(list))
        }
    }
}
