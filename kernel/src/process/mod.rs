//! Ring-3 processes, each with its own address space, limits and capabilities, a
//! main thread and, since L6, up to `kabi::thread::MAX_WORKERS` worker threads
//! (`workers.rs`), each a kernel thread.
//!
//! Life of a process: `spawn` fills a table slot and starts a kernel thread running
//! `process_main`, which loads the program and enters ring 3. Every thread leaves
//! through `exit_current` on itself with interrupts on: it moves to the kernel page
//! tables and leaves the process's thread count. The last one out fails the
//! process's IPC calls, frees every user frame, then reports the exit to whoever
//! supervises it.
//!
//! Killing is asynchronous and lock-free: `request_kill` records the first reason in
//! per-slot atomics; `kill`, and any thread leaving a killed process, wakes every
//! thread. Each acts on it when it next returns to ring 3 (a timer tick at most a
//! millisecond later if it is spinning) or when a blocking system call sees it.
//!
//! Lock rules: the TABLE lock is held with preemption off and never across `wake`,
//! a context switch or `memory::with`. A slot's SPACE lock is only taken by the
//! process's own threads, with preemption on, before TABLE, MEMORY and the futex
//! table's WAITING lock: FUTEX_WAIT reads and registers its word under SPACE, which
//! MEM_RELEASE and SHM_UNMAP hold to unmap a page, so it never reads a freed frame
//! (`futex.rs`).

pub mod agent_net;
pub mod async_call;
pub mod burst;
pub mod components;
mod exit;
pub mod futex;
pub mod job;
mod loader;
pub mod mem;
pub mod profile;
pub mod programs;
mod space;
pub mod supervision;
pub mod syscall;
pub mod uaccess;
pub mod workers;

pub(crate) use space::lock_space;

pub use burst::blocked;
pub use exit::{exit_current, exit_with};
pub use loader::{grow_heap, link_window};

use crate::entry::TrapFrame;
use crate::gdt::{USER_CODE, USER_DATA};
use crate::memory::user::{MIN_USER_ADDRESS, UserSpace};
use crate::{percpu, threads};
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use kabi::layout::{HEAP_BASE, USER_END};
use kabi::thread::MAX_WORKERS;
use kabi::{ExitReason, Limits, MAX_ARGS, MAX_NAME};
use loader::process_main;
use mm::PAGE_SIZE;
use sched::{MAX_THREADS, Tid};
use spin::Mutex;
use workers::Worker;
use x86_64::instructions::interrupts;

pub const MAX_PROCESSES: usize = 64;
/// Most pages one process may be granted: 512 MiB (ADR 0001 D4). The model's
/// holder alone may get `kabi::model::MAX_PAGES_HOLDER`, for its engine.
pub const MAX_PAGES_PER_PROCESS: u64 = 128 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Free,
    Starting,
    Running,
    Exiting,
}

/// A fixed-size process name, so the table never allocates.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Name {
    bytes: [u8; MAX_NAME],
    len: usize,
}

impl Name {
    pub const EMPTY: Name = Name {
        bytes: [0; MAX_NAME],
        len: 0,
    };

    pub fn new(text: &str) -> Option<Name> {
        let len = text.len();
        if len == 0 || len > MAX_NAME {
            return None;
        }
        let mut bytes = [0; MAX_NAME];
        bytes[..len].copy_from_slice(text.as_bytes());
        Some(Name { bytes, len })
    }

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("?")
    }

    pub fn bytes(&self) -> ([u8; MAX_NAME], usize) {
        (self.bytes, self.len)
    }
}

/// How a process faulted, for its exit report.
#[derive(Clone, Copy, Debug)]
pub struct Crash {
    pub vector: u64,
    pub error_code: u64,
    pub address: u64,
    pub rip: u64,
}

