//! Live components (M9a): what passes between a component host and the kernel's
//! version store and ledger, and the contract every component version implements.
//!
//! A component is a plain WebAssembly module run on wasmi by `comphost`, a ring-3
//! process named after the component. The kernel never runs WebAssembly: it keeps
//! the versions (from boot modules), and a ledger of which version is active, with
//! that version's last state checkpoint, so a host that dies restarts with its data.
//!
//! # The contract, `kai-lifecycle-1`
//!
//! Written as WIT for reference; it is bound by hand as core WebAssembly, with `i32`
//! values unless noted and results packed as `i64` `(ptr << 32) | len`:
//!
//! ```text
//! interface lifecycle {
//!     // Memory for an input; the callee owns and frees it. 0 means no memory.
//!     kai-alloc: func(len: u32) -> u32;
//!     // The state schema this version reads and writes (at least 1).
//!     kai-schema: func() -> u32;
//!     // Start empty. 0 is success.
//!     kai-init: func() -> u32;
//!     // Start from `state`, a CBOR [schema, body] written by any version: this is
//!     // the migration. 0 is success, 1 an unsupported schema, 2 bad state.
//!     kai-import: func(state: list<u8>, from-schema: u32) -> u32;
//!     // The state as CBOR [schema, body]; to-schema 0 means its own. -1 when it
//!     // cannot write that schema. Read-only.
//!     kai-export: func(to-schema: s32) -> s64;
//!     // Answer one request. The reply stays valid until the next call.
//!     kai-handle: func(request: list<u8>) -> list<u8>;
//!     // 0 healthy, otherwise a reason above 0. Read-only.
//!     kai-health: func() -> u32;
//!     // 0 when the version's own checks pass. Read-only.
//!     kai-self-test: func() -> u32;
//! }
//! // One log line, cut to 160 bytes.
//! kai.log: func(text: list<u8>);
//! // Optional, called by a panic handler just before it traps: where the panic
//! // happened, so the fault names the line. Of a longer path the last 256 bytes
//! // are read.
//! kai.panic: func(file: list<u8>, line: u32, column: u32);
//! ```
//!
//! A component has no clock, no randomness and no access to other services, so
//! running a request on two versions (probation runs both) has no side effects.

mod editing;

pub use editing::{
    Add, Control, Info, Put, Read, is_package_label, is_upload_label, package_label, put_label,
    read, relayable, upload_seq, valid_commit, valid_label,
};

/// Kinds of [`Event`] a host reports.
pub mod kind {
    /// The host started on the active version (from the checkpoint, or fresh).
    pub const RESTORED: u64 = 1;
    /// The active version's state changed.
    pub const CHECKPOINT: u64 = 2;
    /// A swap to a candidate version begins; carries the state at the update point.
    pub const BEGIN: u64 = 3;
    /// The candidate passed probation and is now the active version.
    pub const COMMIT: u64 = 4;
    /// The candidate was dropped; the active version stays.
    pub const ROLLBACK: u64 = 5;
    /// The active version failed on a request and was reloaded.
    pub const FAULT: u64 = 6;
    /// The checkpoint could not be restored; the component waits for `ctl reset`.
    pub const DISABLED: u64 = 7;
    /// The user chose to start a disabled component afresh.
    pub const RESET: u64 = 8;

    pub const fn name(kind: u64) -> &'static str {
        match kind {
            RESTORED => "restored",
            CHECKPOINT => "checkpoint",
            BEGIN => "begin",
            COMMIT => "commit",
            ROLLBACK => "rollback",
            FAULT => "fault",
            DISABLED => "disabled",
            RESET => "reset",
            _ => "unknown",
        }
    }
}

/// Why a swap rolled back or a version failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u64)]
pub enum Reason {
    /// The artifact's manifest is missing, malformed or for something else.
    Manifest = 1,
    /// The module did not validate or compile.
    Compile = 2,
    /// The module needs an import the host does not offer.
    Link = 3,
    /// A missing export, a wrong signature, or a result outside the rules.
    Abi = 4,
    /// The state could not be exported, or not in the schema claimed.
    Export = 5,
    /// The new version cannot read the old state and the old cannot write one it can.
    NoMigration = 6,
    /// The migration failed.
    Migrate = 7,
    SelfTest = 8,
    Health = 9,
    Trap = 10,
    /// It ran out of fuel: a loop that did not end.
    Fuel = 11,
    /// It asked for more memory than its limit.
    Memory = 12,
    /// A host function refused its arguments.
    Host = 13,
    /// The user rolled it back.
    Manual = 14,
    /// The host died during the swap.
    HostRestart = 15,
}

