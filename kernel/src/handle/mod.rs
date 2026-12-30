//! Per-process handle tables (ADR 0001 D1, D3), wiring `captable` into the kernel.
//!
//! Each process slot has a table, filled at spawn with startup handles made from
//! its capability bits (`startup`), which now say only which kinds the process may
//! ever hold. A call that needed a bit now needs a live handle of the matching kind
//! and right (`need`), so closing the handle drops the right for good. The table
//! goes when the process's last thread leaves.
//!
//! A process with CALL gets one `Service` route per service its plan line names in
//! `uses=` (ADR 0001 D3), in that order; a route names its service by an id from
//! [`route_id`]. Handles move between tables only through handle IPC, each with
//! TRANSFER and into a process whose capability bits allow its kind
//! ([`take_for`]).
//!
//! Tables live here rather than in `Process`, which is `Copy` and copied under the
//! process table's lock. Lock order: a slot's SPACE, then HANDLES, then TABLE; this
//! module never takes TABLE while holding a table.

use crate::process::{MAX_PROCESSES, Name};
use alloc::vec::Vec;
use captable::{Entry, Table};
use core::mem::ManuallyDrop;
use core::ops::{Deref, DerefMut};
use kabi::cap;
use kabi::handle::{Handle, HandleInfo, Kind, MAX_STARTUP, Rights};
use spin::{Mutex, MutexGuard};

/// A process's table and the handles it started with.
pub struct Handles {
    pub table: Table,
    startup: Vec<Handle>,
}

pub mod grant;
mod moving;
pub mod rules;

pub use moving::{Moving, moves};

static HANDLES: [Mutex<Option<Handles>>; MAX_PROCESSES] =
    [const { Mutex::new(None) }; MAX_PROCESSES];

/// `slot`'s table, locked with preemption off for as long as it is held, as
/// `process::lock_space` and `with_table` do: a holder is never switched out
/// mid-section, so the scans that take these locks with preemption or
/// interrupts off (`shm::collect`, the NetDest sweep) never spin on a lock
/// whose holder cannot run (audit K #8, #10). Nothing that sleeps runs under it.
pub(crate) fn lock(slot: usize) -> Locked<'static> {
    crate::threads::ready::not_in_ready(&"a handle table");
    crate::threads::preempt_disable();
    Locked {
        guard: ManuallyDrop::new(HANDLES[slot].lock()),
    }
}

/// [`lock`]'s guard: the lock goes, then preemption comes back.
pub(crate) struct Locked<'a> {
    guard: ManuallyDrop<MutexGuard<'a, Option<Handles>>>,
}

impl Deref for Locked<'_> {
    type Target = Option<Handles>;

    fn deref(&self) -> &Option<Handles> {
        &self.guard
    }
}

impl DerefMut for Locked<'_> {
    fn deref_mut(&mut self) -> &mut Option<Handles> {
        &mut self.guard
    }
}

impl Drop for Locked<'_> {
    fn drop(&mut self) {
        // SAFETY: the guard is dropped here once, and never used after.
        unsafe { ManuallyDrop::drop(&mut self.guard) };
        crate::threads::preempt_enable();
    }
}

/// Rights every startup handle carries besides its own: it can be inspected,
/// narrowed into a second handle and moved to another process.
const BASE: Rights = Rights::DUPLICATE
    .union(Rights::INSPECT)
    .union(Rights::TRANSFER);

/// A route the process may call through but never pass on: no TRANSFER or
/// DUPLICATE (`supervise::Grants::pinned`).
pub const PINNED_RIGHTS: Rights = Rights::CALL.union(Rights::INSPECT);

/// A plan line's `netdest=` handle (P5 task 1): resolve and connect on its
/// record, which it may narrow and pass on.
pub const NETDEST_RIGHTS: Rights = BASE.union(Rights::RESOLVE).union(Rights::CONNECT);

/// Whether any process's table holds a handle of `kind` naming `object`.
pub fn names(kind: Kind, object: u64) -> bool {
    (0..MAX_PROCESSES).any(|slot| {
        lock(slot).as_ref().is_some_and(|h| {
            h.table
                .iter()
                .any(|(_, entry)| entry.kind == kind && entry.object == object)
        })
    })
}