#[derive(Clone, Copy)]
pub struct Process {
    pub pid: u64,
    pub state: State,
    /// The service: names the process and its endpoint.
    pub name: Name,
    /// The program it runs: the service name, or a shared host such as `comphost`.
    pub program: Name,
    args: [u8; MAX_ARGS],
    args_len: usize,
    pub limits: Limits,
    /// The main thread.
    pub tid: Option<Tid>,
    /// Worker threads by index (`kabi::thread`).
    pub workers: [Worker; MAX_WORKERS],
    /// Threads counted in the process: the main thread and every worker from the
    /// moment THREAD_SPAWN reserves it. The thread that takes it to 0 tears down.
    pub live_threads: u32,
    /// The address space's PML4, once loaded, for workers to enter.
    pub cr3: u64,
    /// The supervisor itself, which the kernel restarts.
    pub supervisor: bool,
    /// The pid that spawned it (0 for the kernel).
    pub spawner: u64,
    /// Started by JOB_SPAWN: its exit goes to `spawner`, not the supervisor.
    pub job: bool,
    pub heap_end: u64,
    pub crash: Option<Crash>,
    /// Its plan line grants a folder (`dir=`): its kind ceiling takes `Dir` and
    /// `File` handles, as FILES's does, without FILES's home folder.
    pub folders: bool,
    /// The boot files its plan line lets it read with BOOT_READ (`bootfiles=`).
    pub boot: Option<supervise::BootFiles>,
}

impl Process {
    const FREE: Process = Process {
        pid: 0,
        state: State::Free,
        name: Name::EMPTY,
        program: Name::EMPTY,
        args: [0; MAX_ARGS],
        args_len: 0,
        limits: Limits {
            max_pages: 0,
            max_burst_ms: 0,
            caps: 0,
            stack_pages: 0,
        },
        tid: None,
        workers: [Worker::FREE; MAX_WORKERS],
        live_threads: 0,
        cr3: 0,
        supervisor: false,
        spawner: 0,
        job: false,
        heap_end: HEAP_BASE,
        crash: None,
        folders: false,
        boot: None,
    };

    pub fn live(&self) -> bool {
        self.state != State::Free
    }

    pub fn args(&self) -> &[u8] {
        &self.args[..self.args_len]
    }
}

static TABLE: Mutex<[Process; MAX_PROCESSES]> = Mutex::new([Process::FREE; MAX_PROCESSES]);
static SPACES: [Mutex<Option<UserSpace>>; MAX_PROCESSES] =
    [const { Mutex::new(None) }; MAX_PROCESSES];
/// What each slot's space counts against its quota (`UserSpace::frames`), as
/// the last lock of it left it (`space::SpaceGuard`'s drop). The admission
/// rule counts a process at the larger of this and its quota
/// ([`committed_in`]), so a quota lowered under what the process holds frees
/// no budget until the pages go back (bug hunt 5 H5-17).
static HELD: [AtomicU64; MAX_PROCESSES] = [const { AtomicU64::new(0) }; MAX_PROCESSES];

/// The next pid: only ever counted up, so a pid is never reused, which `fs`
/// relies on when it matches a caller to its own folder of `/system/apps`
/// (PART_PEER_NAME) and an action's owner to its process (PART_PEER_ALIVE).
static NEXT_PID: AtomicU64 = AtomicU64::new(1);
/// Pages all live processes together may be granted; set at start-up.
static PAGE_BUDGET: AtomicU64 = AtomicU64::new(0);

/// Process slot plus one for each thread, or 0 for kernel threads.
static SLOT_OF_TID: [AtomicUsize; MAX_THREADS] = [const { AtomicUsize::new(0) }; MAX_THREADS];
/// Kill reason plus one (0 = none); the first reason wins.
static KILL: [AtomicU8; MAX_PROCESSES] = [const { AtomicU8::new(0) }; MAX_PROCESSES];
static KILL_DETAIL: [AtomicU64; MAX_PROCESSES] = [const { AtomicU64::new(0) }; MAX_PROCESSES];
/// Set by [`interrupt`] (the Terminal's Stop or the panel's Esc for the shell);
/// `interrupted` reads it, a call it cancels ends Interrupted, and the process
/// taking its next request clears it.
static INTERRUPT: [AtomicBool; MAX_PROCESSES] = [const { AtomicBool::new(false) }; MAX_PROCESSES];
/// Set once the process has printed anything: the M10 exit test waits for every
/// `work` process's start-up line before it measures.
static WROTE: [AtomicBool; MAX_PROCESSES] = [const { AtomicBool::new(false) }; MAX_PROCESSES];

/// The process in `slot` printed.
pub fn mark_wrote(slot: usize) {
    WROTE[slot].store(true, Ordering::Relaxed);
}

