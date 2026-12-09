//! What each site, and the whole area, holds: partitions and code units.
//!
//! Every change to a partition's size goes through [`Budget::fits`] first and
//! [`Budget::apply`] after, so the sums are always the partitions' own.

use crate::{Limits, StorageKey};
use alloc::collections::BTreeMap;

#[derive(Clone, Copy, Default)]
struct SiteUse {
    partitions: usize,
    units: usize,
}

pub(crate) struct Budget<S> {
    sites: BTreeMap<S, SiteUse>,
    partitions: usize,
    units: usize,
}

impl<S> Default for Budget<S> {
    fn default() -> Self {
        Budget {
            sites: BTreeMap::new(),
            partitions: 0,
            units: 0,
        }
    }
}

impl<S: Ord + Clone> Budget<S> {
    /// The code units the whole area holds.
    pub(crate) fn units(&self) -> usize {
        self.units
    }

    /// Whether a partition of `key`'s site can go from `before` code units to
    /// `after` (`None`: no partition). Growth is checked against the site's
    /// partitions and units first, then against the area's, which are a
    /// memory bound only. Shrinking always fits.
    pub(crate) fn fits<K>(
        &self,
        limits: &Limits,
        key: &K,
        before: Option<usize>,
        after: Option<usize>,
    ) -> bool
    where
        K: StorageKey<Site = S>,
    {
        let site = self.sites.get(key.site()).copied().unwrap_or_default();
        if before.is_none() && after.is_some() {
            let room = site.partitions < limits.max_site_partitions
                && self.partitions < limits.max_partitions;
            if !room {
                return false;
            }
        }
        let (b, a) = (before.unwrap_or(0), after.unwrap_or(0));
        if a <= b {
            return true;
        }
        let grow = a - b;
        site.units
            .checked_add(grow)
            .is_some_and(|n| n <= limits.site_quota)
            && self
                .units
                .checked_add(grow)
                .is_some_and(|n| n <= limits.area_quota)
    }

    /// Records that a partition of `key`'s site went from `before` to `after`.
    pub(crate) fn apply<K>(&mut self, key: &K, before: Option<usize>, after: Option<usize>)
    where
        K: StorageKey<Site = S>,
    {
        if before.is_none() && after.is_none() {
            return;
        }
        let (b, a) = (before.unwrap_or(0), after.unwrap_or(0));
        self.units = self.units - b + a;
        if !self.sites.contains_key(key.site()) {
            self.sites.insert(key.site().clone(), SiteUse::default());
        }
        let Some(site) = self.sites.get_mut(key.site()) else {
            return;
        };
        site.units = site.units - b + a;
        match (before, after) {
            (None, Some(_)) => {
                site.partitions += 1;
                self.partitions += 1;
            }
            (Some(_), None) => {
                site.partitions -= 1;
                self.partitions -= 1;
            }
            _ => {}
        }
        if site.partitions == 0 {
            self.sites.remove(key.site());
        }
    }
}