impl Reason {
    pub const ALL: [Reason; 15] = [
        Reason::Manifest,
        Reason::Compile,
        Reason::Link,
        Reason::Abi,
        Reason::Export,
        Reason::NoMigration,
        Reason::Migrate,
        Reason::SelfTest,
        Reason::Health,
        Reason::Trap,
        Reason::Fuel,
        Reason::Memory,
        Reason::Host,
        Reason::Manual,
        Reason::HostRestart,
    ];

    pub fn from_raw(raw: u64) -> Option<Self> {
        Self::ALL.into_iter().find(|reason| *reason as u64 == raw)
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Manifest => "manifest",
            Self::Compile => "compile",
            Self::Link => "link",
            Self::Abi => "abi",
            Self::Export => "export",
            Self::NoMigration => "no-migration",
            Self::Migrate => "migrate",
            Self::SelfTest => "self-test",
            Self::Health => "health",
            Self::Trap => "trap",
            Self::Fuel => "fuel",
            Self::Memory => "memory",
            Self::Host => "host",
            Self::Manual => "manual",
            Self::HostRestart => "host-restart",
        }
    }
}

/// [`Event`] flags.
pub mod flag {
    /// BEGIN: try a version that failed before.
    pub const FORCE: u64 = 1;
    /// ROLLBACK: both versions failed on the request, so the candidate is not blamed.
    pub const POISON: u64 = 2;
    /// FAULT: the active version was reloaded from the checkpoint.
    pub const RESTARTED: u64 = 4;
}

/// Ledger phases, as [`Restore::phase`].
pub mod phase {
    /// No version has run yet.
    pub const EMPTY: u64 = 0;
    pub const STEADY: u64 = 1;
    /// A swap was under way: the checkpoint still belongs to the active version.
    pub const SWAPPING: u64 = 2;
}

/// The ticket of a notice: an `effect-done` the OS sends an app for no effect it
/// queued, to say something it showed has changed. A host numbers an app's
/// tickets from 1, so 0 never answers an effect; the outcome is the notice,
/// [`NOTICE_FILES`] for now. A notice asks for nothing and grants nothing: an app
/// that wants the new state asks for it with the effects it already holds.
pub const NOTICE_TICKET: u32 = 0;
/// The notice that the person's files changed (made, moved, trashed or restored
/// by the OS, the AI, the Terminal or an undo): sent to an app whose package
/// declares `fs_list` among its effects, once however many changes came.
pub const NOTICE_FILES: &str = "files changed";
/// The Files app's effect for Open on a file: the shell has the Editor show it.
/// Not a registry row, so nothing the AI calls reaches it.
pub const SHELL_EDIT: &str = "shell_edit";
/// The one app that may ask for it: the plan line's name.
pub const FILES_APP: &str = "files-window";
/// Longest version label, `[a-z0-9-]{1,16}`.
pub const MAX_LABEL: usize = 16;
/// Largest artifact (module, manifest and source together).
pub const MAX_ARTIFACT: usize = 1024 * 1024;
/// Largest state checkpoint.
pub const MAX_CHECKPOINT: usize = 64 * 1024;
/// Longest detail text on an event.
pub const MAX_DETAIL: usize = 96;
/// Most components the kernel keeps versions and a ledger for.
pub const MAX_COMPONENTS: usize = 32;
/// Most versions of one component.
pub const MAX_VERSIONS: usize = 16;
/// Custom section holding the manifest.
pub const MANIFEST_SECTION: &str = "kai.manifest";
/// Custom section holding the bundled source.
pub const SOURCE_SECTION: &str = "kai.source";
/// Custom section holding the action rows (`kai-actions 1`), in `lifecycle 2`.
pub const ACTIONS_SECTION: &str = "kai.actions";
/// Requests starting with this are control requests, accepted only from the kernel.
pub const CONTROL_PREFIX: &str = "ctl ";
/// Asks a component host to show its app's window: answered by the host
/// itself, from anyone (the founder's second test, backlog item 2). Windows
/// the person closed, which comphost hid, come back as they were; one open is
/// left as it is; an app that closed its own is reloaded from its checkpoint,
/// so it shows its window as it does at start. An app with no desktop
/// answers `err no window` and is never reloaded.
pub const SHOW: &str = "kai-show 1";
/// The requests the kernel's APP_CALL forwards to an app for the supervisor,
/// by their first line: an action's call and its undo.
pub const APP_HEADERS: &[&str] = &["kai-call 1\n", "kai-undo 1\n"];
/// The requests APP_CALL forwards whole, a trailing newline allowed: the
/// app's rows (`kai-actions 1`) and [`SHOW`].
pub const APP_WHOLE: &[&str] = &["kai-actions 1", SHOW];