/// The slot of the live process `pid`.
pub fn slot_of_pid(pid: u64) -> Option<usize> {
    with_table(|table| table.iter().position(|p| p.live() && p.pid == pid))
}

/// Whether `pid` runs: the kernel (0) always, any other while a live process
/// has it (PROC_ALIVE).
pub fn alive(pid: u64) -> bool {
    pid == 0 || slot_of_pid(pid).is_some()
}

/// Whether the live process `pid` has printed anything yet.
pub fn has_written(pid: u64) -> bool {
    with_table(|table| table.iter().position(|p| p.live() && p.pid == pid))
        .is_some_and(|slot| WROTE[slot].load(Ordering::Relaxed))
}

/// Runs `f` on the process table with preemption off.
/// Runs `f` with the process table locked and preemption off. `f` must not
/// allocate: an allocation waits for the heap's lock, and a CPU spinning here
/// for the table while another holds it waiting for the heap can freeze them all
/// (the `tune-revert` hang, 2026-10-27).
pub fn with_table<R>(f: impl FnOnce(&mut [Process; MAX_PROCESSES]) -> R) -> R {
    threads::ready::not_in_ready(&"the process table");
    threads::preempt_disable();
    let result = f(&mut TABLE.lock());
    threads::preempt_enable();
    result
}

/// Sets how many pages all processes together may hold.
pub fn set_page_budget(pages: u64) {
    PAGE_BUDGET.store(pages, Ordering::Relaxed);
}

/// The global admission rule's budget (free / 2 at boot): what every live
/// process's quota, or what it holds when that is more, adds up to at most.
pub(crate) fn page_budget() -> u64 {
    PAGE_BUDGET.load(Ordering::Relaxed)
}

/// What the admission rule counts for the live processes in `table`: each
/// one's quota, or what its space holds if that is more (a quota lowered
/// under it).
pub(crate) fn committed_in(table: &[Process; MAX_PROCESSES]) -> u64 {
    committed_but(table, None)
}

/// [`committed_in`] with the process in slot `skip` left out: the raise
/// check counts that one itself, from one read of what it holds.
fn committed_but(table: &[Process; MAX_PROCESSES], skip: Option<usize>) -> u64 {
    table
        .iter()
        .enumerate()
        .filter(|&(slot, p)| p.live() && Some(slot) != skip)
        .map(|(slot, p)| p.limits.max_pages.max(held(slot)))
        .sum()
}

/// [`committed_in`] for the table as it is now, for the cases that fill the
/// budget.
pub(crate) fn committed_pages() -> u64 {
    with_table(|table| committed_in(table))
}

/// What the space in `slot` counted against its quota when last unlocked.
fn held(slot: usize) -> u64 {
    HELD[slot].load(Ordering::Relaxed)
}

fn slot_of(tid: Tid) -> Option<usize> {
    SLOT_OF_TID
        .get(tid)
        .map(|slot| slot.load(Ordering::Acquire))
        .filter(|&slot| slot != 0)
        .map(|slot| slot - 1)
}

/// The calling thread's process slot, if it is a process thread.
pub fn current_slot() -> Option<usize> {
    slot_of(threads::current_tid())
}

/// Marks the live process named `name` interrupted, as the person's Stop or
/// Esc does for the shell ([`kabi::call::SHELL_INTERRUPT`]), and wakes every
/// thread it has: a call it is blocked in ends Interrupted, and its script sees
/// `interrupted()`. Its pid, or `None` when no such process runs.
pub fn interrupt(name: &str) -> Option<u64> {
    let (pid, tids) = with_table(|table| {
        let slot = table
            .iter()
            .position(|p| p.live() && p.state != State::Exiting && p.name.as_str() == name)?;
        INTERRUPT[slot].store(true, Ordering::SeqCst);
        Some((table[slot].pid, table[slot].thread_tids()))
    })?;
    workers::wake_all(&tids);
    Some(pid)
}

/// Whether the process has a Ctrl-C pending, without clearing it.
pub fn interrupt_pending(slot: usize) -> bool {
    INTERRUPT[slot].load(Ordering::SeqCst)
}

