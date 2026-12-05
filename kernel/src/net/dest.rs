//! The kernel's `NetDest` records (ADR 0001 D2, P5 task 1): what each per-app
//! destination allows ([`netdest::Dest`]), and the addresses it resolved with
//! when each stops counting. A `NetDest` handle's object is a record's id; the
//! fixed destinations below [`FIRST`] (`kabi::handle::netdest`) are not here.
//!
//! - A resolve on a handle answers only a name under its record's suffixes.
//! - A connect (task 2) reaches only the record's literal ranges, or an address
//!   the record itself resolved, within that answer's TTL ([`may_connect`]).
//! - A record is never widened: a narrower one is made from it, and both stay
//!   ([`narrow`]). Records live until the table fills; then those nothing
//!   names any more are dropped ([`create`]), and their slots are used again.
//!   Named means: by a handle in a table, by one moving between tables in a
//!   queued call or reply ([`transit`]), or made in the last second, which
//!   covers the step from a new record to the handle that names it.
//! - An id carries its slot's generation, which moves on each time the slot
//!   takes a new record, so a handle to a dropped record never names the next
//!   one there: it names nothing (audit K #1).
//! - A `hosts:any` record (the shell's ceiling, from its plan line alone) stays
//!   with the process it was made for: its narrowings name exact hosts only,
//!   never a suffix or `hosts:any` ([`narrow`]), and no handle to it is
//!   moved ([`any_host`], which the move checks without this table's lock).
//! - An agent's record carries its day's bytes (P5 task 14, [`Meter`]): every
//!   record narrowed from it shares that one meter, so a narrowing never buys
//!   a fresh budget, and every stream connected on it counts against it.

use crate::hpet;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::net::Ipv4Addr;
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use netdest::{DayMeter, Dest, NO_CLOCK, Protocol};
use spin::Mutex;
use x86_64::instructions::interrupts::without_interrupts;

/// The first record's object id; the fixed destinations sit below it.
pub const FIRST: u64 = 16;
/// Records at most.
const MAX_RECORDS: usize = 256;
/// Resolved addresses one record keeps at most; the oldest go first.
const MAX_RESOLVED: usize = 32;
/// Bits of an id below its generation: the slot.
const SLOT_BITS: u32 = 8;
const _: () = assert!(MAX_RECORDS == 1 << SLOT_BITS);
/// Records one process may have made by narrowing and still hold (audit K
/// #26): one holder cannot pin the table and stop every other narrowing.
pub const MAX_NARROWED: usize = 16;
/// Slots only a plan line's own record ([`create`], no owner) may take, so a
/// spawn never fails because the narrowings filled the table.
pub const PLAN_RESERVED: usize = 8;
/// The least a resolved address counts for the connect check, whatever
/// its TTL: a TTL of 0 (dnsmasq's for local names) or shorter than a dial's
/// wait would otherwise expire before the connect (audit K #18). The DNS
/// cache keeps the server's TTL as it is.
const MIN_CONNECT_TTL_S: u64 = 60;
/// A record this young is never dropped: the step from [`create`] to the
/// handle that names it, preempted at the worst moment, is far shorter.
const FRESH_NS: u64 = 1_000_000_000;

/// An agent destination's bytes a day, shared by every record narrowed from
/// it and every stream on them, with the agent's name, which its refusals
/// are logged under.
pub type Meter = Arc<Metered>;

pub struct Metered {
    /// The plan line it was made for.
    pub agent: alloc::string::String,
    day: Mutex<DayMeter>,
    /// The day of the last refusal logged, and which kinds were logged on it
    /// ([`Metered::first`]).
    logged: Mutex<(u32, u8)>,
}

/// The kinds of refusal a meter logs, each at most once a day.
pub mod refused {
    pub const SEND: u8 = 1;
    pub const RECEIVE: u8 = 2;
    pub const CONNECT: u8 = 4;
    pub const RESOLVE: u8 = 8;
}

impl Metered {
    /// Whether a refusal of `kind` ([`refused`]) on `today` is the first of
    /// its kind that day, worth a log line: an agent that keeps asking past
    /// its budget does not fill the log. A clock gone back is the same day.
    pub fn first(&self, kind: u8, today: u32) -> bool {
        without_interrupts(|| {
            let mut logged = self.logged.lock();
            if today > logged.0 {
                *logged = (today, 0);
            }
            let first = logged.1 & kind == 0;
            logged.1 |= kind;
            first
        })
    }
}

/// What one lookup on an agent's `NetDest` counts against its day: a DNS
/// message's worth, out and back, at its classic 512-byte most. Resolves
/// count against the budget.
pub const RESOLVE_BYTES: u64 = 512;