/// Whether APP_CALL forwards `request` to an app: one of [`APP_WHOLE`], or
/// one starting with one of [`APP_HEADERS`]. The kernel and the supervisor's
/// check (`supervise::appcall`) both use it, so a request the supervisor
/// sends is never refused below it.
/// What follows `err ` in the supervisor's answer to an `app-call` the app
/// never took in time: it never ran, so it may be sent once more.
pub const APP_TIMEOUT: &str = "timeout";
/// What follows `err ` when the app took the call and did not answer, or
/// died with it: it may have run, so it is never sent again on its own, and
/// what it did is not known (audit K #19).
pub const APP_UNANSWERED: &str = "unanswered";

/// Whether an `app-call` that failed with `why` (the supervisor's answer
/// after `err `) may be sent once more: only when the app never took it.
pub fn app_call_may_retry(why: &str) -> bool {
    why.starts_with(APP_TIMEOUT)
}

/// The shell's words for an `app-call` whose request to the supervisor itself
/// failed with `error`. The supervisor may have passed it on before the wait
/// ran out (TimedOut) or before it died holding it (Dead): that one is
/// [`APP_UNANSWERED`], never sent again; any other never left.
pub fn app_call_hop(error: crate::Error) -> alloc::string::String {
    use crate::Error;
    match error {
        Error::TimedOut | Error::Dead => alloc::format!(
            "{APP_UNANSWERED} the supervisor did not answer ({error:?}); the call may have run"
        ),
        _ => alloc::format!("the supervisor did not answer ({error:?})"),
    }
}

/// Whether an `app-call` that failed with `why` may have run all the same.
pub fn app_call_unanswered(why: &str) -> bool {
    why.starts_with(APP_UNANSWERED)
}

pub fn app_request(request: &[u8]) -> bool {
    let whole = request.strip_suffix(b"\n").unwrap_or(request);
    APP_WHOLE.iter().any(|w| w.as_bytes() == whole)
        || APP_HEADERS
            .iter()
            .any(|h| request.starts_with(h.as_bytes()))
}

/// Longest control request a PUBLISH holder may have relayed, after `ctl `.
pub const MAX_CONTROL: usize = 128;
/// Largest uploaded artifact (M9b); a notes artifact is about 72 KiB.
pub const MAX_UPLOAD: usize = 192 * 1024;
/// Uploads the store keeps per component: failed ones are evicted first, then the
/// oldest, never the active version or the candidate.
pub const KEEP_UPLOADS: usize = 5;
/// All uploads of all components together.
pub const MAX_UPLOAD_TOTAL: usize = 2 * 1024 * 1024;
/// All package versions of all components together (P4 task 1): they are
/// never evicted, so COMP_ADD refuses one past this, and no ring-3 service can
/// grow the kernel's heap without bound.
pub const MAX_PACKAGE_TOTAL: usize = 8 * 1024 * 1024;
/// Active versions the ledger remembers, for `:revert`.
pub const LINEAGE: usize = 6;
/// A git commit id: 40 lowercase hex digits.
pub const COMMIT_LEN: usize = 40;
/// Uploaded versions are labelled this and a number: `e1`, `e2`, ...
pub const UPLOAD_PREFIX: &str = "e";
/// Versions `pkg` adds from an installed package (P4 task 1) are labelled this
/// and the first 12 hex digits of the artifact's SHA-256: `p-0a1b2c3d4e5f`.
pub const PACKAGE_PREFIX: &str = "p-";
/// An upload's source: at most this many bytes, files, and lines in a file. The
/// editor keeps to the same limits, so the kernel's change view stays bounded.
pub const UPLOAD_SOURCE_MAX: usize = 60 * 1024;
pub const UPLOAD_FILES_MAX: usize = 16;
pub const UPLOAD_LINES_MAX: usize = 4000;

