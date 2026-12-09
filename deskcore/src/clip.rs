//! The clipboard `desktop` holds (D-1, the host half). A copy puts one thing
//! on it: UTF-8 text, an RGBA picture, or a list of files under `/home/user`.
//! It records which app copied, and a serial. A read is allowed only against a
//! paste grant: a paste key `desktop` itself saw, for the window that had
//! focus, with a serial not seen before. A grant buys one read, once; a window
//! that never saw the key reads nothing, and the clipboard is cleared when the
//! screen locks.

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
    /// A picture with no pixels, or a stride under a row, or a length that is not
    /// `stride * h`.
    Image,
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
    /// A grant whose serial is not past the last.
    Stale,
}

#[derive(Clone, Copy, Debug)]
struct Grant {
    window: WindowId,
    serial: u64,
}

/// The clipboard, its owner and the grants.
#[derive(Debug, Default)]
pub struct Clip {
    content: Option<Content>,
    owner: Option<String>,
    /// Counts copies.
    copied: u64,
    grants: Vec<Grant>,
    /// The highest grant serial seen: a grant must pass it.
    last_grant: Option<u64>,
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

    /// `app` copies `content`; `closing` says its window is on its way out. The
    /// previous content goes only once the new one is checked. Returns the serial.
    pub fn copy(&mut self, app: &str, content: Content, closing: bool) -> Result<u64, Error> {
        if closing {
            return Err(Error::Closing);
        }
        let content = check(content)?;
        self.content = Some(content);
        self.owner = Some(app.into());
        self.copied = self.copied.wrapping_add(1).max(1);
        Ok(self.copied)
    }

    /// `desktop` saw a paste key, and `focused` had focus; `serial` is the key
    /// event's. A serial that does not pass the last grant's is refused.
    pub fn grant(&mut self, focused: Option<WindowId>, serial: u64) -> Result<(), Error> {
        if self.last_grant.is_some_and(|last| serial <= last) {
            return Err(Error::Stale);
        }
        self.last_grant = Some(serial);
        let Some(window) = focused else {
            return Err(Error::NotFocused);
        };
        self.grants.retain(|g| g.window != window);
        if self.grants.len() >= MAX_GRANTS {
            self.grants.remove(0);
        }
        self.grants.push(Grant { window, serial });
        Ok(())
    }

    /// `window` reads, with the grant `serial`, while `focused` has focus. The
    /// grant is spent by the attempt (whatever the answer) once `window` holds it,
    /// so a replay finds none; another window's try cannot spend it.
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
        self.grants.remove(at);
        if focused != Some(window) {
            return Err(Error::NotFocused);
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

    /// The screen locked: nothing is held, and no grant stands. The serials
    /// carry on, so a grant from before the lock cannot be replayed after it.
    pub fn lock(&mut self) {
        self.content = None;
        self.owner = None;
        self.grants.clear();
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
    Ok(out)
}

fn check(content: Content) -> Result<Content, Error> {
    match content {
        Content::Text(t) => Ok(Content::Text(normalise(t)?)),
        Content::Image { w, h, stride, rgba } => {
            if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
                return Err(if w > MAX_SIDE || h > MAX_SIDE {
                    Error::TooBig
                } else {
                    Error::Image
                });
            }
            let row = u64::from(w) * 4;
            if u64::from(stride) < row {
                return Err(Error::Image);
            }
            let total = u64::from(stride) * u64::from(h);
            if total > MAX_IMAGE as u64 {
                return Err(Error::TooBig);
            }
            if rgba.len() as u64 != total {
                return Err(Error::Image);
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
                files::check_path(p).map_err(|_| Error::Path)?;
            }
            Ok(Content::Files(list))
        }
    }
}