/// Whether the caller of the request the process in `slot` holds has the
/// person's Stop pending: a server (`llm`) checks it to end work nobody will
/// use, then answers early.
pub fn caller_stopped(slot: usize) -> bool {
    let Ok(caller) = crate::ipc::current_caller(slot) else {
        return false;
    };
    caller != 0
        && with_table(|table| {
            table
                .iter()
                .position(|p| p.live() && p.pid == caller)
                .is_some_and(|at| INTERRUPT[at].load(Ordering::SeqCst))
        })
}

/// Clears the process's Stop flag (it took its next request); whether it was set.
pub fn take_interrupt(slot: usize) -> bool {
    INTERRUPT[slot].swap(false, Ordering::SeqCst)
}

pub fn killed(slot: usize) -> bool {
    KILL[slot].load(Ordering::SeqCst) != 0
}

/// Records why `slot` must die, unless a reason is already recorded. Lock-free, so
/// it works from interrupt handlers. Returns whether this call set the reason.
pub fn request_kill(slot: usize, reason: ExitReason, detail: u64) -> bool {
    let set = KILL[slot]
        .compare_exchange(0, reason as u8 + 1, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok();
    if set {
        KILL_DETAIL[slot].store(detail, Ordering::SeqCst);
    }
    set
}

/// Kills the process `pid` from another thread and wakes every thread it has.
pub fn kill(pid: u64, reason: ExitReason) -> Result<(), kabi::Error> {
    // The reason is recorded and the threads copied in one critical section: a
    // worker registering later sees the kill itself, and a thread checking for it
    // under its core lock either sees it or is woken.
    let tids = with_table(|table| {
        let slot = table
            .iter()
            .position(|p| p.live() && p.pid == pid && p.state != State::Exiting)?;
        request_kill(slot, reason, 0);
        Some(table[slot].thread_tids())
    });
    workers::wake_all(&tids.ok_or(kabi::Error::NotFound)?);
    Ok(())
}

/// How many threads the live process `pid` has running (0 when it is gone), for
/// the tests.
pub fn thread_count(pid: u64) -> usize {
    with_table(|table| {
        table
            .iter()
            .find(|p| p.live() && p.pid == pid)
            .map_or(0, Process::thread_count)
    })
}

/// RFLAGS bits ring 3 may keep: CF, PF, AF, ZF, SF, TF, DF, OF, RF and AC.
const USER_RFLAGS: u64 = (1 << 0)
    | (1 << 2)
    | (1 << 4)
    | (1 << 6)
    | (1 << 7)
    | (1 << 8)
    | (1 << 10)
    | (1 << 11)
    | (1 << 16)
    | (1 << 18);
const RFLAGS_IF: u64 = 1 << 9;
const RFLAGS_FIXED: u64 = 1 << 1;

/// Last check before `iretq` to ring 3, with interrupts off: acts on a pending kill,
/// and makes sure the frame can only return to ring 3 with IOPL 0.
pub fn return_to_user(frame: &mut TrapFrame) {
    let Some(slot) = current_slot() else {
        // Only process threads ever run in ring 3.
        crate::faults::fatal(frame);
    };
    if killed(slot) {
        die();
    }
    let user = MIN_USER_ADDRESS..USER_END - PAGE_SIZE;
    if !user.contains(&frame.rip) || frame.rsp >= USER_END {
        request_kill(slot, ExitReason::Crashed, 13);
        die();
    }
    frame.cs = u64::from(USER_CODE);
    frame.ss = u64::from(USER_DATA);
    frame.rflags = (frame.rflags & USER_RFLAGS) | RFLAGS_IF | RFLAGS_FIXED;
    debug_assert_eq!(
        percpu::this().preempt_count.load(Ordering::Relaxed),
        0,
        "returning to ring 3 with preemption disabled"
    );
}

/// A CPU exception in ring 3 (or in the return to it): the process dies.
pub fn user_fault(frame: &TrapFrame) -> ! {
    let Some(slot) = current_slot() else {
        crate::faults::fatal(frame);
    };
    let address = if frame.vector == 14 {
        x86_64::registers::control::Cr2::read_raw()
    } else {
        0
    };
    let crash = Crash {
        vector: frame.vector,
        error_code: frame.error_code,
        address,
        rip: frame.rip,
    };
    // Only the fault whose kill counts is reported, when threads fault at once.
    if request_kill(slot, ExitReason::Crashed, frame.vector) {
        with_table(|table| table[slot].crash = Some(crash));
    }
    die()
}

/// Ends the calling process from trap context: interrupts back on, then exit. The
/// thread is on its own kernel stack with only the abandoned trap frame below.
fn die() -> ! {
    interrupts::enable();
    exit_current()
}

/// What `spawn` needs to start a process.
pub struct SpawnRequest<'a> {
    pub name: &'a str,
    /// The program to load.
    pub program: &'a str,
    pub args: &'a [u8],
    pub limits: Limits,
    /// The pid asking (0 for the kernel).
    pub spawner: u64,
    pub supervisor: bool,
    /// The services it gets a route to, with CALL (the plan's `uses=`).
    pub uses: &'a [&'a str],
}