/// The entry `handle` names in `slot`'s table.
pub fn entry(slot: usize, handle: kabi::handle::Handle) -> Result<Entry, kabi::Error> {
    with(slot, |h| h.table.get(handle).copied())?.map_err(kabi::Error::from)
}

/// [`entry`] for a call that uses the handle: Revoked once the grant node it
/// was given under is.
pub fn live_entry(slot: usize, handle: kabi::handle::Handle) -> Result<Entry, kabi::Error> {
    with(slot, |h| h.table.live(handle, &grant::Kernel))?.map_err(kabi::Error::from)
}

/// Services routes can name: the id of a route's service is its index here, plus 1.
const MAX_ROUTE_NAMES: usize = 32;
static ROUTE_NAMES: Mutex<[Option<Name>; MAX_ROUTE_NAMES]> =
    Mutex::new([const { None }; MAX_ROUTE_NAMES]);

/// The id routes to the service `name` carry as their object, made on first use.
pub fn route_id(name: &str) -> Result<u64, kabi::Error> {
    let name = Name::new(name).ok_or(kabi::Error::Invalid)?;
    let mut names = ROUTE_NAMES.lock();
    let index = match names.iter().position(|n| *n == Some(name)) {
        Some(index) => index,
        None => {
            let free = names
                .iter()
                .position(Option::is_none)
                .ok_or(kabi::Error::NoMemory)?;
            names[free] = Some(name);
            free
        }
    };
    Ok(index as u64 + 1)
}

/// The id routes to `name` carry, if any route was ever made to it: unlike
/// [`route_id`], it makes none.
pub fn route_id_of(name: &str) -> Option<u64> {
    let name = Name::new(name)?;
    let names = ROUTE_NAMES.lock();
    let index = names.iter().position(|n| *n == Some(name))?;
    Some(index as u64 + 1)
}

/// The service a route with object `id` names.
pub fn route_name(id: u64) -> Option<Name> {
    let index = usize::try_from(id).ok()?.checked_sub(1)?;
    *ROUTE_NAMES.lock().get(index)?
}

/// The startup handles for capability bits `caps` (ADR 0001 D3's table), for the
/// process `pid`. CALL gives a route only through `uses=`, so none here.
pub fn startup(caps: u64, pid: u64) -> Vec<Entry> {
    // Each row's capability is `kabi::cap::STARTUP_HANDLES`' entry at its
    // place, so a host test counts what a plan line starts with; the two
    // lengths are one, so a row cannot be added to one list alone.
    let rows: [(Kind, Rights, u64); cap::STARTUP_HANDLES.len()] = [
        // MINT under the `system` root, which is never revoked (ADR 0001 D3).
        (
            Kind::Grant,
            Rights::MINT,
            captable::GrantRef {
                node: captable::grant::SYSTEM,
                generation: 1,
            }
            .pack(),
        ),
        (Kind::Job, Rights::SPAWN.union(Rights::WAIT), 0),
        (Kind::Job, Rights::STOP, 0),
        // CREATE, not SPAWN: it starts `scriptrun` only, and never passes for SUPERVISE.
        (
            Kind::Job,
            Rights::CREATE.union(Rights::WAIT),
            crate::process::job::SCRIPTRUN,
        ),
        (Kind::Endpoint, Rights::RECV.union(Rights::MINT), pid),
        (Kind::Sched, Rights::READ.union(Rights::SET_POLICY), 0),
        (Kind::Component, Rights::READ.union(Rights::WRITE), pid),
        (Kind::Store, Rights::READ.union(Rights::WRITE), 0),
        (Kind::Build, Rights::CONNECT, 0),
        (Kind::Model, Rights::MAP, 0),
        (Kind::Process, Rights::THREADS, pid),
        // `kai-data` only: no handle names the ESP or the system slots (ADR 0004 §7).
        (
            Kind::Partition,
            Rights::READ.union(Rights::WRITE),
            kabi::part::DATA,
        ),
        // The screen and the input queue, `desktop`'s alone (ADR 0005 §2).
        (Kind::Display, Rights::WRITE, 0),
        (Kind::Input, Rights::READ, 0),
        // The console's rows, for the terminal window: read-only.
        (Kind::Term, Rights::READ, 0),
        // The edit service through the kernel's journal, for `comphost` (P4 task 11).
        (Kind::Edit, Rights::CALL, 0),
        // The slots and the boot record, never the ESP or `kai-data` (ADR 0008 §10).
        (
            Kind::Update,
            Rights::INSPECT.union(Rights::READ).union(Rights::WRITE),
            kabi::update::SYSTEM,
        ),
        // The asks for the card, `desktop`'s alone (ADR 0005 §7).
        (Kind::Ask, Rights::READ.union(Rights::WRITE), 0),
        // Restarting the machine, for the action that asks first (backlog item 13).
        (Kind::Power, Rights::WRITE, 0),
    ];
    cap::STARTUP_HANDLES
        .iter()
        .zip(rows)
        .filter(|&(&bit, _)| caps & bit != 0)
        .map(|(_, (kind, rights, object))| Entry::new(kind, rights | BASE, object))
        .collect()
}

