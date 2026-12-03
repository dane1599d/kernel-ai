//! The test host's own helpers on [`FakeHost`], beside its side of
//! [`Host`] (`fake_host.rs`).

use super::*;

impl FakeHost {
    pub(super) fn with_ledger<T>(&self, f: impl FnOnce(&mut crate::ledger::Ledger) -> T) -> T {
        let mut ledger = self.ledger.get();
        let out = f(&mut ledger);
        self.ledger.set(ledger);
        out
    }

    /// One step of [`Host::memory_change`]: the trash id, for a Trash.
    pub(super) fn memory_op(
        &self,
        op: crate::MemoryOp<'_>,
        check: &mut dyn FnMut(&str) -> Result<(), String>,
    ) -> Result<Option<u64>, String> {
        let mut files = self.memory_files.borrow_mut();
        let mut trash = self.memory_trash.borrow_mut();
        match op {
            crate::MemoryOp::Write { name, text } => {
                if files.contains_key(name) {
                    return Err(format!("{name} is there already"));
                }
                files.insert(name.into(), text.into());
                Ok(None)
            }
            crate::MemoryOp::Put { name, text } => {
                files.insert(name.into(), text.into());
                Ok(None)
            }
            crate::MemoryOp::Trash(name)
                if self.memory_refused.borrow().as_deref() == Some(name) =>
            {
                Err(format!("{name} is busy"))
            }
            crate::MemoryOp::Trash(name) => {
                let text = files.remove(name).ok_or_else(|| format!("no {name}"))?;
                let id = trash.iter().map(|t| t.0).max().unwrap_or(0) + 1;
                trash.push((id, name.into(), text, self.clock.get()));
                Ok(Some(id))
            }
            crate::MemoryOp::Restore(id) => {
                let at = trash
                    .iter()
                    .position(|t| t.0 == id)
                    .ok_or_else(|| format!("no trash item {id}"))?;
                let name = trash[at].1.clone();
                // TrashRestore takes a path, and brings back the newest there.
                if trash.iter().rposition(|t| t.1 == name) != Some(at) {
                    return Err(format!("a later {name} is in the trash"));
                }
                if files.contains_key(&name) {
                    return Err(format!("{name} is there already"));
                }
                check(&trash[at].2)?;
                let (_, name, text, _) = trash.remove(at);
                files.insert(name, text);
                Ok(None)
            }
        }
    }
}