/// Starts a process. At most one live process per service name.
pub fn spawn(request: &SpawnRequest) -> Result<u64, kabi::Error> {
    spawn_with(request, alloc::vec::Vec::new(), false).map_err(|(error, _)| error)
}

/// [`spawn`], with `moved` handles in its table before it runs, and, for `job`, its
/// exit going to its spawner (JOB_SPAWN). On a refusal `moved` comes back.
pub fn spawn_with(
    request: &SpawnRequest,
    moved: impl Into<crate::handle::Moving>,
    job: bool,
) -> Result<u64, (kabi::Error, crate::handle::Moving)> {
    spawn_in(request, moved, job, &supervise::Grants::default())
}

/// [`spawn_with`], with what its plan line grants besides capability bits
/// (ADR 0011 §12): a startup `Dir` for each of `plan.dirs` (`dir=`), after any
/// FILES and SYSTEM_STATE give, and BOOT_READ of `plan.boot` (`bootfiles=`). Its
/// routes are `request.uses`.
pub fn spawn_in(
    request: &SpawnRequest,
    moved: impl Into<crate::handle::Moving>,
    job: bool,
    plan: &supervise::Grants,
) -> Result<u64, (kabi::Error, crate::handle::Moving)> {
    let moved = moved.into();
    let dirs = plan.dirs.as_slice();
    use kabi::Error;
    let checked = (|| {
        if programs::find(request.program).is_none() {
            return Err(Error::NotFound);
        }
        let name = Name::new(request.name).ok_or(Error::Invalid)?;
        let program = Name::new(request.program).ok_or(Error::Invalid)?;
        let max_pages =
            kabi::model::max_pages(request.name, request.program, MAX_PAGES_PER_PROCESS);
        if request.args.len() > MAX_ARGS || request.limits.max_pages > max_pages {
            return Err(Error::TooBig);
        }
        Ok((name, program))
    })();
    let (name, program) = match checked {
        Ok(names) => names,
        Err(error) => return Err((error, moved)),
    };
    let budget = PAGE_BUDGET.load(Ordering::Relaxed);
    let placed = with_table(|table| {
        if table.iter().any(|p| p.live() && p.name == name) {
            return Err(Error::Busy);
        }
        if committed_in(table) + request.limits.max_pages > budget {
            return Err(Error::NoMemory);
        }
        let slot = table.iter().position(|p| !p.live()).ok_or(Error::Busy)?;
        let pid = NEXT_PID.fetch_add(1, Ordering::Relaxed);
        let mut process = Process {
            pid,
            state: State::Starting,
            name,
            program,
            limits: request.limits,
            live_threads: 1,
            supervisor: request.supervisor,
            spawner: request.spawner,
            job,
            folders: !dirs.is_empty(),
            boot: plan.boot,
            ..Process::FREE
        };
        process.args[..request.args.len()].copy_from_slice(request.args);
        process.args_len = request.args.len();
        table[slot] = process;
        KILL[slot].store(0, Ordering::SeqCst);
        KILL_DETAIL[slot].store(0, Ordering::SeqCst);
        INTERRUPT[slot].store(false, Ordering::SeqCst);
        WROTE[slot].store(false, Ordering::SeqCst);
        burst::start_process(slot, request.limits.max_burst_ms);
        Ok((slot, pid))
    });
    let (slot, pid) = match placed {
        Ok(placed) => placed,
        Err(error) => return Err((error, moved)),
    };
    // Its startup handles and what was moved to it, before it can run (ADR 0001 D3).
    if let Err(error) = crate::handle::create_with(
        slot,
        request.limits.caps,
        pid,
        request.uses,
        dirs,
        plan.agent,
        &plan.pinned,
    ) {
        with_table(|table| table[slot] = Process::FREE);
        return Err((error, moved));
    }
    // STARTUP lists at most MAX_STARTUP handles, and the plan's `netdest=`
    // comes last: a line with more would lose its network ceiling without a
    // word. It is refused instead, before anything moves, so the spawner keeps
    // what it moved (supervise's `startup_handles` counts each plan line the
    // OS ships, on the host).
    let llm_allowed =
        crate::handle::ceiling_allows(request.limits.caps, kabi::handle::Kind::NetDest);
    let held = crate::handle::startup_len(slot)
        + moved.len()
        + usize::from(plan.netdest.is_some())
        + usize::from(plan.llm_dest && llm_allowed);
    if held > kabi::handle::MAX_STARTUP {
        crate::log!(
            "process: {} would start with {held} startup handles, more than the {} STARTUP lists: not started",
            request.name,
            kabi::handle::MAX_STARTUP
        );
        crate::handle::destroy(slot);
        with_table(|table| table[slot] = Process::FREE);
        supervision::record_load_failure(pid, &name, request.supervisor, request.spawner);
        return Err((Error::Invalid, moved));
    }
    // Where the moved handles start in STARTUP, and whether all went in: a
    // refusal from here on takes them back out for the spawner.
    let moved_at = crate::handle::startup_len(slot);
    let moved_len = moved.len();
    let moved_in = crate::handle::give_at_start(slot, moved);
    let take_back = || match moved_in {
        true => crate::handle::take_at_start(slot, moved_at, moved_len),
        false => crate::handle::Moving::none(),
    };
    // A plan line's `netdest=`: a record of its own, made only now, so a
    // refused spawn never hands it to the spawner with what it moved.
    if let Some(dest) = &plan.netdest {
        let live = |object| crate::handle::names(kabi::handle::Kind::NetDest, object);
        // An agent's line: its day's bytes, `net_mib=` (P5 task 14).
        let meter = plan
            .net_mib
            .map(|mib| crate::net::dest::meter_for(request.name, mib));
        let Some(object) = crate::net::dest::create_metered(dest.clone(), live, meter) else {
            let moved = take_back();
            crate::handle::destroy(slot);
            with_table(|table| table[slot] = Process::FREE);
            return Err((Error::NoMemory, moved));
        };
        let entry = captable::Entry::new(
            kabi::handle::Kind::NetDest,
            crate::handle::NETDEST_RIGHTS,
            object,
        );
        crate::handle::give_at_start(slot, alloc::vec![entry]);
    }
    // `netdest=llm`: the LLM server's destination, CONNECT only, to the line
    // that asks for it and no other NET holder (K, after #756), and only within
    // its ceiling: NET bounds this handle as it bounds a moved-in `NetDest`
    // (a plan line's own `netdest=` record above is bounded by its line).
    if plan.llm_dest && llm_allowed {
        let entry = captable::Entry::new(
            kabi::handle::Kind::NetDest,
            kabi::handle::Rights::CONNECT,
            kabi::handle::netdest::LLM,
        );
        if !crate::handle::give_at_start(slot, alloc::vec![entry]) {
            crate::log!(
                "process: {} started without the LLM's handle (its table is full)",
                request.name
            );
        }
    }
    if threads::spawn("user", process_main, slot).is_err() {
        let moved = take_back();
        crate::handle::destroy(slot);
        with_table(|table| table[slot] = Process::FREE);
        supervision::record_load_failure(pid, &name, request.supervisor, request.spawner);
        return Err((Error::NoMemory, moved));
    }
    Ok(pid)
}