/// FILES's startup handle: `/home/user` on the `fs` route `fs`. Its badge names
/// the folder for `fs`, which looks it up itself (ADR 0004 §7). Only reading
/// and listing when `read_only`: an agent's line ([`home_read_only`]).
fn home_dir(fs: u64, read_only: bool) -> Entry {
    let rights = match read_only {
        true => READ_RIGHTS,
        false => HOME_RIGHTS,
    };
    let mut home = Entry::new(Kind::Dir, rights | BASE, fs);
    home.badge = kabi::fs::HOME_USER;
    home
}

/// The startup `Dir`s on the `fs` route `fs` that `caps` give, in STARTUP's
/// order: FILES's `/home/user`, then SYSTEM_STATE's `/system/state` (the order
/// is ABI, `kabi::cap::SYSTEM_STATE`). The home `Dir` only reads and lists
/// for an agent's line with `agent`'s badge ([`home_read_only`]).
pub fn fs_dirs(caps: u64, fs: u64, agent: Option<u64>) -> impl Iterator<Item = Entry> {
    let files = (caps & cap::FILES != 0).then(|| home_dir(fs, home_read_only(agent)));
    let state = (caps & cap::SYSTEM_STATE != 0).then(|| state_dir(fs));
    files.into_iter().chain(state)
}

/// Whether a line running agent `agent` (its badge, from `agent=` or given at
/// SPAWN) gets the home folder to read and list only (ADR 0013 §4): every
/// agent's but Kai's, the shell, which acts on the person's files for them.
/// An agent never writes there with FILES's own handle: what it changes goes
/// through the one door, as asked.
pub fn home_read_only(agent: Option<u64>) -> bool {
    agent.is_some_and(|badge| badge != kabi::handle::agent::KAI)
}

/// SYSTEM_STATE's startup handle: `/system/state` on the `fs` route `fs`, which
/// `fs` looks up itself as for the home folder.
fn state_dir(fs: u64) -> Entry {
    let mut state = Entry::new(Kind::Dir, HOME_RIGHTS | BASE, fs);
    state.badge = kabi::fs::SYSTEM_STATE;
    state
}

/// The startup `Dir` for a folder a plan line grants, on the `fs` route `fs`.
/// Its badge names the folder for `fs`, which looks it up itself.
fn folder_dir(fs: u64, folder: supervise::Folder) -> Entry {
    let rights = match folder.read_only() {
        true => READ_RIGHTS,
        false => HOME_RIGHTS,
    };
    let mut dir = Entry::new(Kind::Dir, rights | BASE, fs);
    dir.badge = folder.badge();
    dir
}

/// What the startup `Dir` allows: everything a folder's handle can.
const HOME_RIGHTS: Rights = Rights::READ
    .union(Rights::WRITE)
    .union(Rights::ENUMERATE)
    .union(Rights::CREATE)
    .union(Rights::DELETE);

/// What a read-only folder's startup `Dir` allows ([`supervise::Folder::read_only`]).
const READ_RIGHTS: Rights = Rights::READ.union(Rights::ENUMERATE);

