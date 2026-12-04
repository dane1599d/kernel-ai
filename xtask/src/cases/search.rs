//! S3b: the search service, run by the built-in agent `index` (ADR 0013 §4).

use super::{TestCase, case};
use crate::blklog::Data;

/// A fresh `kai-data` disk: `fs`, the home folder and the `index` volume.
const DATA: Data = Data {
    nvme: false,
    log: None,
    gpt: true,
};

/// [`super::FORBID`], and what `search` says when a walk, its index or its
/// lease probe fails.
const SEARCH_FORBID: &[&str] = &[
    "pkg: FAIL",
    "cannot ask yet",
    "dropped a result",
    "did not reach the app",
    "supervision: supervisor died",
    super::ROOM_WARNING,
    "search: a walk failed",
    "search: the index did not",
    "search: the lease probe got no lease",
    "search: the home folder's rights could not be narrowed",
];

pub(super) const CASES: &[TestCase] = &[
    // On a disk with no embedder (`kernel/src/search_tests.rs`): `status` says
    // keyword only, a file written is indexed and one trashed leaves, search
    // holds no NetDest and only reads its home folder, and 200 lease checks
    // from ring 3 are timed against llm with no model.
    TestCase {
        server: false,
        expect: &[
            "up; search",
            "search: the lease probe: a lease check from search takes ",
            "search: opened a new index; ok keyword-only files 0 ",
            "search-index: status with no embedder: ok keyword-only files 0 ",
            "search-index: a file written is indexed: ok keyword-only files 1 ",
            "search-index: a file trashed left the index: ok keyword-only files 0 ",
            "search-index: search holds no NetDest and no route to state or the memory volume",
            "search-index: search's home folder reads and lists alone",
            "search-index: keyword only with no embedder, a file in and out of the index, no NetDest",
        ],
        forbid: SEARCH_FORBID,
        data: Some(DATA),
        ..case("search-index", "test=search-index")
    },
];