struct Record {
    /// Its slot's generation when it was made: part of its id.
    generation: u32,
    /// The process whose narrowing made it; none for a plan line's.
    owner: Option<u64>,
    /// When it was made (HPET).
    born: u64,
    dest: Dest,
    /// Addresses it resolved, and the HPET time each stops counting.
    resolved: Vec<(Ipv4Addr, u64)>,
    /// An agent's day's bytes ([`Meter`]); none for every other record.
    meter: Option<Meter>,
}

/// Today, as the meters count days: whole days of the wall clock since 1970.
/// With no wall clock it is [`NO_CLOCK`]: a meter never turns over then, and
/// what it counted carries into the first day the clock shows.
pub fn today() -> u32 {
    crate::clock::unix_seconds()
        .and_then(|s| u32::try_from(s / 86_400).ok())
        .unwrap_or(NO_CLOCK)
}

/// A meter of `mib` MiB a day for agent `agent`, from today.
pub fn meter(mib: u32, agent: &str) -> Meter {
    Arc::new(Metered {
        agent: agent.into(),
        day: Mutex::new(DayMeter::from_mib(mib, today())),
        logged: Mutex::new((0, 0)),
    })
}

/// Each counted line's meter for the boot, by its name: a line started again
/// (a crash, a restart, a run after a remove's undo) counts on the same day,
/// so an agent that ends itself buys no fresh bytes.
static METERS: Mutex<Vec<Meter>> = Mutex::new(Vec::new());

/// Line `agent`'s meter of `mib` MiB a day: the one it had this boot, its
/// budget changed in place when `mib` changed, so the day and what it
/// counted carry on (r261: a fresh meter would start a new day).
pub fn meter_for(agent: &str, mib: u32) -> Meter {
    without_interrupts(|| {
        let mut meters = METERS.lock();
        if let Some(meter) = meters.iter().find(|m| m.agent == agent) {
            meter
                .day
                .lock()
                .set_budget(u64::from(mib) * netdest::meter::MIB);
            return meter.clone();
        }
        let fresh = meter(mib, agent);
        meters.push(fresh.clone());
        fresh
    })
}

/// `f` on `meter`, with interrupts off as every lock here is taken.
pub fn with_meter<R>(meter: &Meter, f: impl FnOnce(&mut DayMeter) -> R) -> R {
    without_interrupts(|| f(&mut meter.day.lock()))
}

static RECORDS: Mutex<Vec<Option<Record>>> = Mutex::new(Vec::new());

/// Which records are `hosts:any`, one bit each, kept beside [`RECORDS`] so a
/// handle move can ask under the handle table's lock: [`create`] takes the
/// handle tables' locks inside this table's, so the other order would deadlock.
static ANY_HOST: [AtomicU64; MAX_RECORDS / 64] = [const { AtomicU64::new(0) }; MAX_RECORDS / 64];
/// Each slot's generation, moved on as it takes a new record.
static GENERATION: [AtomicU32; MAX_RECORDS] = [const { AtomicU32::new(0) }; MAX_RECORDS];
/// Handles to each slot in transit between tables ([`transit`]).
static TRANSIT: [AtomicU32; MAX_RECORDS] = [const { AtomicU32::new(0) }; MAX_RECORDS];

/// A handle to `object` left a table to move to another (`up`), or reached
/// it or was dropped on the way: while any is moving, its record stays.
/// Counted by slot, whatever the generation, so each count is undone.
pub fn transit(object: u64, up: bool) {
    let Some((at, _)) = slot_of(object) else {
        return;
    };
    if up {
        TRANSIT[at].fetch_add(1, Ordering::SeqCst);
    } else {
        let _ = TRANSIT[at].try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1));
    }
}

fn mark_any_host(at: usize, any: bool) {
    let bit = 1u64 << (at % 64);
    match any {
        true => ANY_HOST[at / 64].fetch_or(bit, Ordering::SeqCst),
        false => ANY_HOST[at / 64].fetch_and(!bit, Ordering::SeqCst),
    };
}

/// Whether `object` is a `hosts:any` record: a handle to it is never moved to
/// another process (`handle::take_for`).
pub fn any_host(object: u64) -> bool {
    slot_of(object)
        .is_some_and(|(at, _)| ANY_HOST[at / 64].load(Ordering::SeqCst) & (1u64 << (at % 64)) != 0)
}

/// The slot and generation an id packs, for any id at or above [`FIRST`].
fn slot_of(object: u64) -> Option<(usize, u32)> {
    let raw = object.checked_sub(FIRST)?;
    let at = (raw & (MAX_RECORDS as u64 - 1)) as usize;
    let generation = u32::try_from(raw >> SLOT_BITS).ok()?;
    Some((at, generation))
}