/// The calling process's name and argument string.
pub fn identity(slot: usize) -> Process {
    with_table(|table| table[slot])
}

/// The live processes named `name`: their pids, and whether the supervisor
/// started each (a job child, like `scriptrun`, is its parent's, not the
/// supervisor's).
pub fn named(name: &str) -> alloc::vec::Vec<(u64, bool)> {
    let mut found = [(0, false); MAX_PROCESSES];
    let count = with_table(|table| {
        let matching = table
            .iter()
            .filter(|p| p.live() && p.name.as_str() == name)
            .map(|p| (p.pid, (p.spawner != 0 && !p.job) || p.supervisor));
        fill(&mut found, matching)
    });
    found[..count].to_vec()
}

/// Copies `items` into `out` and says how many: what the table's readers take
/// under its lock, so that nothing allocates there (the heap's lock must never
/// be waited for while the process table is held).
pub(super) fn fill<T>(out: &mut [T], items: impl Iterator<Item = T>) -> usize {
    let mut count = 0;
    for (slot, item) in out.iter_mut().zip(items) {
        *slot = item;
        count += 1;
    }
    count
}

/// Pids and names of live processes, excluding the supervisor.
pub fn services(mut f: impl FnMut(u64, &Name)) {
    let mut live = [(0, Name::EMPTY); MAX_PROCESSES];
    let count = with_table(|table| {
        let services = table
            .iter()
            .filter(|p| p.live() && !p.supervisor)
            .map(|p| (p.pid, p.name));
        fill(&mut live, services)
    });
    for (pid, name) in &live[..count] {
        f(*pid, name);
    }
}

