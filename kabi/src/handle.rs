//! Handles (ADR 0001 D1): a process holds one for each thing it may use, and the
//! kernel checks it on every call. A handle can be narrowed or passed on, never
//! widened. P1 task 5 brings the table, the startup handles a process gets from
//! its capability bits, and the calls that read and narrow them; the grant tree
//! and handle IPC follow in later tasks.

use bitflags::bitflags;

/// The ABI version (ADR 0001 D10): additions bump the minor, a removal or a
/// changed meaning bumps the major. Every in-tree ELF carries it in a "KAI" note,
/// and the loader refuses another major or a newer minor.
///
/// One written exception: 1.1 retired RESOLVE (37) and `cap::RESOLVE` for
/// RESOLVE_ON on a `NetDest` handle without a major bump (decisions, P5 task 1).
/// Its only callers were programs built into the image, which update with the
/// kernel; apps reach the OS through WIT, never raw calls; and no outside
/// package exists before v1.0. Any later change to an existing call's meaning
/// bumps the major.
///
/// Recorded beside it, with no bump: a new refusal that only makes a call keep
/// a meaning already written. Audit K #17's on RESOLVE_ON was one. Within 1.5,
/// GRANT_DUP refuses with Permission to give a handle that is under a grant
/// node again under a node outside it, so GRANT_REVOKE of the source's
/// node still reaches the copy (bug hunt 2's H2-18; decision row
/// `2026-11-25-grant-revoke-reaches-derived-handles`). No in-tree caller did so.
///
/// A second exception, within 1.9 (decision row
/// `2026-11-25-net-closing-streams`): NET_CONNECT may now wait, at most 6 s, for
/// closed streams to free a slot, and answer Interrupted; NET_CLOSE gives what
/// was sent 5 s to go out, then resets the stream. No bump, because every
/// caller of the two is a program in this tree, built with the kernel.
///
/// 1.7 (P3, agents in comphost): SPAWN's second argument is a packaged
/// agent's badge for a plan line whose `agent=` is [`agent::PACKAGED`], at
/// least [`agent::FIRST_PACKAGED`]. 0 is no badge, the meaning it had for
/// every caller before 1.7, which passed 0 there (`user::sys::spawn`).
///
/// 1.8 (P5 task 14, agents' network budgets): SPAWN's third and fourth
/// arguments are the address and length of a packaged agent's network,
/// `<dest> <mib>` (`supervise::agentnet`), for a plan line whose `agent=` is
/// [`agent::PACKAGED`]. Length 0 is none: the agent gets no `NetDest`. Every
/// caller before 1.8 passed 0 in both (`user::sys::spawn`), and before 1.8
/// such a line was never given one but by its own `netdest=`.
///
/// 1.9 (the search service in the system plan): STARTUP lists up to
/// [`MAX_STARTUP`] handles, 20 where it was 16, so the system's shell holds a
/// route to `index` beside its others and its `NetDest`. A program from
/// before passes a buffer of 16 and gets the count as always; no plan line
/// before 1.9 gave a process more than 16, so none loses a handle.
pub const ABI: (u32, u32) = (1, 9);

/// The name of the ELF note that carries [`ABI`], and its type.
pub const NOTE_NAME: &[u8; 4] = b"KAI\0";
pub const NOTE_TYPE: u32 = 1;

/// Entries a table starts with, and the most it grows to.
pub const TABLE_START: usize = 256;
pub const TABLE_MAX: usize = 4096;
/// Bits of a handle that index the table; the rest are the slot's generation.
pub const INDEX_BITS: u32 = 12;
/// Startup handles a process gets at most, one or two per capability bit, its
/// routes, its folders and its `NetDest` (ABI 1.9; 16 before). The kernel
/// keeps room for this many per process (4 bytes each), and a program lists
/// them into an array of this size.
pub const MAX_STARTUP: usize = 20;

/// A handle as ring 3 holds it. 0 is never valid. Bits 0-11 are the table index
/// and bits 12-31 the slot's generation, so a closed handle stays dead even after
/// its slot is reused.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct Handle(pub u32);

impl Handle {
    pub const NONE: Handle = Handle(0);

    /// The handle for table entry `index` at `generation` (1 or more).
    pub const fn new(index: usize, generation: u32) -> Handle {
        Handle((generation << INDEX_BITS) | index as u32)
    }