fn id(at: usize, generation: u32) -> u64 {
    FIRST + (u64::from(generation) << SLOT_BITS) + at as u64
}

/// The record `object` names: its slot's, when the generation matches.
fn record_of(records: &[Option<Record>], object: u64) -> Option<&Record> {
    let (at, generation) = slot_of(object)?;
    records
        .get(at)?
        .as_ref()
        .filter(|r| r.generation == generation)
}

fn with<R>(f: impl FnOnce(&mut Vec<Option<Record>>) -> R) -> R {
    without_interrupts(|| f(&mut RECORDS.lock()))
}

/// A new record for `dest`: its object id. When the table is full, records no
/// live handle names (`live`) are dropped first; None if it is still full.
/// A plan line's own record: it may take the slots kept for those.
pub fn create(dest: Dest, live: impl Fn(u64) -> bool) -> Option<u64> {
    create_for(dest, live, None, None)
}

/// [`create`], the record counting its bytes on `meter` when given.
pub fn create_metered(dest: Dest, live: impl Fn(u64) -> bool, meter: Option<Meter>) -> Option<u64> {
    create_for(dest, live, meter, None)
}

/// [`create_metered`] for a narrowing by process `owner` (`Some`): None past
/// [`MAX_NARROWED`] of its own still named, or when only the slots kept for
/// plan lines are left.
fn create_for(
    dest: Dest,
    live: impl Fn(u64) -> bool,
    meter: Option<Meter>,
    owner: Option<u64>,
) -> Option<u64> {
    with(|records| {
        if let Some(pid) = owner {
            let mine = records
                .iter()
                .enumerate()
                .filter_map(|(i, r)| r.as_ref().map(|r| (i, r)))
                .filter(|(i, r)| r.owner == Some(pid) && live(id(*i, r.generation)))
                .count();
            if mine >= MAX_NARROWED {
                return None;
            }
        }
        // A plan line needs one slot; a narrowing leaves the last few free
        // slots to plan lines. Short of that, records nothing names go first,
        // whether the table is full or only short of the reserve (#1181's
        // review: the reserve must not stop a narrowing the sweep would make
        // room for).
        let needed = if owner.is_some() {
            PLAN_RESERVED + 1
        } else {
            1
        };
        if room(records) < needed {
            sweep(records, &live);
        }
        if room(records) < needed {
            return None;
        }
        let at = match records.iter().position(Option::is_none) {
            Some(at) => at,
            None => {
                records.push(None);
                records.len() - 1
            }
        };
        let generation = GENERATION[at]
            .fetch_add(1, Ordering::SeqCst)
            .wrapping_add(1);
        mark_any_host(at, dest.any_host);
        records[at] = Some(Record {
            generation,
            owner,
            born: hpet::nanos(),
            dest,
            resolved: Vec::new(),
            meter,
        });
        Some(id(at, generation))
    })
}

/// Free slots now, the table's room to grow counted in (the boot case's view
/// of [`room`]).
pub fn free_slots() -> usize {
    with(|records| room(records))
}

/// Free slots, the table's room to grow counted in.
fn room(records: &[Option<Record>]) -> usize {
    records.iter().filter(|r| r.is_none()).count() + (MAX_RECORDS - records.len())
}

/// Drops every record nothing names: no handle in a table (`live`), none
/// moving between tables, and not made within [`FRESH_NS`].
fn sweep(records: &mut [Option<Record>], live: &impl Fn(u64) -> bool) {
    let now = hpet::nanos();
    for (i, slot) in records.iter_mut().enumerate() {
        let Some(record) = slot else {
            continue;
        };
        // The transit count first, then the tables, then whether any handle
        // moved meanwhile: one of the three sees a handle that moved while
        // it looked.
        let before = crate::handle::moves();
        let named = TRANSIT[i].load(Ordering::SeqCst) != 0
            || live(id(i, record.generation))
            || crate::handle::moves() != before
            || now.saturating_sub(record.born) < FRESH_NS;
        if !named {
            *slot = None;
        }
    }
}

/// The destination `object` names, if it is a record.
pub fn dest(object: u64) -> Option<Dest> {
    with(|records| record_of(records, object).map(|r| r.dest.clone()))
}