/// The handle kind and right that stand for capability bit `bit` in `need`;
/// `None` for a bit no handle stands for.
pub fn required(bit: u64) -> Option<(Kind, Rights)> {
    Some(match bit {
        cap::SUPERVISE => (Kind::Job, Rights::SPAWN),
        cap::SERVE => (Kind::Endpoint, Rights::RECV),
        cap::CALL => (Kind::Service, Rights::CALL),
        cap::NET => (Kind::NetDest, Rights::CONNECT),
        cap::POLICY => (Kind::Sched, Rights::SET_POLICY),
        cap::COMPONENT => (Kind::Component, Rights::WRITE),
        cap::PUBLISH => (Kind::Store, Rights::WRITE),
        cap::MODEL => (Kind::Model, Rights::MAP),
        cap::THREADS => (Kind::Process, Rights::THREADS),
        cap::STOP => (Kind::Job, Rights::STOP),
        cap::SCRIPT => (Kind::Job, Rights::CREATE),
        cap::PARTITION => (Kind::Partition, Rights::READ),
        cap::FILES | cap::SYSTEM_STATE => (Kind::Dir, Rights::READ),
        cap::DISPLAY => (Kind::Display, Rights::WRITE),
        cap::INPUT => (Kind::Input, Rights::READ),
        cap::TERM => (Kind::Term, Rights::READ),
        cap::UPDATE => (Kind::Update, Rights::WRITE),
        cap::ASK => (Kind::Ask, Rights::WRITE),
        cap::EDIT => (Kind::Edit, Rights::CALL),
        cap::POWER => (Kind::Power, Rights::WRITE),
        _ => return None,
    })
}

/// The kinds a process with capability bits `caps` may hold (its kind ceiling,
/// ADR 0001 D3). A kind no bit stands for yet (`Grant`, `Shm`) is not limited.
pub fn ceiling_allows(caps: u64, kind: Kind) -> bool {
    let bits = [
        (Kind::Job, cap::SUPERVISE | cap::STOP | cap::SCRIPT),
        (Kind::Endpoint, cap::SERVE),
        (Kind::Service, cap::CALL),
        (Kind::Sched, cap::POLICY),
        (Kind::Component, cap::COMPONENT),
        (Kind::Store, cap::PUBLISH),
        (Kind::Build, cap::PUBLISH),
        (Kind::Model, cap::MODEL),
        (Kind::Process, cap::THREADS),
        (Kind::NetDest, cap::NET),
        (Kind::Partition, cap::PARTITION),
        (Kind::Dir, cap::FILES | cap::SYSTEM_STATE),
        (Kind::File, cap::FILES | cap::SYSTEM_STATE),
        (Kind::Display, cap::DISPLAY),
        (Kind::Input, cap::INPUT),
        (Kind::Term, cap::TERM),
        (Kind::Update, cap::UPDATE),
        (Kind::Ask, cap::ASK),
        (Kind::Edit, cap::EDIT),
        (Kind::Power, cap::POWER),
    ];
    bits.iter()
        .find(|(k, _)| *k == kind)
        .is_none_or(|(_, bit)| caps & bit != 0)
}

/// A route to `service` with CALL, for a startup table or a kernel test.
pub fn route(service: &str) -> Result<Entry, kabi::Error> {
    Ok(Entry::new(
        Kind::Service,
        Rights::CALL | BASE,
        route_id(service)?,
    ))
}

/// Builds the table for a process about to start in `slot`: its startup handles
/// from `caps`, then a route to each service in `uses` (CALL only). Before the
/// process runs, so nothing races it.
pub fn create(slot: usize, caps: u64, pid: u64, uses: &[&str]) -> Result<(), kabi::Error> {
    create_with(slot, caps, pid, uses, &[], None, &[])
}

/// [`create`], with a startup `Dir` on the `fs` route for each folder in `dirs`
/// (the plan's `dir=`), after FILES's and SYSTEM_STATE's, and `agent`'s badge
/// (the plan's `agent=`, ADR 0013 section 1) on the routes to
/// `kabi::handle::agent::BADGED`, so those services know the agent by a badge
/// it cannot forge. Every other route's badge is 0. A route named in `pinned`
/// gets CALL and INSPECT only: the process calls through it but can never
/// move or copy it, so its badge, or its send, stays its own.
pub fn create_with(
    slot: usize,
    caps: u64,
    pid: u64,
    uses: &[&str],
    dirs: &[supervise::Folder],
    agent: Option<u64>,
    pinned: &[alloc::string::String],
) -> Result<(), kabi::Error> {
    let mut table = Table::new().map_err(kabi::Error::from)?;
    let mut startup = Vec::new();
    startup
        .try_reserve_exact(MAX_STARTUP)
        .map_err(|_| kabi::Error::NoMemory)?;
    let routes = uses.iter().filter(|_| caps & cap::CALL != 0);
    let routes: Result<Vec<Entry>, kabi::Error> = routes
        .map(|name| {
            let mut entry = route(name)?;
            if kabi::handle::agent::BADGED.contains(name) {
                entry.badge = kabi::handle::agent::badge(name, agent);
            }
            if pinned.iter().any(|kept| kept == name) {
                entry.rights = PINNED_RIGHTS;
            }
            Ok(entry)
        })
        .collect();
    let fs = match (caps & (cap::FILES | cap::SYSTEM_STATE), dirs) {
        (0, []) => None,
        _ => Some(route_id(crate::process::supervision::FS)?),
    };
    let folders = fs
        .into_iter()
        .flat_map(|fs| dirs.iter().map(move |&d| folder_dir(fs, d)));
    for entry in self::startup(caps, pid)
        .into_iter()
        .chain(fs.into_iter().flat_map(|fs| fs_dirs(caps, fs, agent)))
        .chain(folders)
        .chain(routes?)
    {
        startup.push(table.insert(entry).map_err(kabi::Error::from)?);
    }
    *lock(slot) = Some(Handles { table, startup });
    Ok(())
}