    pub const fn index(self) -> usize {
        (self.0 & ((1 << INDEX_BITS) - 1)) as usize
    }

    pub const fn generation(self) -> u32 {
        self.0 >> INDEX_BITS
    }
}

/// What a handle names (ADR 0001 D2). The numbers are ABI.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u32)]
pub enum Kind {
    /// One process: its own, for THREADS.
    Process = 1,
    /// The right to start and stop processes.
    Job = 2,
    /// A server's receive side, for its own service name.
    Endpoint = 3,
    /// A client route to a service.
    Service = 4,
    /// A node in the grant tree.
    Grant = 5,
    /// The scheduler policy.
    Sched = 6,
    /// The model window.
    Model = 7,
    /// One live component's versions and ledger.
    Component = 8,
    /// The component store.
    Store = 9,
    /// The build service.
    Build = 10,
    /// A fixed network destination.
    NetDest = 11,
    /// Shared pages.
    Shm = 12,
    /// One disk partition, `kai-data` ([`crate::part`]): the `fs` service's only.
    Partition = 13,
    /// A folder, served by `fs`; badge (volume, object id) ([`crate::fs`]).
    Dir = 14,
    /// A file, served by `fs`; badge (volume, object id).
    File = 15,
    /// The screen ([`crate::display`]): only `desktop`'s. Numbered at merge,
    /// after P2's Partition (13) and the fs service's Dir and File (14, 15).
    Display = 16,
    /// The kernel's input queue: only `desktop`'s.
    Input = 17,
    /// The kernel console's rows, to read: only `term`'s.
    Term = 18,
    /// The slots and the boot record ([`crate::update`]): only `updated`'s.
    /// Numbered at merge, after the terminal window's `Term` (18, #252).
    Update = 19,
    /// The asks waiting for `desktop`'s card, to read and answer: only
    /// `desktop`'s. Numbered at merge, after `Update` (19, #268).
    Ask = 20,
    /// The edit service, through the kernel's journal ([`crate::call::EDIT_CALL`]):
    /// only `comphost`'s, for the editor app's `edit` grant. Numbered at merge,
    /// after `Ask` (20, #268).
    Edit = 21,
    /// A TCP stream on a `NetDest` ([`crate::call::NET_CONNECT`]): its
    /// owner's only, never duplicated or moved. Numbered at merge, after
    /// `Edit` (21).
    Stream = 22,
    /// Restarting the machine ([`crate::call::POWER_REBOOT`]), for
    /// [`crate::cap::POWER`]'s holder. Numbered at merge, after `Stream` (22).
    Power = 23,
}

impl Kind {
    pub const ALL: [Kind; 23] = [
        Kind::Process,
        Kind::Job,
        Kind::Endpoint,
        Kind::Service,
        Kind::Grant,
        Kind::Sched,
        Kind::Model,
        Kind::Component,
        Kind::Store,
        Kind::Build,
        Kind::NetDest,
        Kind::Shm,
        Kind::Partition,
        Kind::Dir,
        Kind::File,
        Kind::Display,
        Kind::Input,
        Kind::Term,
        Kind::Update,
        Kind::Ask,
        Kind::Edit,
        Kind::Stream,
        Kind::Power,
    ];

    pub fn from_raw(raw: u32) -> Option<Kind> {
        Kind::ALL.into_iter().find(|kind| *kind as u32 == raw)
    }

    pub const fn name(self) -> &'static str {
        match self {
            Kind::Process => "process",
            Kind::Job => "job",
            Kind::Endpoint => "endpoint",
            Kind::Service => "service",
            Kind::Grant => "grant",
            Kind::Sched => "sched",
            Kind::Model => "model",
            Kind::Component => "component",
            Kind::Store => "store",
            Kind::Build => "build",
            Kind::NetDest => "netdest",
            Kind::Shm => "shm",
            Kind::Partition => "partition",
            Kind::Dir => "dir",
            Kind::File => "file",
            Kind::Display => "display",
            Kind::Input => "input",
            Kind::Term => "term",
            Kind::Update => "update",
            Kind::Ask => "ask",
            Kind::Edit => "edit",
            Kind::Stream => "stream",
            Kind::Power => "power",
        }
    }
}

