//! A window's open-diff-commit loop, as Notes' window runs it: open the window
//! when there is none, send what changed since the last tree, commit. The calls
//! go through a [`Sink`]: `kai:ui/view` in WebAssembly ([`crate::bind::View`]),
//! and a test's own on the host.

use crate::tree::{Change, Entry, diff};
use alloc::vec::Vec;
use uikit::widget::{NodeId, UiError};

/// `kai:ui/view`, as an app uses it.
pub trait Sink {
    fn open(&mut self, title: &str, width: u16, height: u16) -> Result<u32, UiError>;
    fn put(&mut self, window: u32, entry: &Entry) -> Result<(), UiError>;
    fn remove(&mut self, window: u32, node: NodeId) -> Result<(), UiError>;
    fn commit(&mut self, window: u32) -> Result<(), UiError>;
    fn close(&mut self, window: u32) -> Result<(), UiError>;
    /// Keeps `window` from the agent (`set-agent-private`): its `ui_view` shows
    /// only the title and `ui_act` is refused. Only an app the system image
    /// grants it (Settings) may ask. A sink that cannot refuses, so an app that
    /// needs it never shows a window that is shared.
    fn set_agent_private(&mut self, window: u32, private: bool) -> Result<(), UiError> {
        let _ = (window, private);
        Err(UiError::NoWindow)
    }
    /// Gives keyboard focus to `node`, which must take it. Apps that leave focus
    /// to the user need not say.
    fn focus(&mut self, _window: u32, _node: NodeId) -> Result<(), UiError> {
        Ok(())
    }
    /// Says whether `window` holds changes not yet kept (`set-unsaved`): the
    /// agent's `window_close` asks the user first for one that does, and the app
    /// does not nap while one does. It shows at the next commit. A sink that
    /// cannot says nothing.
    fn set_unsaved(&mut self, _window: u32, _unsaved: bool) -> Result<(), UiError> {
        Ok(())
    }
}

/// The window an app has open, and the tree it was last sent.
#[derive(Debug, Default)]
pub struct Shown {
    window: Option<(u32, Vec<Entry>)>,
    /// Whether the app wants the window to say it holds unsaved changes
    /// ([`Shown::mark_unsaved`]), and whether the host was last told so. A new
    /// window starts with none.
    unsaved: bool,
    told: bool,
}

impl Shown {
    pub const fn new() -> Self {
        Self {
            window: None,
            unsaved: false,
            told: false,
        }
    }

    /// Whether the window holds changes not yet kept: sent, when it differs from
    /// what the host was told, with the next [`Shown::present`], before its
    /// commit. An app that never calls this never sends it.
    pub fn mark_unsaved(&mut self, unsaved: bool) {
        self.unsaved = unsaved;
    }

    /// The open window's id.
    pub fn id(&self) -> Option<u32> {
        self.window.as_ref().map(|(id, _)| *id)
    }

    /// Opens the window if it is closed, sends what changed to reach `tree` and
    /// commits. The host applies each change as it comes, so when one is refused
    /// the tree kept is what the host holds: the changes before it, not the ones
    /// after, and the next call sends what is still missing.
    pub fn present(
        &mut self,
        sink: &mut dyn Sink,
        title: &str,
        size: (u16, u16),
        tree: Vec<Entry>,
    ) -> Result<(), UiError> {
        let (id, shown) = match self.window.take() {
            Some(open) => open,
            None => {
                let id = sink.open(title, size.0, size.1)?;
                self.told = false;
                (id, Vec::new())
            }
        };
        let mut held = shown;
        let sent = send_held(sink, id, &diff(&held, &tree), &mut held)
            .and_then(|()| self.tell_unsaved(sink, id))
            .and_then(|()| sink.commit(id));
        self.window = Some((id, if sent.is_ok() { tree } else { held }));
        sent
    }

    /// Tells the host the window's unsaved flag if it changed.
    fn tell_unsaved(&mut self, sink: &mut dyn Sink, id: u32) -> Result<(), UiError> {
        if self.unsaved != self.told {
            sink.set_unsaved(id, self.unsaved)?;
            self.told = self.unsaved;
        }
        Ok(())
    }

    /// The window `window` was closed by the app or the user: forgets it, and
    /// closes it on the host if `close` says the host still has it. False if
    /// `window` is not this app's open one.
    pub fn closed(&mut self, sink: &mut dyn Sink, window: u32) -> Result<bool, UiError> {
        if self.id() != Some(window) {
            return Ok(false);
        }
        self.window = None;
        self.told = false;
        sink.close(window).map(|()| true)
    }
}

/// Sends `changes` to `window`, stopping at the first the host refuses.
pub fn send(sink: &mut dyn Sink, window: u32, changes: &[Change]) -> Result<(), UiError> {
    changes.iter().try_for_each(|c| match c {
        Change::Put(e) => sink.put(window, e),
        Change::Remove(node) => sink.remove(window, *node),
    })
}

/// Like [`send`], and `held` takes each change the host accepted, as the host's
/// tree does: a put replaces the node or adds it last, a remove takes the node
/// and what is under it. On a refusal `held` is the host's tree.
fn send_held(
    sink: &mut dyn Sink,
    window: u32,
    changes: &[Change],
    held: &mut Vec<Entry>,
) -> Result<(), UiError> {
    for change in changes {
        match change {
            Change::Put(e) => {
                sink.put(window, e)?;
                match held.iter_mut().find(|h| h.id == e.id) {
                    Some(at) => *at = e.clone(),
                    None => held.push(e.clone()),
                }
            }
            Change::Remove(node) => {
                sink.remove(window, *node)?;
                let mut gone = alloc::vec![*node];
                let mut next = 0;
                while next < gone.len() {
                    let id = gone[next];
                    gone.extend(held.iter().filter(|h| h.parent == id).map(|h| h.id));
                    next += 1;
                }
                held.retain(|h| !gone.contains(&h.id));
            }
        }
    }
    Ok(())
}
