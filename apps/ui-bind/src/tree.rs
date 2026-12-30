//! The tree's nodes and the diff between two trees, for every app's window.
//! Nodes are looked up by id, not scanned for: the Terminal's tree has a row for
//! each line of scrollback, and a window may hold 4,096 nodes.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use uikit::style::{Tone, TypeStyle};
use uikit::widget::{Axis, Insets, Layout, NodeId, Size, Widget};

/// One node of the tree: its id, its parent, its layout and its widget.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: NodeId,
    pub parent: NodeId,
    pub layout: Layout,
    pub widget: Widget,
}

/// A change to send through `kai:ui/view`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Put(Entry),
    Remove(NodeId),
}

pub fn entry(id: NodeId, parent: NodeId, layout: Layout, widget: Widget) -> Entry {
    Entry {
        id,
        parent,
        layout,
        widget,
    }
}

pub fn column(pad: u16, gap: u16) -> Layout {
    Layout {
        padding: Insets::all(pad),
        gap,
        ..Layout::FILL
    }
}

pub fn wide() -> Layout {
    Layout {
        width: Size::Fill(1),
        ..Layout::FIT
    }
}

pub fn row() -> Widget {
    Widget::Stack { axis: Axis::Row }
}

pub fn label(text: &str, style: TypeStyle, tone: Tone) -> Widget {
    Widget::Label {
        text: String::from(text),
        style,
        tone,
    }
}

/// Where each node of a tree is in its list, sorted by id. Ids mostly grow along
/// a tree, so each is put in its place as it comes: a `BTreeMap` adds 43 KiB to
/// every app's component, and a sort 13.
struct Index(Vec<(NodeId, usize)>);

impl Index {
    fn of(tree: &[Entry]) -> Self {
        let mut at: Vec<(NodeId, usize)> = Vec::with_capacity(tree.len());
        for (i, e) in tree.iter().enumerate() {
            at.insert(at.partition_point(|(id, _)| *id < e.id), (e.id, i));
        }
        Self(at)
    }

    fn get(&self, id: NodeId) -> Option<usize> {
        let i = self.0.binary_search_by_key(&id, |(id, _)| *id).ok()?;
        Some(self.0[i].1)
    }
}

/// The changes that turn `old` into `new`: removes for nodes that left (only the
/// top of each removed subtree), then puts for new and changed nodes, parents
/// first. A put of a node the host does not hold appends it to its parent, so a
/// node that moved parent, or whose widget can no longer hold its children, is
/// removed and put again, and so is every later sibling, to keep their order.
pub fn diff(old: &[Entry], new: &[Entry]) -> Vec<Change> {
    let (old_at, new_at) = (Index::of(old), Index::of(new));
    let mut kids = vec![0; old.len()];
    for parent in old.iter().filter_map(|e| old_at.get(e.parent)) {
        kids[parent] += 1;
    }
    let stays = |i: usize| {
        new_at.get(old[i].id).is_some_and(|n| {
            new[n].parent == old[i].parent && new[n].widget.max_children() >= kids[i]
        })
    };
    // The nodes of `old` to remove, and the order they were found in.
    let mut gone = vec![false; old.len()];
    let mut order: Vec<usize> = Vec::new();
    let with_parent =
        |gone: &[bool], i: usize| old_at.get(old[i].parent).is_some_and(|parent| gone[parent]);
    loop {
        let before = order.len();
        // `old` lists parents before children, so a removed node's children go with it.
        for i in 0..old.len() {
            if !gone[i] && (!stays(i) || with_parent(&gone, i)) {
                gone[i] = true;
                order.push(i);
            }
        }
        // Once a parent's child is appended, every later kept sibling is appended
        // too. The last flag is the root's, which is in no list.
        let mut appending = vec![false; new.len() + 1];
        for e in new {
            let parent = new_at.get(e.parent).unwrap_or(new.len());
            match old_at.get(e.id).filter(|&i| !gone[i]) {
                None => appending[parent] = true,
                Some(i) if appending[parent] => {
                    gone[i] = true;
                    order.push(i);
                }
                Some(_) => {}
            }
        }
        if order.len() == before {
            break;
        }
    }
    order.retain(|&i| !with_parent(&gone, i));
    let mut out: Vec<Change> = order.iter().map(|&i| Change::Remove(old[i].id)).collect();
    for e in new {
        let same = old_at.get(e.id).filter(|&i| !gone[i] && old[i] == *e);
        if same.is_none() {
            out.push(Change::Put(e.clone()));
        }
    }
    out
}

/// Makes `held`, a window's tree, what the host holds once it took `changes`,
/// which [`diff`] made: a removed node's children go with it, and a new node is
/// its parent's last child.
pub(crate) fn apply(held: &mut Vec<Entry>, changes: &[Change]) {
    let at = Index::of(held);
    let mut gone = vec![false; held.len()];
    for change in changes {
        if let Change::Remove(id) = change
            && let Some(i) = at.get(*id)
        {
            gone[i] = true;
        }
    }
    for i in 0..held.len() {
        gone[i] |= at.get(held[i].parent).is_some_and(|parent| gone[parent]);
    }
    let mut left = gone.iter();
    held.retain(|_| left.next() == Some(&false));
    let at = Index::of(held);
    for change in changes {
        if let Change::Put(e) = change {
            match at.get(e.id) {
                Some(i) => held[i] = e.clone(),
                None => held.push(e.clone()),
            }
        }
    }
}
