//! The browser's history: visits per URL, a recency score to rank them, and
//! deletion by time range or by site.
//!
//! URLs are taken only as a URL parser serializes them (see [`History::visit`]),
//! so each page has one spelling here and `delete_site` sees every host as
//! it is. Each URL is held once, shared by the entry and the index that finds
//! the least recent. A byte budget over URLs and titles bounds it all.

use crate::text::{self, Refused};
use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

/// The latest visit time taken: the last second of the year 9999. Later ones
/// are held to it, so every visit can be deleted by a range and evicted.
pub const MAX_TIME: u64 = 253_402_300_799;

/// The ceilings of a [`History`]. The defaults fit a 512 MiB guest: at most
/// 16 MiB of URLs and titles, and 32 visit times for each of 50,000 URLs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistoryLimits {
    /// URLs kept. Past it the one visited least recently is forgotten.
    pub max_entries: usize,
    /// The bytes of every URL and title together. Past it the least recently
    /// visited are forgotten until the new one fits.
    pub max_bytes: usize,
    /// Visit times kept per URL. Older visits are only counted.
    pub max_visits: usize,
    /// The characters of a title.
    pub max_title: usize,
    /// The bytes of a URL.
    pub max_url: usize,
}

impl Default for HistoryLimits {
    fn default() -> Self {
        HistoryLimits {
            max_entries: 50_000,
            max_bytes: 16 << 20,
            max_visits: 32,
            max_title: 512,
            max_url: 8 << 10,
        }
    }
}

/// One URL's history.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    /// The title of the latest visit that gave one.
    pub title: String,
    /// When that visit was.
    title_at: u64,
    /// The most recent visits, in seconds since 1970, oldest first.
    visits: VecDeque<u64>,
    /// Visits older than every one in `visits`, counted but not kept.
    older: u64,
    /// The oldest and newest of those.
    older_first: u64,
    older_last: u64,
}

/// How many of the most recent visits the score samples.
const SAMPLE: usize = 10;

/// A visit's weight by its age, in Firefox's frecency buckets.
fn weight(age: u64) -> u64 {
    const DAY: u64 = 86_400;
    match age / DAY {
        0..4 => 100,
        4..14 => 70,
        14..31 => 50,
        31..90 => 30,
        _ => 10,
    }
}

impl Entry {
    /// Every visit, kept or only counted.
    pub fn count(&self) -> u64 {
        self.older.saturating_add(self.visits.len() as u64)
    }

    /// The most recent visit, kept or, once only counted ones are left, the
    /// newest of those.
    pub fn last(&self) -> u64 {
        self.visits.back().copied().unwrap_or(self.older_last)
    }

    /// The visit times kept, oldest first.
    pub fn visits(&self) -> impl Iterator<Item = u64> + '_ {
        self.visits.iter().copied()
    }

    /// The recency score at `now`: the visit count times the mean weight of
    /// the ten most recent visits (or of the newest counted one, if none is
    /// kept). A visit after `now` (a clock that stepped back) weighs as one
    /// made now.
    pub fn score(&self, now: u64) -> u64 {
        let sample = self.visits.iter().rev().take(SAMPLE);
        let n = sample.len() as u64;
        if n == 0 {
            let w = if self.older > 0 {
                weight(now.saturating_sub(self.older_last))
            } else {
                0
            };
            return self.count().saturating_mul(w);
        }
        let total: u64 = sample.map(|v| weight(now.saturating_sub(*v))).sum();
        self.count().saturating_mul(total) / n
    }

    /// Adds a visit at `at`, keeping at most `max` times.
    fn add(&mut self, at: u64, max: usize) {
        // A clock that stepped back gives a visit older than the last; it
        // goes in its place, so the visits stay in order.
        let at_index = self.visits.partition_point(|v| *v <= at);
        if self.visits.len() < max {
            self.visits.insert(at_index, at);
            return;
        }
        let dropped = if at_index == 0 {
            at
        } else {
            let oldest = self.visits.pop_front().unwrap_or(at);
            self.visits.insert(at_index - 1, at);
            oldest
        };
        if self.older == 0 {
            self.older_first = dropped;
            self.older_last = dropped;
        } else {
            self.older_first = self.older_first.min(dropped);
            self.older_last = self.older_last.max(dropped);
        }
        self.older = self.older.saturating_add(1);
    }
}

