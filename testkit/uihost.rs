//! `kai:ui/view` on the host, for the tests that drive an app's window: a real
//! `uikit::Window` that [`comp_ui_bind::Shown`] draws to, and the changes it was
//! sent. Not a crate: a test includes it with `#[path = "../../../testkit/uihost.rs"]
//! mod uihost;`.

#![allow(dead_code)]

use comp_ui_bind::Sink;
use comp_ui_bind::tree::{Change, Entry};
use uikit::layout::FixedAdvance;
use uikit::widget::{NodeId, UiError};
use uikit::window::Window;

pub struct Host<'a> {
    pub window: &'a mut Window,
    pub sent: Vec<Change>,
}

impl<'a> Host<'a> {
    pub fn of(window: &'a mut Window) -> Self {
        let sent = Vec::new();
        Self { window, sent }
    }
}

impl Sink for Host<'_> {
    fn open(&mut self, _: &str, _: u16, _: u16) -> Result<u32, UiError> {
        Ok(1)
    }

    fn put(&mut self, _: u32, e: &Entry) -> Result<(), UiError> {
        self.sent.push(Change::Put(e.clone()));
        self.window.put(e.id, e.parent, e.layout, e.widget.clone())
    }

    fn remove(&mut self, _: u32, node: NodeId) -> Result<(), UiError> {
        self.sent.push(Change::Remove(node));
        self.window.remove(node)
    }

    fn commit(&mut self, _: u32) -> Result<(), UiError> {
        self.window.commit(&FixedAdvance);
        Ok(())
    }

    fn close(&mut self, _: u32) -> Result<(), UiError> {
        Ok(())
    }

    fn focus(&mut self, _: u32, node: NodeId) -> Result<(), UiError> {
        self.window.focus(node)
    }
}