/// The badge and rights of `slot`'s startup route to `service`, if it has one:
/// the badge is what a call through it delivers (`agent=`'s on the route to
/// `llm`).
pub fn route_of(slot: usize, service: &str) -> Option<(u64, Rights)> {
    let id = route_id(service).ok()?;
    let guard = lock(slot);
    let handles = guard.as_ref()?;
    handles.startup.iter().find_map(|&handle| {
        let entry = handles.table.get(handle).ok()?;
        (entry.kind == Kind::Service && entry.object == id).then_some((entry.badge, entry.rights))
    })
}

/// How many startup handles `slot`'s table lists: STARTUP gives a process at
/// most [`MAX_STARTUP`] of them.
pub fn startup_len(slot: usize) -> usize {
    lock(slot)
        .as_ref()
        .map_or(0, |handles| handles.startup.len())
}

/// Drops `slot`'s table, once its process is gone.
pub fn destroy(slot: usize) {
    lock(slot).take();
}

/// Runs `f` on `slot`'s table; NotFound if it has none.
pub fn with<R>(slot: usize, f: impl FnOnce(&mut Handles) -> R) -> Result<R, kabi::Error> {
    lock(slot).as_mut().map(f).ok_or(kabi::Error::NotFound)
}

/// Whether `slot` holds a live handle of `kind` with every right in `rights`.
pub fn holds(slot: usize, kind: Kind, rights: Rights) -> bool {
    lock(slot)
        .as_ref()
        .is_some_and(|handles| handles.table.holds(kind, rights, &grant::Kernel))
}

/// The slots whose table holds a live handle of `kind`, with any rights.
pub fn holders(kind: Kind) -> Vec<usize> {
    (0..MAX_PROCESSES)
        .filter(|&slot| holds(slot, kind, Rights::empty()))
        .collect()
}

/// What a call that needed capability bits `bits` now needs: for each bit, a live
/// handle of its kind and right. Permission otherwise.
pub fn need(slot: usize, bits: u64) -> Result<(), kabi::Error> {
    let guard = lock(slot);
    let table = &guard.as_ref().ok_or(kabi::Error::Permission)?.table;
    let mut rest = bits;
    while rest != 0 {
        let bit = rest.isolate_lowest_one();
        rest &= !bit;
        let (kind, rights) = required(bit).ok_or(kabi::Error::Permission)?;
        if !table.holds(kind, rights, &grant::Kernel) {
            return Err(kabi::Error::Permission);
        }
    }
    Ok(())
}

/// What ONCE_CHECK_FOR needs: `updated` checks the yes to an update as the
/// supervisor does one to a stop, so neither takes the shell's word for it.
pub fn need_once_checker(slot: usize) -> Result<(), kabi::Error> {
    need(slot, cap::SUPERVISE).or_else(|_| need(slot, cap::UPDATE))
}

/// What a call on one fixed object needs: a live handle to that object itself,
/// of `kind` with `rights`. Permission otherwise, whatever else of the kind
/// `slot` holds.
pub fn need_object(
    slot: usize,
    kind: Kind,
    rights: Rights,
    object: u64,
) -> Result<(), kabi::Error> {
    let guard = lock(slot);
    let table = &guard.as_ref().ok_or(kabi::Error::Permission)?.table;
    match table.holds_object(kind, rights, object, &grant::Kernel) {
        true => Ok(()),
        false => Err(kabi::Error::Permission),
    }
}