/// Visits per URL, only for http and https URLs as a URL parser writes them.
#[derive(Clone, Debug, Default)]
pub struct History {
    limits: HistoryLimits,
    entries: BTreeMap<Arc<str>, Entry>,
    /// Every entry by its last visit, to find the least recent at once. The
    /// URL is the entry's own, shared.
    by_last: BTreeSet<(u64, Arc<str>)>,
    /// The bytes of every URL and title.
    bytes: usize,
}

impl History {
    pub fn new(limits: HistoryLimits) -> Self {
        History {
            limits,
            ..History::default()
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The bytes of every URL and title, of [`HistoryLimits::max_bytes`].
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// `url` cleaned as [`clean_url`](crate::clean_url) cleans it, if it is
    /// as a URL parser serializes it.
    fn key(&self, url: &str) -> Result<String, Refused> {
        let url = text::clean_url(url, self.limits.max_url)?;
        if !text::serialized(&url) {
            return Err(Refused::Invalid);
        }
        Ok(url)
    }

    /// The entry for `url`.
    pub fn get(&self, url: &str) -> Option<&Entry> {
        self.entries.get(self.key(url).ok()?.as_str())
    }

    /// Forgets `url`'s entry.
    fn forget(&mut self, url: &str) -> Option<Entry> {
        let (key, e) = self.entries.remove_entry(url)?;
        self.bytes = self.bytes.saturating_sub(key.len() + e.title.len());
        self.by_last.remove(&(e.last(), key));
        Some(e)
    }

    /// Forgets the least recently visited entry other than `keep`. Whether
    /// there was one.
    fn evict(&mut self, keep: Option<&str>) -> bool {
        let oldest = self.by_last.iter().find(|(_, u)| Some(&**u) != keep);
        let Some((_, url)) = oldest.cloned() else {
            return false;
        };
        self.forget(&url).is_some()
    }

    /// Records a visit to `url` at `at`, with the page's `title` (an empty
    /// one keeps the title from before, and a visit older than the one that
    /// gave the title doesn't replace it). Times past [`MAX_TIME`] are held
    /// to it.
    ///
    /// `url` must be http or https, as a URL parser serializes it: a
    /// lowercase scheme and host, `//` and a host, ASCII only (the host in
    /// punycode, the rest percent-encoded), and no `\`, `%` in the host,
    /// space or control. Anything else is refused and nothing is recorded,
    /// so one page never has two entries that `delete_site` sees apart. So
    /// is a URL longer than [`HistoryLimits::max_bytes`] alone; a title that
    /// wouldn't fit beside its URL is dropped.
    pub fn visit(&mut self, url: &str, title: &str, at: u64) -> Result<(), Refused> {
        let at = at.min(MAX_TIME);
        let url = self.key(url)?;
        let limits = self.limits;
        if url.len() > limits.max_bytes {
            // It could never fit, so nothing is evicted for it.
            return Err(Refused::Invalid);
        }
        let mut title = text::clean_title(title, limits.max_title);
        if url.len() + title.len() > limits.max_bytes {
            title = String::new();
        }
        // Kept for years, so without the slack it was built with.
        title.shrink_to_fit();
        if limits.max_entries == 0 {
            return Ok(());
        }
        let found = self.entries.get_key_value(url.as_str());
        let takes_title = !title.is_empty() && found.is_none_or(|(_, e)| at >= e.title_at);
        let old_title = found.map_or(0, |(_, e)| e.title.len());
        let grow = match found {
            None => url.len() + title.len(),
            Some(_) if takes_title => title.len().saturating_sub(old_title),
            Some(_) => 0,
        };
        if found.is_none() {
            while self.entries.len() >= limits.max_entries && self.evict(None) {}
        }
        while self.bytes + grow > limits.max_bytes && self.evict(Some(&url)) {}
        let key: Arc<str> = match self.entries.get_key_value(url.as_str()) {
            Some((k, _)) => k.clone(),
            None => {
                self.bytes += url.len();
                Arc::from(url)
            }
        };
        let entry = self.entries.entry(key.clone()).or_default();
        let had = !entry.visits.is_empty() || entry.older > 0;
        let before = entry.last();
        if takes_title {
            self.bytes = self.bytes - entry.title.len() + title.len();
            entry.title = title;
            entry.title_at = at;
        }
        entry.add(at, limits.max_visits);
        let after = entry.last();
        if had {
            self.by_last.remove(&(before, key.clone()));
        }
        self.by_last.insert((after, key));
        Ok(())
    }

    /// The `n` entries with the highest score at `now`, highest first; ties go
    /// to the more recent.
    pub fn top(&self, now: u64, n: usize) -> Vec<(&str, &Entry)> {
        let mut all: Vec<(u64, u64, &str, &Entry)> = self
            .entries
            .iter()
            .map(|(url, e)| (e.score(now), e.last(), &**url, e))
            .collect();
        all.sort_unstable_by(|a, b| (b.0, b.1, a.2).cmp(&(a.0, a.1, b.2)));
        all.into_iter()
            .take(n)
            .map(|(_, _, url, e)| (url, e))
            .collect()
    }

    /// Deletes every visit in `from..to`. Visits only counted (past
    /// [`HistoryLimits::max_visits`]) have no times, only the oldest and
    /// newest of them; if the range overlaps those they all go, since any of
    /// them may be in it, and otherwise none do. A title given by a visit in
    /// the range goes too. An entry left with no visits is removed. The
    /// number of entries removed.
    pub fn delete_range(&mut self, from: u64, to: u64) -> usize {
        if from >= to {
            return 0;
        }
        let before = self.entries.len();
        let by_last = &mut self.by_last;
        let bytes = &mut self.bytes;
        self.entries.retain(|url, e| {
            let last = e.last();
            if e.older > 0 && from <= e.older_last && e.older_first < to {
                e.older = 0;
                e.older_first = 0;
                e.older_last = 0;
            }
            e.visits.retain(|v| !(from..to).contains(v));
            if (from..to).contains(&e.title_at) && !e.title.is_empty() {
                *bytes = bytes.saturating_sub(e.title.len());
                e.title = String::new();
                e.title_at = 0;
            }
            let keep = !e.visits.is_empty() || e.older > 0;
            if !keep {
                *bytes = bytes.saturating_sub(url.len() + e.title.len());
            }
            if !keep || e.last() != last {
                by_last.remove(&(last, url.clone()));
                if keep {
                    by_last.insert((e.last(), url.clone()));
                }
            }
            keep
        });
        before - self.entries.len()
    }

    /// Deletes every entry whose host is `site` or under it ("example.com"
    /// takes "www.example.com" too). `site` is ASCII, as hosts are kept here:
    /// a name with other letters is given in punycode (`xn--…`). The number
    /// removed.
    pub fn delete_site(&mut self, site: &str) -> usize {
        let mut site = String::from(site.trim_end_matches('.'));
        site.make_ascii_lowercase();
        if site.is_empty() {
            return 0;
        }
        let gone: Vec<Arc<str>> = self
            .entries
            .keys()
            .filter(|url| text::host(url).is_some_and(|h| text::on_site(&h, &site)))
            .cloned()
            .collect();
        for url in &gone {
            self.forget(url);
        }
        gone.len()
    }

    /// Deletes one URL. Whether it was there.
    pub fn remove(&mut self, url: &str) -> bool {
        let Ok(url) = self.key(url) else {
            return false;
        };
        self.forget(&url).is_some()
    }

    /// Everything.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.by_last.clear();
        self.bytes = 0;
    }
}
