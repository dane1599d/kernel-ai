//! The browser's history: visits per URL, a recency score to rank them, and
//! deletion by time range or by site.

use crate::text::{self, Refused};
use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::string::String;
use alloc::vec::Vec;

/// The ceilings of a [`History`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistoryLimits {
    /// URLs kept. Past it the one visited least recently is forgotten.
    pub max_entries: usize,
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
            max_entries: 100_000,
            max_visits: 64,
            max_title: 1024,
            max_url: 8 << 10,
        }
    }
}

/// One URL's history.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    /// The last title the page had that was not empty.
    pub title: String,
    /// The most recent visits, in seconds since 1970, oldest first.
    visits: VecDeque<u64>,
    /// Visits older than every one in `visits`, counted but not kept.
    older: u64,
    /// The newest of those.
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

    /// The most recent visit.
    pub fn last(&self) -> u64 {
        self.visits.back().copied().unwrap_or(0)
    }

    /// The visit times kept, oldest first.
    pub fn visits(&self) -> impl Iterator<Item = u64> + '_ {
        self.visits.iter().copied()
    }

    /// The recency score at `now`: the visit count times the mean weight of
    /// the ten most recent visits. A visit after `now` (a clock that stepped
    /// back) weighs as one made now.
    pub fn score(&self, now: u64) -> u64 {
        let sample = self.visits.iter().rev().take(SAMPLE);
        let n = sample.len() as u64;
        if n == 0 {
            return 0;
        }
        let total: u64 = sample.map(|v| weight(now.saturating_sub(*v))).sum();
        self.count().saturating_mul(total) / n
    }
}

/// Visits per URL, only for http and https URLs.
#[derive(Clone, Debug, Default)]
pub struct History {
    limits: HistoryLimits,
    entries: BTreeMap<String, Entry>,
    /// Every entry by its last visit, to find the least recent at once.
    by_last: BTreeSet<(u64, String)>,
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

    /// The entry for `url`, which is matched as written after cleaning.
    pub fn get(&self, url: &str) -> Option<&Entry> {
        let url = text::clean_url(url, self.limits.max_url).ok()?;
        self.entries.get(&url)
    }

    /// Records a visit to `url` at `at`, with the page's `title` (an empty
    /// one keeps the title from before). A URL that isn't http or https is
    /// refused and nothing is recorded.
    pub fn visit(&mut self, url: &str, title: &str, at: u64) -> Result<(), Refused> {
        let url = text::clean_url(url, self.limits.max_url)?;
        let title = text::clean_title(title, self.limits.max_title);
        if !self.entries.contains_key(&url) {
            if self.limits.max_entries == 0 {
                return Ok(());
            }
            if self.entries.len() >= self.limits.max_entries
                && let Some((_, oldest)) = self.by_last.pop_first()
            {
                self.entries.remove(&oldest);
            }
        }
        let max_visits = self.limits.max_visits;
        let entry = self.entries.entry(url.clone()).or_default();
        let before = entry.last();
        let had = !entry.visits.is_empty() || entry.older > 0;
        if !title.is_empty() {
            entry.title = title;
        }
        // A clock that stepped back gives a visit older than the last; it
        // goes in its place, so the visits stay in order.
        let at_index = entry.visits.partition_point(|v| *v <= at);
        if entry.visits.len() >= max_visits {
            let dropped = if at_index == 0 {
                at
            } else {
                let oldest = entry.visits.pop_front().unwrap_or(at);
                entry.visits.insert(at_index - 1, at);
                oldest
            };
            entry.older = entry.older.saturating_add(1);
            entry.older_last = entry.older_last.max(dropped);
        } else {
            entry.visits.insert(at_index, at);
        }
        let after = entry.last();
        if had {
            self.by_last.remove(&(before, url.clone()));
        }
        self.by_last.insert((after, url));
        Ok(())
    }

    /// The `n` entries with the highest score at `now`, highest first; ties go
    /// to the more recent.
    pub fn top(&self, now: u64, n: usize) -> Vec<(&str, &Entry)> {
        let mut all: Vec<(u64, u64, &str, &Entry)> = self
            .entries
            .iter()
            .map(|(url, e)| (e.score(now), e.last(), url.as_str(), e))
            .collect();
        all.sort_unstable_by(|a, b| (b.0, b.1, a.2).cmp(&(a.0, a.1, b.2)));
        all.into_iter()
            .take(n)
            .map(|(_, _, url, e)| (url, e))
            .collect()
    }

    /// Deletes every visit in `from..to`. Visits only counted (past
    /// [`HistoryLimits::max_visits`]) have no times, only the newest of them;
    /// if the range starts at or before that one they all go, since any of
    /// them may be in it. An entry left with no visits is removed.
    /// The number of entries removed.
    pub fn delete_range(&mut self, from: u64, to: u64) -> usize {
        if from >= to {
            return 0;
        }
        let before = self.entries.len();
        let by_last = &mut self.by_last;
        self.entries.retain(|url, e| {
            let last = e.last();
            if e.older > 0 && from <= e.older_last {
                e.older = 0;
                e.older_last = 0;
            }
            e.visits.retain(|v| !(from..to).contains(v));
            let keep = !e.visits.is_empty() || e.older > 0;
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
    /// takes "www.example.com" too). The number removed.
    pub fn delete_site(&mut self, site: &str) -> usize {
        let mut site = String::from(site.trim_end_matches('.'));
        site.make_ascii_lowercase();
        if site.is_empty() {
            return 0;
        }
        let before = self.entries.len();
        let by_last = &mut self.by_last;
        self.entries.retain(|url, e| {
            let gone = text::host(url).is_some_and(|h| text::on_site(&h, &site));
            if gone {
                by_last.remove(&(e.last(), url.clone()));
            }
            !gone
        });
        before - self.entries.len()
    }

    /// Deletes one URL. Whether it was there.
    pub fn remove(&mut self, url: &str) -> bool {
        let Ok(url) = text::clean_url(url, self.limits.max_url) else {
            return false;
        };
        let Some(e) = self.entries.remove(&url) else {
            return false;
        };
        self.by_last.remove(&(e.last(), url));
        true
    }

    /// Everything.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.by_last.clear();
    }
}