/// Takes `handles` out of `slot`'s table to move them to a process with
/// capability bits `to_caps`: each must be open (BadHandle), carry TRANSFER and be
/// of a kind the receiver may hold (Permission), and appear once (Invalid). A
/// `NetDest` naming a `hosts:any` record (the shell's ceiling) never moves
/// (Permission): only its narrowings do. On any refusal nothing is taken.
pub fn take_for(slot: usize, handles: &[Handle], to_caps: u64) -> Result<Moving, kabi::Error> {
    take_with(slot, handles, to_caps, None, Table::close)
}

/// [`take_for`] for a move to the server of the service whose routes carry
/// object `to_route` (CALL_H to it, or REPLY_H to it as the caller): a `Dir`
/// or `File` that service minted, routed to it, goes back to it whatever its
/// capability bits, since it serves that handle already (`fs`, whose line has
/// no folders, takes a caller's `Dir` back in a request). Every other handle
/// still needs the receiver's ceiling.
pub fn take_to(
    slot: usize,
    handles: &[Handle],
    to_caps: u64,
    to_route: Option<u64>,
) -> Result<Moving, kabi::Error> {
    take_with(slot, handles, to_caps, to_route, Table::close)
}

/// [`take_for`] for a move that may yet be refused (JOB_SPAWN): the slots
/// stay held for their values, so [`give_back`] always returns the entries
/// under the handles the caller names, and [`release`] closes them once the
/// move went through.
pub fn take_held(slot: usize, handles: &[Handle], to_caps: u64) -> Result<Moving, kabi::Error> {
    take_with(slot, handles, to_caps, None, Table::hold)
}

fn take_with(
    slot: usize,
    handles: &[Handle],
    to_caps: u64,
    to_route: Option<u64>,
    take: fn(&mut Table, Handle) -> Result<Entry, captable::Error>,
) -> Result<Moving, kabi::Error> {
    let mut guard = lock(slot);
    let table = &mut guard.as_mut().ok_or(kabi::Error::BadHandle)?.table;
    for (i, &handle) in handles.iter().enumerate() {
        let entry = table.get(handle).map_err(kabi::Error::from)?;
        let pinned = entry.kind == Kind::NetDest && crate::net::dest::any_host(entry.object);
        let home = matches!(entry.kind, Kind::Dir | Kind::File) && Some(entry.object) == to_route;
        if pinned
            || !entry.rights.contains(Rights::TRANSFER)
            || !(home || ceiling_allows(to_caps, entry.kind))
        {
            return Err(kabi::Error::Permission);
        }
        if handles[..i].contains(&handle) {
            return Err(kabi::Error::Invalid);
        }
    }
    let taken: Result<Vec<Entry>, kabi::Error> = handles
        .iter()
        .map(|&handle| take(table, handle).map_err(kabi::Error::from))
        .collect();
    // Counted in transit before the table's lock goes: no moment where no
    // table and no move names them.
    taken.map(Moving::from)
}

/// Puts `entries` moved in before the process in `slot` first runs (JOB_SPAWN)
/// into its table and lists them in STARTUP, as the handles it starts with.
/// One that does not fit is dropped; whether every one fitted.
pub fn give_at_start(slot: usize, entries: impl Into<Moving>) -> bool {
    let moving = entries.into();
    let mut guard = lock(slot);
    let Some(handles) = guard.as_mut() else {
        return false;
    };
    let mut all = true;
    for &entry in moving.entries() {
        if let Ok(handle) = handles.table.insert(entry)
            && handles.startup.try_reserve(1).is_ok()
        {
            handles.startup.push(handle);
        } else {
            all = false;
        }
    }
    all
}

/// Takes back out of the table of the process in `slot`, which never ran, the
/// `count` startup handles from STARTUP's `first`: the entries
/// [`give_at_start`] put there for a move, in the order they were moved, so a
/// spawn refused after that point still gives them back. Nothing when the
/// table is gone or does not list them all.
pub fn take_at_start(slot: usize, first: usize, count: usize) -> Moving {
    let mut guard = lock(slot);
    let Some(handles) = guard.as_mut() else {
        return Moving::none();
    };
    let Some(listed) = handles.startup.get(first..first + count) else {
        return Moving::none();
    };
    if listed
        .iter()
        .any(|&handle| handles.table.get(handle).is_err())
    {
        return Moving::none();
    }
    let listed: Vec<Handle> = listed.to_vec();
    handles.startup.drain(first..first + count);
    let entries: Vec<Entry> = listed
        .iter()
        .filter_map(|&handle| handles.table.close(handle).ok())
        .collect();
    // Counted in transit before the table's lock goes, as `take_with` does.
    Moving::from(entries)
}