bitflags! {
    /// What a handle allows (ADR 0001 D1), with Zircon's names where one exists.
    /// There is no EXECUTE right. The bits are ABI.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
    pub struct Rights: u32 {
        const DUPLICATE = 1 << 0;
        const TRANSFER = 1 << 1;
        const INSPECT = 1 << 2;
        const WAIT = 1 << 3;
        const READ = 1 << 4;
        const WRITE = 1 << 5;
        const MAP = 1 << 6;
        const ENUMERATE = 1 << 7;
        /// On a Job that names one program: start it ([`crate::call::JOB_SPAWN`]).
        const CREATE = 1 << 8;
        const DELETE = 1 << 9;
        const CALL = 1 << 10;
        const RECV = 1 << 11;
        const MINT = 1 << 12;
        const REVOKE = 1 << 13;
        const SPAWN = 1 << 14;
        const CONNECT = 1 << 15;
        const RESOLVE = 1 << 16;
        const SET_POLICY = 1 << 17;
        const THREADS = 1 << 18;
        const USER = 1 << 19;
        /// On a Job: stop processes ([`crate::call::PROC_STOP`]).
        const STOP = 1 << 20;
    }
}

bitflags! {
    /// Flags of a table entry.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
    pub struct Flags: u32 {
        /// Consumed by its first use.
        const ONCE = 1 << 0;
    }
}

/// Filled in by [`crate::call::ABI_INFO`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct AbiInfo {
    pub major: u32,
    pub minor: u32,
    /// The highest call number this kernel serves.
    pub max_call: u32,
    /// The most entries a handle table holds.
    pub table_max: u32,
}

/// One handle as [`crate::call::HANDLE_INFO`] and [`crate::call::STARTUP`]
/// report it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct HandleInfo {
    pub handle: u32,
    /// A [`Kind`] number.
    pub kind: u32,
    /// [`Rights`] bits.
    pub rights: u32,
    /// [`Flags`] bits.
    pub flags: u32,
}

impl HandleInfo {
    pub fn kind(&self) -> Option<Kind> {
        Kind::from_raw(self.kind)
    }

    pub fn rights(&self) -> Rights {
        Rights::from_bits_truncate(self.rights)
    }
}

/// Most handles one message moves.
pub const MAX_TRANSFER: usize = 4;

/// Argument of [`crate::call::CALL_H`].
#[derive(Clone, Copy, Debug, Default)]
#[repr(C)]
pub struct CallH {
    pub request_ptr: u64,
    pub request_len: u64,
    pub reply_ptr: u64,
    pub reply_cap: u64,
    pub timeout_ms: u64,
    /// Handles to move to the server: `handles_len` u32 values.
    pub handles_ptr: u64,
    pub handles_len: u64,
    /// Where the handles the reply carries go: room for `handles_out_cap` u32s.
    pub handles_out_ptr: u64,
    pub handles_out_cap: u64,
}

/// Filled in by [`crate::call::RECV_H`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct RecvInfo {
    /// The calling process, or 0 for the kernel.
    pub caller_pid: u64,
    /// The badge of the route the call came through; 0 from the kernel.
    pub badge: u64,
    /// The rights of that route.
    pub rights: u32,
    /// How many of `handles` the request carried.
    pub handle_count: u32,
    pub handles: [u32; MAX_TRANSFER],
}

/// Fixed network destinations (ADR 0001 D2 `NetDest`): the object a `NetDest`
/// handle names.
pub mod netdest {
    /// The LLM server named on the command line, `llm=`: a handle to it, with
    /// CONNECT only, starts in the process whose plan line says `netdest=llm`.
    pub const LLM: u64 = 1;
    /// The kernel's DNS resolver.
    pub const RESOLVER: u64 = 2;
}

/// Agents' badges (ADR 0013 section 1): the kernel puts the badge a plan line's
/// `agent=` names on that line's routes to [`agent::BADGED`]: `llm` keys its
/// queues, quotas and KV slots on it, and the shell admits an agent's step by
/// it alone, never by a pid or what the message says. No agent can forge it: a
/// route's badge is the kernel's. 0, every other route's, is no agent.
pub mod agent {
    /// The service every agent's line must route to, which carries its badge.
    pub const SERVICE: &str = "llm";
    /// The services whose routes carry an agent's badge.
    pub const BADGED: [&str; 2] = [SERVICE, "shell"];

