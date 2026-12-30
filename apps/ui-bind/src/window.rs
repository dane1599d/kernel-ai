//! A window's open-diff-commit loop, for every app: open the window when there
//! is none, send what the host's tree lacks, commit. The calls go through a
//! [`Sink`]: `kai:ui/view` in WebAssembly ([`crate::bind::View`]), and a test's
//! own on the host.

use crate::tree::{Change, Entry, apply, diff};
use alloc::vec::Vec;
use uikit::widget::{NodeId, UiError, UiEvent, Value, Widget};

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

/// The window an app has open, and the tree the host holds for it.
#[derive(Debug, Default)]
pub struct Shown {
    window: Option<u32>,
    tree: Vec<Entry>,
    /// Whether the window is kept from the agent ([`Shown::private`]).
    private: bool,
    /// The node that takes the keyboard focus with the next present.
    focus: Option<NodeId>,
    /// Whether the app wants the window to say it holds unsaved changes
    /// ([`Shown::mark_unsaved`]), and whether the host was last told so. A new
    /// window starts with none.
    unsaved: bool,
    told: bool,
}

impl Shown {
    pub fn new() -> Self {
        Self::default()
    }

    /// A window kept from the agent. The host is told as the window opens,
    /// before any of its tree is sent; if it will not, the window is closed
    /// again, so it is never shown shared.
    pub fn private() -> Self {
        Self {
            private: true,
            ..Self::default()
        }
    }

    /// Whether the window holds changes not yet kept: sent, when it differs from
    /// what the host was told, with the next [`Shown::present`], before its
    /// commit. An app that never calls this never sends it.
    pub fn mark_unsaved(&mut self, unsaved: bool) {
        self.unsaved = unsaved;
    }

    /// Gives `node` the keyboard focus with the next [`Shown::present`] that
    /// gets its whole tree there, before its commit. The request outlives a
    /// refused present, and is dropped if the tree that gets there lacks `node`.
    pub fn focus(&mut self, node: NodeId) {
        self.focus = Some(node);
    }

    /// Takes in what `event`, from this window, did there: the window changed
    /// the control itself, so the host's tree now has the event's value. The next
    /// [`Shown::present`] puts the control back if the app did not follow, and
    /// sends nothing if it did.
    pub fn heard(&mut self, event: &UiEvent) {
        let UiEvent::Changed(node, to) = event else {
            return;
        };
        let Some(e) = self.tree.iter_mut().find(|e| e.id == *node) else {
            return;
        };
        match (&mut e.widget, to) {
            (Widget::TextLine(f) | Widget::TextArea(f), Value::Text(t)) => f.value.clone_from(t),
            (Widget::Toggle { on, .. }, Value::On(to)) => *on = *to,
            (Widget::Slider { value, .. }, Value::Number(n)) => *value = *n,
            (Widget::Tabs { selected, .. }, Value::Index(i)) => *selected = *i,
            (
                Widget::Table { selected, .. } | Widget::ItemList { selected, .. },
                Value::Index(i),
            ) => *selected = Some(*i),
            _ => {}
        }
    }

    /// The open window's id.
    pub fn id(&self) -> Option<u32> {
        self.window
    }

    /// Whether the window has `node`.
    pub fn holds(&self, node: NodeId) -> bool {
        self.tree.iter().any(|e| e.id == node)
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
        let id = match self.window {
            Some(id) => id,
            None => self.open(sink, title, size)?,
        };
        let changes = diff(&self.tree, &tree);
        for (i, change) in changes.iter().enumerate() {
            let sent = match change {
                Change::Put(e) => sink.put(id, e),
                Change::Remove(node) => sink.remove(id, *node),
            };
            if sent.is_err() {
                apply(&mut self.tree, &changes[..i]);
                return sent;
            }
        }
        self.tree = tree;
        if self.unsaved != self.told {
            sink.set_unsaved(id, self.unsaved)?;
            self.told = self.unsaved;
        }
        if let Some(node) = self.focus.take().filter(|node| self.holds(*node)) {
            sink.focus(id, node)?;
        }
        sink.commit(id)
    }

    fn open(&mut self, sink: &mut dyn Sink, title: &str, size: (u16, u16)) -> Result<u32, UiError> {
        let id = sink.open(title, size.0, size.1)?;
        if self.private
            && let Err(e) = sink.set_agent_private(id, true)
        {
            let _ = sink.close(id);
            return Err(e);
        }
        self.window = Some(id);
        Ok(id)
    }

    /// The window `window` was closed by the app or the user: forgets it, and
    /// closes it on the host if `close` says the host still has it. False if
    /// `window` is not this app's open one.
    pub fn closed(&mut self, sink: &mut dyn Sink, window: u32) -> Result<bool, UiError> {
        if self.window != Some(window) {
            return Ok(false);
        }
        self.window = None;
        self.tree.clear();
        self.focus = None;
        self.told = false;
        sink.close(window).map(|()| true)
    }
}
