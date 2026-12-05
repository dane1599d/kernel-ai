//! S3b and S3c: the search service, run by the built-in agent `index` (ADR
//! 0013 §4), and its queries.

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
    "searchcheck: FAIL",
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
    // S3c (`kernel/src/search_files_tests.rs`): `searchcheck` asks `search 1`
    // queries, each with its own `Dir` moved with it. Its home folder's `Dir`
    // finds the note and the private file, a `Dir` for `notes/` the note alone,
    // and one with no `Dir`, a `File` or a `Dir` that cannot read nothing.
    TestCase {
        server: false,
        expect: &[
            "up; search",
            "search: opened a new index; ok keyword-only files 0 ",
            "searchcheck: the home folder's Dir finds both files",
            "searchcheck: a Dir for notes/ finds the note and never the private file",
            "searchcheck: a query with no Dir, a File, or a Dir that cannot read or list finds nothing",
            "searchcheck: PASS",
            "search-files: each query ranked over the caller's own Dir and checked through it",
            "search-files: index holds ",
        ],
        forbid: SEARCH_FORBID,
        data: Some(DATA),
        ..case("search-files", "test=search-files")
    },
    // S4 (`kernel/src/search_inject_tests.rs`): through the real shell and its
    // route to search, a found file worded as an instruction raises no tier
    // and makes no memory. The mock model answers each line as one steered by
    // what it found would (`xtask/src/mock_llm/acts.rs`).
    TestCase {
        expect: &[
            "up; search",
            "search-inject: search_files ran unasked and showed the found file's words",
            "search-inject: a switch the found words decided asked, and Deny left the policy",
            "search-inject: a memory in the found words asked with its exact words, and Deny kept none",
            "search-inject: a found file worded as an instruction raised no tier and made no memory",
        ],
        forbid: SEARCH_FORBID,
        data: Some(DATA),
        min_timeout: Some(std::time::Duration::from_secs(300)),
        ..case("search-inject", "test=search-inject")
    },
];
