//! The dynamic table (RFC 7541 2.3.2 and 4) and index lookup, shared by the
//! decoder and the encoder.

use alloc::collections::VecDeque;
use alloc::vec::Vec;

use crate::Error;
use crate::stable::STATIC;

/// One entry: the name, then the value, in a single allocation.
struct Entry {
    buf: Vec<u8>,
    name_len: usize,
}

impl Entry {
    fn name(&self) -> &[u8] {
        &self.buf[..self.name_len]
    }
    fn value(&self) -> &[u8] {
        &self.buf[self.name_len..]
    }
    fn size(&self) -> usize {
        self.buf.len() + 32
    }
}

pub(crate) struct Table {
    /// Newest first: index 62 is `entries[0]`.
    entries: VecDeque<Entry>,
    /// The sum of the entries' sizes.
    size: usize,
    max: usize,
}

impl Table {
    pub(crate) fn new(max: usize) -> Self {
        Table {
            entries: VecDeque::new(),
            size: 0,
            max,
        }
    }

    pub(crate) fn max(&self) -> usize {
        self.max
    }

    /// The octets the entries take, each counted as name + value + 32.
    pub(crate) fn size(&self) -> usize {
        self.size
    }

    /// Entries now held (at most `max / 32`).
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    /// Set the maximum, evicting oldest entries until it fits. Returns the
    /// number evicted.
    pub(crate) fn resize(&mut self, max: usize) -> usize {
        self.max = max;
        self.evict(0)
    }

    /// Evict oldest entries until `extra` more octets fit.
    fn evict(&mut self, extra: usize) -> usize {
        let mut n = 0;
        while self.size + extra > self.max {
            match self.entries.pop_back() {
                Some(e) => self.size -= e.size(),
                None => break,
            }
            n += 1;
        }
        n
    }

    /// Add a field as the newest entry (RFC 7541 4.4): evict first; one larger
    /// than the whole table empties it and is not added. Returns the number
    /// evicted.
    pub(crate) fn insert(&mut self, name: &[u8], value: &[u8]) -> usize {
        let size = name.len() + value.len() + 32;
        let n = self.evict(size);
        if size <= self.max {
            let mut buf = Vec::with_capacity(name.len() + value.len());
            buf.extend_from_slice(name);
            buf.extend_from_slice(value);
            self.size += size;
            self.entries.push_front(Entry {
                buf,
                name_len: name.len(),
            });
        }
        n
    }

    /// The field at `index` (1-based; 1 to 61 static, then the dynamic table,
    /// newest first).
    pub(crate) fn get(&self, index: usize) -> Result<(&[u8], &[u8]), Error> {
        match index {
            0 => Err(Error::InvalidIndex),
            1..=61 => Ok(STATIC[index - 1]),
            _ => self
                .entries
                .get(index - 62)
                .map(|e| (e.name(), e.value()))
                .ok_or(Error::InvalidIndex),
        }
    }

    /// The lowest index holding exactly this field, and the lowest holding this
    /// name. One pass over the 61 static entries and at most `max / 32`
    /// dynamic ones.
    pub(crate) fn find(&self, name: &[u8], value: &[u8]) -> (Option<usize>, Option<usize>) {
        let mut by_name = None;
        let dynamic = self.entries.iter().map(|e| (e.name(), e.value()));
        for (i, (n, v)) in STATIC.iter().copied().chain(dynamic).enumerate() {
            if n == name {
                if v == value {
                    return (Some(i + 1), by_name.or(Some(i + 1)));
                }
                by_name = by_name.or(Some(i + 1));
            }
        }
        (None, by_name)
    }
}