    /// The badge on a route to `service` of a line whose `agent=` is `agent`.
    pub fn badge(service: &str, agent: Option<u64>) -> u64 {
        match BADGED.contains(&service) {
            true => agent.unwrap_or(0),
            false => 0,
        }
    }
    /// The shell, which is the person.
    pub const KAI: u64 = 1;
    /// Runs goals.
    pub const GOALS: u64 = 2;
    /// Embeds files and memories.
    pub const INDEX: u64 = 3;
    /// Self-maintenance.
    pub const MAINT: u64 = 4;
    /// The built-in agents, in badge order: each name, its badge, and the one
    /// program a line naming it may run (`agentid::Builtin`'s ids, which a
    /// supervise test holds to these).
    pub const BUILTIN: [(&str, u64, &str); 4] = [
        ("kai", KAI, "shell"),
        ("goals", GOALS, "goals"),
        ("index", INDEX, "search"),
        ("maint", MAINT, "maint"),
    ];

    /// A plan line's `agent=pkg`: a packaged agent, whose badge the roster
    /// minted at install and the supervisor gives at SPAWN from `pkg`'s `run`
    /// (row P3). The kernel holds it to the line's own plan copy.
    pub const PACKAGED: &str = "pkg";
    /// The lowest packaged agent's badge: every one below is a built-in's or
    /// no agent's.
    pub const FIRST_PACKAGED: u64 = MAINT + 1;

    /// The badge of the built-in agent `name`, and the program it runs.
    pub fn builtin(name: &str) -> Option<(u64, &'static str)> {
        BUILTIN
            .iter()
            .find(|(agent, ..)| *agent == name)
            .map(|&(_, badge, program)| (badge, program))
    }
}

const _: () = {
    assert!(TABLE_MAX == 1 << INDEX_BITS);
    assert!(core::mem::size_of::<AbiInfo>() == 16);
    assert!(core::mem::size_of::<HandleInfo>() == 16);
    assert!(core::mem::size_of::<CallH>() == 9 * 8);
    assert!(core::mem::size_of::<RecvInfo>() == 24 + 4 * MAX_TRANSFER);
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_handle_splits_into_index_and_generation() {
        let handle = Handle::new(4095, 7);
        assert_eq!((handle.index(), handle.generation()), (4095, 7));
        assert_eq!(Handle::new(0, 1).0, 1 << INDEX_BITS);
        assert_eq!(Handle::NONE.generation(), 0);
    }

    #[test]
    fn kinds_round_trip() {
        for kind in Kind::ALL {
            assert_eq!(Kind::from_raw(kind as u32), Some(kind));
        }
        assert_eq!(Kind::from_raw(0), None);
        assert_eq!(Kind::from_raw(24), None);
    }

    /// 1.7 adds SPAWN's packaged badge as its second argument, beside an
    /// unchanged request: a caller from before passes 0 there, no badge, and
    /// no packaged badge is ever a built-in's or 0.
    #[test]
    fn a_packaged_badge_is_spawns_second_argument_and_none_is_zero() {
        assert_eq!(ABI.0, 1);
        assert!(ABI.1 >= 7);
        assert_eq!(core::mem::size_of::<crate::SpawnRequest>(), 10 * 8);
        assert_eq!(agent::FIRST_PACKAGED, 5);
        assert!(
            agent::BUILTIN
                .iter()
                .all(|(_, badge, _)| *badge < agent::FIRST_PACKAGED)
        );
        assert_eq!(agent::PACKAGED, "pkg");
        assert!(agent::builtin(agent::PACKAGED).is_none());
    }

    /// 1.8 adds SPAWN's agent network as its third and fourth arguments, an
    /// address and a length, with the request unchanged: a caller from
    /// before passes 0 in both, which is none.
    #[test]
    fn an_agents_network_is_spawns_third_and_fourth_arguments_and_none_is_zero() {
        assert!(ABI.1 >= 8);
        assert_eq!(core::mem::size_of::<crate::SpawnRequest>(), 10 * 8);
        assert_eq!(crate::call::SPAWN, 7);
    }

    /// 1.9 raises STARTUP's list to 20 handles, an addition: a buffer of 16
    /// from before still gets the count.
    #[test]
    fn startup_lists_up_to_twenty_handles_from_1_9() {
        assert_eq!(ABI, (1, 9));
        assert_eq!(MAX_STARTUP, 20);
    }
}