/// Puts `entries`, taken from `slot`'s table as `handles` by [`take_held`]
/// for a move that was refused, back under the same handle values (audit K
/// #7): the caller still names them. One that cannot go back (the table is
/// gone, or its slot was not held) is said and dropped; nothing then names it,
/// so its object goes as a close's would. A handle with no entry coming back
/// (the refused process's table went with them) is released: its slot is
/// closed, never left held.
pub fn give_back(slot: usize, handles: &[Handle], moving: Moving) {
    let mut guard = lock(slot);
    let Some(table) = guard.as_mut().map(|h| &mut h.table) else {
        crate::log!(
            "handle: a refused move's {} handles could not go back: the table is gone",
            moving.len()
        );
        return;
    };
    // `moving` stops counting them only once dropped, after they are back.
    for (&handle, &entry) in handles.iter().zip(moving.entries()) {
        if let Err(error) = table.put_back(handle, entry) {
            crate::log!(
                "handle: a refused move's {:?} could not go back under {:#x}: {error:?}",
                entry.kind,
                handle.0
            );
        }
    }
    let lost = &handles[moving.len().min(handles.len())..];
    if !lost.is_empty() {
        crate::log!(
            "handle: a refused move lost {} of its {} handles; their slots are closed",
            lost.len(),
            handles.len()
        );
    }
    for &handle in lost {
        if let Err(error) = table.release(handle) {
            crate::log!(
                "handle: a refused move's lost handle {:#x} was not held: {error:?}",
                handle.0
            );
        }
    }
}

/// Ends [`take_held`]'s hold on `handles` in `slot`'s table for a move that
/// went through: their values are closed. Nothing to do once the table is gone.
pub fn release(slot: usize, handles: &[Handle]) {
    let mut guard = lock(slot);
    let Some(table) = guard.as_mut().map(|h| &mut h.table) else {
        return;
    };
    for &handle in handles {
        if let Err(error) = table.release(handle) {
            crate::log!(
                "handle: a moved handle {:#x} was not held: {error:?}",
                handle.0
            );
        }
    }
}

/// Puts moved `entries` into `slot`'s table; their new handles. One that does not
/// fit is dropped, and its handle is 0.
pub fn give(slot: usize, entries: impl Into<Moving>) -> Vec<Handle> {
    let moving = entries.into();
    let mut guard = lock(slot);
    let Some(handles) = guard.as_mut() else {
        return alloc::vec![Handle::NONE; moving.len()];
    };
    // `moving` stops counting them only once dropped, after they are in.
    moving
        .entries()
        .iter()
        .map(|&entry| handles.table.insert(entry).unwrap_or(Handle::NONE))
        .collect()
}

/// The capability bits that set the live process `pid`'s kind ceiling, for the
/// handles REPLY_H and CALL_H move to it; `None` for none (the kernel).
pub fn caps_of(pid: u64) -> Option<u64> {
    crate::process::with_table(|table| {
        table
            .iter()
            .find(|p| p.live() && p.pid == pid && pid != 0)
            // A plan folder brings FILES's ceiling for `Dir` and `File`, and
            // only that: the bits go to [`ceiling_allows`], nothing else.
            .map(|p| p.limits.caps | if p.folders { cap::FILES } else { 0 })
    })
}

/// A handle as ring 3 sees it.
pub fn info(handle: Handle, entry: &Entry) -> HandleInfo {
    HandleInfo {
        handle: handle.0,
        kind: entry.kind as u32,
        rights: entry.rights.bits(),
        flags: entry.flags.bits(),
    }
}

impl Handles {
    /// The startup handles still open, in the order they were made.
    pub fn startup(&self) -> impl Iterator<Item = HandleInfo> + '_ {
        self.startup
            .iter()
            .filter_map(|&handle| self.table.get(handle).ok().map(|entry| info(handle, entry)))
    }
}