/// How many records counting on `meter` a handle still names (`live`):
/// `agent-net-fetch`'s check that an ended agent's network went with it.
pub fn named_on(meter: &Meter, live: impl Fn(u64) -> bool) -> usize {
    with(|records| {
        records
            .iter()
            .enumerate()
            .filter_map(|(i, r)| r.as_ref().map(|r| (i, r)))
            .filter(|(i, r)| {
                r.meter.as_ref().is_some_and(|m| Arc::ptr_eq(m, meter))
                    && live(id(*i, r.generation))
            })
            .count()
    })
}

/// The meter `object`'s record counts on, if it is an agent's.
pub fn meter_of(object: u64) -> Option<Meter> {
    with(|records| record_of(records, object)?.meter.clone())
}

/// Whether a resolve of `name` on `object` may be answered.
pub fn allows_name(object: u64, name: &str) -> bool {
    dest(object).is_some_and(|d| d.allows_name(name))
}

/// Keeps `addresses`, which `object` resolved, for `ttl_s` seconds.
pub fn resolved(object: u64, addresses: &[Ipv4Addr], ttl_s: u64) {
    let Some((at, generation)) = slot_of(object) else {
        return;
    };
    let now = hpet::nanos();
    let ttl_s = ttl_s.max(MIN_CONNECT_TTL_S);
    let until = now.saturating_add(ttl_s.saturating_mul(1_000_000_000));
    with(|records| {
        let Some(Some(record)) = records.get_mut(at) else {
            return;
        };
        if record.generation != generation {
            return;
        }
        record
            .resolved
            .retain(|(addr, ends)| *ends > now && !addresses.contains(addr));
        for &addr in addresses {
            if record.resolved.len() == MAX_RESOLVED {
                record.resolved.remove(0);
            }
            record.resolved.push((addr, until));
        }
    });
}

/// Whether a connect on `object` may reach `addr`:`port` over `protocol`: in
/// its literal ranges, or an address it resolved whose TTL has not run out,
/// on one of its ports.
pub fn may_connect(object: u64, protocol: Protocol, addr: Ipv4Addr, port: u16) -> bool {
    let now = hpet::nanos();
    with(|records| {
        let Some(record) = record_of(records, object) else {
            return false;
        };
        record.dest.allows_literal(protocol, addr, port)
            || (record.dest.allows_resolved_port(protocol, port)
                && !special(addr)
                && record
                    .resolved
                    .iter()
                    .any(|(a, ends)| *a == addr && *ends > now))
    })
}

/// An address a name's answer must not lead to unless the record names it
/// literally (lane C's review of task 1): this machine, the link, nothing,
/// everyone or a group, and a private network (audit K #17): 10/8,
/// 172.16/12, 192.168/16, the carrier's 100.64/10, 0/8 and 240/4. An answer
/// pointing there is how DNS rebinding reaches what the app was never given,
/// and a probe of the person's LAN and the VM host on its ports.
///
/// One exception, for the boot cases' own network: with `online=test` on
/// the kernel command line, QEMU's user network 10.0.2.0/24 (the mock DNS's
/// fixtures and the HTTPS mock) is not refused. A release image never
/// carries that word (`xtask::image::slots::build_release`).
fn special(addr: Ipv4Addr) -> bool {
    netdest::special(addr, test_network())
}

/// Whether a name's answer may lead to `addr`: RESOLVE_ON hands an app only
/// such addresses, and keeps only them for its connects.
pub fn answerable(addr: Ipv4Addr) -> bool {
    !special(addr)
}

/// Whether the boot runs on the boot cases' test network: `online=test` on a
/// test boot (a `test=` word), as the kernel's other test words count only
/// there. A plain boot with the word, `xtask vbox` under VirtualBox's NAT
/// say, where 10.0.2.2 is the host machine, gets the full rule.
fn test_network() -> bool {
    crate::test_boot()
        && crate::cmdline()
            .split_whitespace()
            .any(|word| word == "online=test")
}

/// A record for `narrower`, made from `object`'s, if `object`'s covers it:
/// its id. The addresses `object` resolved do not carry over.
pub fn narrow(
    object: u64,
    narrower: Dest,
    live: impl Fn(u64) -> bool,
    owner: u64,
) -> Result<u64, kabi::Error> {
    let wider = dest(object).ok_or(kabi::Error::Invalid)?;
    // `hosts:any` is made only from the shell's plan line, never by narrowing,
    // and narrows only to exact hosts: a suffix such as `co.uk` would carry
    // much of it away (C on #760).
    let suffix_of_any = wider.any_host && !narrower.exact;
    if narrower.any_host || suffix_of_any || !narrower.within(&wider) {
        return Err(kabi::Error::Permission);
    }
    // The narrower record counts on the wider one's meter: never a fresh day.
    create_for(narrower, live, meter_of(object), Some(owner)).ok_or(kabi::Error::NoMemory)
}