/// What each live service (not the supervisor) uses now: its pid, its name, the
/// pages counted against its quota and its CPU time since it started (METRICS).
pub fn services_usage(mut f: impl FnMut(u64, &Name, u64, u64)) {
    let mut live = [(0, 0, Name::EMPTY); MAX_PROCESSES];
    let count = with_table(|table| {
        let services = table
            .iter()
            .enumerate()
            .filter(|(_, p)| p.live() && !p.supervisor)
            .map(|(slot, p)| (slot, p.pid, p.name));
        fill(&mut live, services)
    });
    // The spaces after the table's lock, one at a time (lock order).
    for (slot, pid, name) in &live[..count] {
        let pages = with_space(*slot, UserSpace::frames).unwrap_or(0);
        f(*pid, name, pages, burst::cpu_ns(*slot));
    }
}

/// The process owning each thread slot: its pid, or 0 for kernel threads.
pub fn pids_by_tid() -> [u64; MAX_THREADS] {
    let mut pids = [0; MAX_THREADS];
    with_table(|table| {
        for process in table.iter().filter(|p| p.live()) {
            for tid in process.thread_tids().into_iter().flatten() {
                pids[tid] = process.pid;
            }
        }
    });
    pids
}

/// The name of the live process `pid`, and whether it is the supervisor.
pub fn name_of(pid: u64) -> Option<(Name, bool)> {
    with_table(|table| {
        table
            .iter()
            .find(|p| p.live() && p.pid == pid && p.state != State::Exiting)
            .map(|p| (p.name, p.supervisor))
    })
}

/// Live process `pid`'s capability bits, from the table: PART_PEER_CAPS.
pub fn caps_of(pid: u64) -> Option<u64> {
    with_table(|table| {
        table
            .iter()
            .find(|p| p.live() && p.pid == pid && p.state != State::Exiting)
            .map(|p| p.limits.caps)
    })
}

/// A thread of process slot `slot` starts: the scheduler applies its label.
pub(super) fn thread_started(tid: Tid, slot: usize) {
    let pid = with_table(|table| table[slot].pid);
    crate::sched_control::on_thread_start(tid, pid);
}

/// Runs `f` on the slot's address space (for copying to and from user memory).
pub fn with_space<R>(slot: usize, f: impl FnOnce(&UserSpace) -> R) -> Option<R> {
    lock_space(slot).as_ref().map(f)
}

/// Whether a live process named `name` holds all the capability `bits`.
pub fn has_cap_by_name(name: &str, bits: u64) -> bool {
    with_table(|table| {
        table
            .iter()
            .any(|p| p.live() && p.name.as_str() == name && p.limits.caps & bits == bits)
    })
}

/// The names of live processes holding all the capability `bits`.
pub fn holders(bits: u64) -> alloc::vec::Vec<alloc::string::String> {
    let mut names = [Name::EMPTY; MAX_PROCESSES];
    let count = with_table(|table| {
        let holding = table
            .iter()
            .filter(|p| p.live() && p.limits.caps & bits == bits)
            .map(|p| p.name);
        fill(&mut names, holding)
    });
    names[..count]
        .iter()
        .map(|name| alloc::string::String::from(name.as_str()))
        .collect()
}