/// Argument of [`crate::call::COMP_EVENT`].
#[derive(Clone, Copy, Debug, Default)]
#[repr(C)]
pub struct Event {
    /// A [`kind`].
    pub kind: u64,
    /// A [`Reason`] for ROLLBACK, FAULT and DISABLED; 0 otherwise.
    pub reason: u64,
    /// The version: RESTORED's active, BEGIN's, COMMIT's and ROLLBACK's candidate.
    pub label_ptr: u64,
    pub label_len: u64,
    /// The schema of `blob` (RESTORED, CHECKPOINT, BEGIN and COMMIT).
    pub schema: u64,
    /// Requests served by the candidate during probation (COMMIT, ROLLBACK).
    pub served: u64,
    /// Requests where the candidate answered `err` and the active version `ok`.
    pub regressions: u64,
    /// [`flag`] bits.
    pub flags: u64,
    /// State, CBOR `[schema, body]`, at most [`MAX_CHECKPOINT`].
    pub blob_ptr: u64,
    pub blob_len: u64,
    /// Text for the log, at most [`MAX_DETAIL`].
    pub detail_ptr: u64,
    pub detail_len: u64,
}

/// Filled in by [`crate::call::COMP_RESTORE`].
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct Restore {
    /// A [`phase`].
    pub phase: u64,
    /// Schema of the checkpoint.
    pub schema: u64,
    /// Commits so far.
    pub generation: u64,
    pub checkpoint_len: u64,
    /// 1 when the component is disabled.
    pub flags: u64,
    pub active_len: u64,
    pub candidate_len: u64,
    pub active: [u8; MAX_LABEL],
    pub candidate: [u8; MAX_LABEL],
    /// The component: the name of the process asking.
    pub name_len: u64,
    pub name: [u8; crate::MAX_NAME],
}

impl Restore {
    pub const DISABLED: u64 = 1;

    pub const fn empty() -> Self {
        Self {
            phase: phase::EMPTY,
            schema: 0,
            generation: 0,
            checkpoint_len: 0,
            flags: 0,
            active_len: 0,
            candidate_len: 0,
            active: [0; MAX_LABEL],
            candidate: [0; MAX_LABEL],
            name_len: 0,
            name: [0; crate::MAX_NAME],
        }
    }

    pub fn active(&self) -> &str {
        label_text(&self.active, self.active_len)
    }

    pub fn candidate(&self) -> &str {
        label_text(&self.candidate, self.candidate_len)
    }

    pub fn name(&self) -> &str {
        let len = (self.name_len as usize).min(crate::MAX_NAME);
        core::str::from_utf8(&self.name[..len]).unwrap_or("")
    }
}

fn label_text(bytes: &[u8; MAX_LABEL], len: u64) -> &str {
    let len = (len as usize).min(MAX_LABEL);
    core::str::from_utf8(&bytes[..len]).unwrap_or("")
}

const _: () = {
    assert!(core::mem::size_of::<Event>() == 12 * 8);
    assert!(core::mem::size_of::<Restore>() == 8 * 8 + 2 * MAX_LABEL + crate::MAX_NAME);
    assert!(core::mem::size_of::<Put>() == 8 * 8);
    assert!(core::mem::size_of::<Read>() == 7 * 8);
    assert!(core::mem::size_of::<Info>() == 7 * 8 + 3 * MAX_LABEL);
    assert!(core::mem::size_of::<Control>() == 6 * 8);
};

#[cfg(test)]
mod tests;
