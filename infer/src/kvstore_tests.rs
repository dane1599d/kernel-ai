//! The KV store (agents OS plan F4) on a generated model: a preempted request's
//! state, parked in the pool, spilled, demoted from the pool to a spill, or
//! dropped, answers as a fresh slot does when it comes back; the pool and the
//! region hold to their room and give it back.

extern crate std;

use crate::chat::{Engine, Role, Turn};
use crate::fixture::{self, Spec};
use crate::kvstore::{
    Applied, KvStore, MAX_POOL_BYTES, Move, Place, Region, TABLE_MIN, Tidy, Unkept, first_file,
    pool_budget, request_key,
};
use crate::segments::{self, Key, Snapshot};
use crate::segments_tests::{ROOMY, key, later, reply, saved};
use alloc::vec;
use alloc::vec::Vec;
use quant::Tier;

/// A region in memory, which can be made to fail its writes, and which takes
/// only whole blocks at a block's offset, as a disk does.
struct Mem {
    bytes: Vec<u8>,
    fail_writes: bool,
    /// A write at this offset fails, once.
    fail_once_at: Option<u64>,
    /// The flush after this many more fails.
    fail_flush_after: Option<usize>,
    /// A read at this offset fails, once.
    fail_read_at: Option<u64>,
    /// Every write that touches these bytes fails.
    fail_range: Option<(u64, u64)>,
    block: u64,
    step: usize,
}

impl Mem {
    fn new(len: usize) -> Self {
        Self::sectored(len, 1)
    }

    fn sectored(len: usize, block: u64) -> Self {
        Self {
            bytes: vec![0; len],
            fail_writes: false,
            fail_read_at: None,
            fail_range: None,
            step: 64 << 10,
            fail_once_at: None,
            fail_flush_after: None,
            block,
        }
    }

    fn whole(&self, at: u64, len: usize) -> bool {
        at.is_multiple_of(self.block) && (len as u64).is_multiple_of(self.block)
    }
}

impl Region for Mem {
    fn size(&self) -> u64 {
        self.bytes.len() as u64
    }

    fn block(&self) -> u64 {
        self.block
    }

    fn step(&self) -> usize {
        self.step
    }

    fn read_at(&mut self, at: u64, buf: &mut [u8]) -> bool {
        assert!(self.whole(at, buf.len()), "a read of part of a block");
        if self.fail_read_at == Some(at) {
            self.fail_read_at = None;
            return false;
        }
        let at = at as usize;
        match self.bytes.get(at..at + buf.len()) {
            Some(part) => {
                buf.copy_from_slice(part);
                true
            }
            None => false,
        }
    }

    fn write_at(&mut self, at: u64, bytes: &[u8]) -> bool {
        assert!(self.whole(at, bytes.len()), "a write of part of a block");
        let end = at + bytes.len() as u64;
        if self
            .fail_range
            .is_some_and(|(from, to)| at < to && from < end)
        {
            return false;
        }
        if self
            .fail_once_at
            .is_some_and(|fail| (at..at + bytes.len() as u64).contains(&fail))
        {
            self.fail_once_at = None;
            return false;
        }
        let at = at as usize;
        match self.bytes.get_mut(at..at + bytes.len()) {
            Some(part) if !self.fail_writes => {
                part.copy_from_slice(bytes);
                true
            }
            _ => false,
        }
    }

    fn flush(&mut self) -> bool {
        match self.fail_flush_after {
            Some(0) => {
                self.fail_flush_after = None;
                false
            }
            Some(n) => {
                self.fail_flush_after = Some(n - 1);
                true
            }
            None => true,
        }
    }
}

const REQUEST: u64 = 3;
const AGENT: u32 = 7;
const ROOM: usize = 4 << 20;

fn engine(bytes: &[u8]) -> Engine<'_> {
    Engine::load(bytes, Tier::best(), 256, ROOMY).unwrap()
}

/// The state of [`saved`], computed in `engine`'s slot.
fn computed(engine: &mut Engine<'_>) {
    reply(engine, &saved(), 1);
}

/// The next reply after a restore of `n` positions, against a fresh engine's.
/// With none restored, the reply reuses only what the slot's last prompt
/// shares with it, as any prompt does.
fn answers_as_fresh(bytes: &[u8], restored: &mut Engine<'_>, n: usize) {
    let got = reply(restored, &later(), 12);
    let want = reply(&mut engine(bytes), &later(), 12);
    if n > 0 {
        assert_eq!(got.cached, n);
    }
    assert_eq!((got.bytes, got.tokens), (want.bytes, want.tokens));
}

/// The agent's state goes `route`, another prompt takes the slot, and the
/// state comes back: the positions the restore gives.
fn round_trip(
    bytes: &[u8],
    store: &mut KvStore<Mem>,
    route: &[Place],
    k: &Key,
) -> (Engine<'static>, usize) {
    // The engine outlives this call only through `bytes`, which the tests leak.
    let bytes: &'static [u8] = Vec::leak(bytes.to_vec());
    let mut e = engine(bytes);
    computed(&mut e);
    // As agentsched's moves come: out of the slot, on through the route, back in.
    let mut from = Place::Slot;
    for &to in route {
        let mv = Move {
            request: REQUEST,
            from,
            to,
        };
        assert_eq!(
            store.apply(&mut e, k, mv, AGENT, &saved()),
            Ok(Applied::Kept)
        );
        from = to;
    }
    reply(&mut e, &[Turn::new(Role::User, "something else")], 4);
    let back = Move {
        request: REQUEST,
        from,
        to: Place::Slot,
    };
    let Ok(Applied::Restored(n)) = store.apply(&mut e, k, back, AGENT, &later()) else {
        panic!("{route:?} did not come back");
    };
    (e, n)
}

#[test]
fn a_state_restored_from_every_place_answers_as_a_fresh_slot() {
    let bytes = fixture::build(&Spec::tiny());
    let k = key(Tier::best());
    let routes: [&[Place]; 4] = [
        &[Place::Ram],
        &[Place::Spill],
        &[Place::Ram, Place::Spill],
        &[Place::Cold],
    ];
    for route in routes {
        let mut store = KvStore::new(MAX_POOL_BYTES, Some(Mem::new(ROOM)));
        let (mut e, n) = round_trip(&bytes, &mut store, route, &k);
        assert_eq!(n > 0, route != [Place::Cold], "{route:?}");
        answers_as_fresh(&bytes, &mut e, n);
        // Restored, it is kept nowhere: its pool bytes and its room are free.
        assert_eq!(store.place(REQUEST), None, "{route:?}");
        assert_eq!(store.ram_bytes(), 0);
    }
}

/// On a disk of 512-byte sectors, every read and write is whole sectors, the
/// files sit on sector boundaries, and the states still come back exactly.
#[test]
fn spills_on_a_sectored_region_take_whole_sectors_and_come_back() {
    const SECTOR: u64 = 512;
    let bytes = fixture::build(&Spec::tiny());
    let k = key(Tier::best());
    for route in [&[Place::Spill][..], &[Place::Ram, Place::Spill]] {
        let mut store = KvStore::new(MAX_POOL_BYTES, Some(Mem::sectored(ROOM, SECTOR)));
        let (mut e, n) = round_trip(&bytes, &mut store, route, &k);
        assert!(n > 0, "{route:?}");
        answers_as_fresh(&bytes, &mut e, n);
    }
    // Two files in a region of exactly their rounded room, the second after
    // the first's last, padded sector.
    let mut e = engine(&bytes);
    computed(&mut e);
    let file = e.slot_file_bytes() as u64;
    let room = file.div_ceil(SECTOR) * SECTOR;
    assert_ne!(
        file, room,
        "the fixture's file should not fill whole sectors"
    );
    let region = Mem::sectored((first_file(SECTOR) + 2 * room) as usize, SECTOR);
    let mut store = KvStore::new(MAX_POOL_BYTES, Some(region));
    store.park(&e, &k, 1, Place::Spill).unwrap();
    store.park(&e, &k, 2, Place::Spill).unwrap();
    assert_eq!(store.park(&e, &k, 3, Place::Spill), Err(Unkept::NoRoom));
    for request in [2, 1] {
        assert!(store.restore(&mut e, &k, request, &later()).unwrap() > 0);
    }
    // A block that does not divide the store's step is no region for it.
    let mut odd = KvStore::new(MAX_POOL_BYTES, Some(Mem::sectored(ROOM, 3)));
    assert_eq!(odd.park(&e, &k, 1, Place::Spill), Err(Unkept::NoRoom));
}

#[test]
fn a_demoted_snapshot_is_the_file_the_slot_saves() {
    let bytes = fixture::build(&Spec::tiny());
    let k = key(Tier::best());
    let mut e = engine(&bytes);
    computed(&mut e);
    let mut saved_file = Vec::new();
    e.save_slot(&k, &mut |b| {
        saved_file.extend_from_slice(b);
        true
    })
    .unwrap();
    let mut snapshot = Snapshot::new();
    e.snapshot_slot(&k, &mut snapshot).unwrap();
    let mut from_snapshot = Vec::new();
    segments::save_snapshot(&snapshot, &mut |b| {
        from_snapshot.extend_from_slice(b);
        true
    })
    .unwrap();
    assert_eq!(from_snapshot, saved_file);
    assert_eq!(segments::snapshot_file_bytes(&snapshot), saved_file.len());
    assert_eq!(e.slot_file_bytes(), saved_file.len());
    assert!(segments::save_snapshot(&Snapshot::new(), &mut |_| true).is_err());
}

#[test]
fn the_pool_and_the_region_keep_to_their_room() {
    let bytes = fixture::build(&Spec::tiny());
    let k = key(Tier::best());
    let mut e = engine(&bytes);
    computed(&mut e);
    // A pool too small for the snapshot keeps nothing.
    let mut store = KvStore::new(16, Some(Mem::new(ROOM)));
    assert_eq!(
        store.park(&e, &k, REQUEST, Place::Ram),
        Err(Unkept::PoolFull)
    );
    assert_eq!(store.place(REQUEST), None);
    // No region, or one too small: no spill.
    let mut none: KvStore<Mem> = KvStore::new(MAX_POOL_BYTES, None);
    assert_eq!(
        none.park(&e, &k, REQUEST, Place::Spill),
        Err(Unkept::NoRoom)
    );
    let file = e.slot_file_bytes();
    let table = 2 * TABLE_MIN as usize;
    let mut small = KvStore::new(MAX_POOL_BYTES, Some(Mem::new(table + file - 1)));
    assert_eq!(
        small.park(&e, &k, REQUEST, Place::Spill),
        Err(Unkept::NoRoom)
    );
    // A region with room for one file holds two in turn: a restored one's room
    // is given back.
    let mut one = KvStore::new(MAX_POOL_BYTES, Some(Mem::new(table + file)));
    one.park(&e, &k, 1, Place::Spill).unwrap();
    assert_eq!(one.park(&e, &k, 2, Place::Spill), Err(Unkept::NoRoom));
    one.restore(&mut e, &k, 1, &later()).unwrap();
    computed(&mut e);
    one.park(&e, &k, 2, Place::Spill).unwrap();
    assert_eq!(one.place(2), Some(Place::Spill));
}

#[test]
fn a_spill_that_fails_keeps_nothing_and_the_run_prefills() {
    let bytes = fixture::build(&Spec::tiny());
    let k = key(Tier::best());
    let mut e = engine(&bytes);
    computed(&mut e);
    let mut failing = Mem::new(ROOM);
    failing.fail_writes = true;
    let mut store = KvStore::new(MAX_POOL_BYTES, Some(failing));
    assert_eq!(
        store.park(&e, &k, REQUEST, Place::Spill),
        Err(Unkept::Failed)
    );
    assert_eq!(store.place(REQUEST), None);
    assert_eq!(store.restore(&mut e, &k, REQUEST, &later()), Ok(0));
    // A demotion that fails leaves the state cold, and the pool empty.
    let mut store = KvStore::new(MAX_POOL_BYTES, Some(Mem::new(16)));
    store.park(&e, &k, REQUEST, Place::Ram).unwrap();
    assert!(store.ram_bytes() > 0);
    assert_eq!(store.demote(REQUEST, Place::Spill), Err(Unkept::NoRoom));
    assert_eq!((store.place(REQUEST), store.ram_bytes()), (None, 0));
}

#[test]
fn another_requests_state_is_refused_and_the_slot_left_empty() {
    let bytes = fixture::build(&Spec::tiny());
    let k = key(Tier::best());
    let other = Key {
        pack_id: segments::spill_pack_id(9, 9),
        ..k
    };
    for to in [Place::Ram, Place::Spill] {
        let mut e = engine(&bytes);
        computed(&mut e);
        let mut store = KvStore::new(MAX_POOL_BYTES, Some(Mem::new(ROOM)));
        store.park(&e, &k, REQUEST, to).unwrap();
        assert!(
            store.restore(&mut e, &other, REQUEST, &later()).is_err(),
            "{to:?}"
        );
        answers_as_fresh(&bytes, &mut e, 0);
    }
}

#[test]
fn the_pool_takes_what_is_free_up_to_512_mib() {
    assert_eq!(pool_budget(6 << 30), 512 << 20);
    assert_eq!(pool_budget(100 << 20), 100 << 20);
    assert_eq!(pool_budget(0), 0);
}

/// A state kept for one agent's request does not come back for another
/// agent's, as the rig keys them: the slot is left empty.
#[test]
fn a_move_back_for_another_agent_is_refused() {
    let bytes = fixture::build(&Spec::tiny());
    let model = key(Tier::best());
    assert_ne!(
        request_key(&model, AGENT, REQUEST),
        request_key(&model, AGENT + 1, REQUEST)
    );
    for to in [Place::Ram, Place::Spill] {
        let mut e = engine(&bytes);
        computed(&mut e);
        let mut store = KvStore::new(MAX_POOL_BYTES, Some(Mem::new(ROOM)));
        let out = Move {
            request: REQUEST,
            from: Place::Slot,
            to,
        };
        store.apply(&mut e, &model, out, AGENT, &saved()).unwrap();
        let back = Move {
            request: REQUEST,
            from: to,
            to: Place::Slot,
        };
        let got = store.apply(&mut e, &model, back, AGENT + 1, &later());
        assert!(matches!(got, Err(Unkept::Refused(_))), "{to:?}: {got:?}");
        answers_as_fresh(&bytes, &mut e, 0);
    }
    let mut store: KvStore<Mem> = KvStore::new(MAX_POOL_BYTES, None);
    let nowhere = Move {
        request: REQUEST,
        from: Place::Cold,
        to: Place::Ram,
    };
    let mut e = engine(&bytes);
    assert_eq!(
        store.apply(&mut e, &model, nowhere, AGENT, &saved()),
        Err(Unkept::Elsewhere)
    );
}

/// Forgetting really forgets (agents OS plan F4, ADR 0013 section 3): a spill
/// file let go is overwritten with zeros on the region, and a snapshot let go
/// is wiped. A region that fails the zeros says so.
#[test]
fn a_forgotten_state_is_scrubbed() {
    let bytes = fixture::build(&Spec::tiny());
    let k = key(Tier::best());
    let mut e = engine(&bytes);
    computed(&mut e);
    let mut store = KvStore::new(MAX_POOL_BYTES, Some(Mem::sectored(ROOM, 512)));
    store.park(&e, &k, REQUEST, Place::Spill).unwrap();
    store.park(&e, &k, REQUEST + 1, Place::Ram).unwrap();
    let written = |store: &mut KvStore<Mem>| written(store.region_mut().unwrap());
    assert!(written(&mut store) > 0);
    assert!(store.forget(REQUEST));
    assert_eq!(written(&mut store), 0, "the spill file's blocks are zeros");
    assert_eq!(store.place(REQUEST), None);
    assert!(store.forget(REQUEST + 1));
    assert_eq!(store.ram_bytes(), 0);
    // A state brought back is scrubbed where it was kept.
    store.park(&e, &k, REQUEST, Place::Spill).unwrap();
    assert!(written(&mut store) > 0);
    store.restore(&mut e, &k, REQUEST, &saved()).unwrap();
    assert_eq!(written(&mut store), 0, "a restored spill file is scrubbed");
    computed(&mut e);
    // A failed scrub is said, and the file keeps its room and its line in the
    // table until its zeros take, at the next let-go.
    store.park(&e, &k, REQUEST, Place::Spill).unwrap();
    store.region_mut().unwrap().fail_writes = true;
    assert!(!store.forget(REQUEST));
    assert_eq!((store.place(REQUEST), store.unscrubbed()), (None, 1));
    store.region_mut().unwrap().fail_writes = false;
    assert_eq!(store.tidy(u64::MAX), Tidy::Clean);
    assert_eq!((written(&mut store), store.unscrubbed()), (0, 0));
    // A wiped snapshot holds nothing, keeps its buffers, and every byte of
    // their memory is zero (a `clear` alone would leave the keys and values).
    let mut snapshot = Snapshot::new();
    e.snapshot_slot(&k, &mut snapshot).unwrap();
    let held = snapshot.capacities();
    assert!(!snapshot.memory_is_zero());
    snapshot.wipe();
    assert_eq!((snapshot.positions(), snapshot.bytes()), (0, 0));
    assert_eq!(snapshot.capacities(), held);
    assert!(snapshot.memory_is_zero());
}

/// Bytes past the region's table that are not zero: what files left there.
fn written(mem: &Mem) -> usize {
    mem.bytes[2 * TABLE_MIN as usize..]
        .iter()
        .filter(|b| **b != 0)
        .count()
}

/// A spill file left by a store that never let it go (llm restarted, the
/// machine rebooted or lost power) is zeroed by the next store opened over the
/// same region, before it spills anything; so is one whose zeros failed.
#[test]
fn a_store_opened_again_zeroes_what_the_last_one_left() {
    let bytes = fixture::build(&Spec::tiny());
    let k = key(Tier::best());
    let mut e = engine(&bytes);
    computed(&mut e);
    let mut store = KvStore::new(MAX_POOL_BYTES, Some(Mem::sectored(ROOM, 512)));
    store.park(&e, &k, 1, Place::Spill).unwrap();
    store.park(&e, &k, 2, Place::Spill).unwrap();
    store.region_mut().unwrap().fail_writes = true;
    assert!(!store.forget(2));
    let mut left = store.into_region().unwrap();
    assert!(written(&left) > 0);
    left.fail_writes = false;
    let mut again = KvStore::new(MAX_POOL_BYTES, Some(left));
    // Both are named, their room taken, until idle turns zero them, a few
    // blocks a turn; a spill meanwhile goes elsewhere.
    assert_eq!(again.unscrubbed(), 2);
    again.park(&e, &k, 3, Place::Spill).unwrap();
    let mut turns = 0;
    while again.tidy(4096) != Tidy::Clean {
        turns += 1;
        assert!(turns < 10_000);
    }
    assert!(turns > 2, "the zeroing is spread over idle turns");
    assert_eq!(again.unscrubbed(), 0);
    assert!(again.forget(3));
    assert_eq!(
        written(again.region_mut().unwrap()),
        0,
        "nothing left of any file"
    );
    assert_eq!(again.place(1), None);
    // A third store finds an empty table.
    let mut third = KvStore::new(MAX_POOL_BYTES, again.into_region());
    assert_eq!(third.unscrubbed(), 0);
    assert_eq!(third.tidy(4096), Tidy::Clean);
}

/// While the table cannot be read, it is neither written nor spilled to: an
/// idle turn reads it again, and only then does a spill go.
#[test]
fn an_unread_table_is_left_alone_until_it_reads() {
    let bytes = fixture::build(&Spec::tiny());
    let k = key(Tier::best());
    let mut e = engine(&bytes);
    computed(&mut e);
    let mut first = KvStore::new(MAX_POOL_BYTES, Some(Mem::sectored(ROOM, 512)));
    first.park(&e, &k, 1, Place::Spill).unwrap();
    let mut left = first.into_region().unwrap();
    let table: Vec<u8> = left.bytes[..2 * TABLE_MIN as usize].to_vec();
    left.fail_read_at = Some(0);
    let mut store = KvStore::new(MAX_POOL_BYTES, Some(left));
    assert_eq!(store.park(&e, &k, 2, Place::Spill), Err(Unkept::NoRoom));
    assert_eq!(store.region_mut().unwrap().bytes[..table.len()], table[..]);
    // The next idle turn reads it: the old file is named, and zeroed.
    while store.tidy(u64::MAX) != Tidy::Clean {}
    store.park(&e, &k, 2, Place::Spill).unwrap();
    assert!(store.forget(2));
    assert_eq!(written(store.region_mut().unwrap()), 0);
}

/// Feeds a spill `len` bytes of `fill`, a header-sized piece then 64 KiB ones,
/// as the engine does.
/// Where a spill's bytes go.
type Out<'a> = dyn FnMut(&[u8]) -> bool + 'a;

fn feed(len: usize, fill: u8) -> impl FnOnce(&mut Out<'_>) -> bool {
    move |out| {
        let piece = vec![fill; 64 << 10];
        let mut left = len;
        // A short piece first, as a file's header is: the rest then cross
        // every step's end part way.
        let mut first = true;
        while left > 0 {
            let take = left.min(if first { 96 } else { piece.len() });
            first = false;
            if !out(&piece[..take]) {
                return false;
            }
            left -= take;
        }
        true
    }
}

/// A named file the store cannot zero (past the probed end, here) is kept
/// named in every table it writes, never dropped: a store that sees the whole
/// region again zeroes it.
#[test]
fn a_file_that_cannot_be_zeroed_stays_named() {
    let mut big = KvStore::new(MAX_POOL_BYTES, Some(Mem::sectored(4 * ROOM, 512)));
    // Room ahead of the big file, freed again.
    big.spill(0, 64 << 10, feed(64 << 10, 7)).unwrap();
    big.spill(1, 2 * ROOM as u64, feed(2 * ROOM, 0xab)).unwrap();
    assert!(big.forget(0));
    let mut mem = big.into_region().unwrap();
    // A probe that came up short: the file runs past what this store sees.
    let rest = mem.bytes.split_off(ROOM);
    let mut short = KvStore::new(MAX_POOL_BYTES, Some(mem));
    assert_eq!(short.unscrubbed(), 1);
    assert_eq!(short.tidy(u64::MAX), Tidy::Clean, "nothing it can zero");
    // A spill writes the table again, still naming the file.
    short.spill(2, 4096, feed(4096, 1)).unwrap();
    assert!(short.forget(2));
    let mut mem = short.into_region().unwrap();
    mem.bytes.extend_from_slice(&rest);
    let mut whole = KvStore::new(MAX_POOL_BYTES, Some(mem));
    assert_eq!(whole.unscrubbed(), 1);
    while whole.tidy(u64::MAX) != Tidy::Clean {}
    assert_eq!(written(whole.region_mut().unwrap()), 0);
}

/// With a 512 KiB step, as llm's, a file of many steps goes out through one
/// step's buffer, which never grows (a debug assert in `spill`), and is the
/// file on the disk.
#[test]
fn a_spill_in_512_kib_steps_never_grows_its_buffer() {
    let mut region = Mem::sectored(8 * ROOM, 4096);
    region.step = 512 << 10;
    let mut store = KvStore::new(MAX_POOL_BYTES, Some(region));
    let len = (2 << 20) + 12_345;
    store.spill(1, len as u64, feed(len, 0x5a)).unwrap();
    let mem = store.region_mut().unwrap();
    let first = 2 * TABLE_MIN as usize;
    assert!(mem.bytes[first..first + len].iter().all(|b| *b == 0x5a));
    assert!(
        mem.bytes[first + len..first + len.next_multiple_of(4096)]
            .iter()
            .all(|b| *b == 0)
    );
    assert!(store.forget(1));
    assert_eq!(written(store.region_mut().unwrap()), 0);
}

/// On a disk of 4 KiB blocks every write is whole blocks, the last one padded
/// and the flush's too, so a spill goes and comes back.
#[test]
fn spills_on_a_4k_block_region_go_and_come_back() {
    let bytes = fixture::build(&Spec::tiny());
    let k = key(Tier::best());
    for route in [&[Place::Spill][..], &[Place::Ram, Place::Spill]] {
        let mut store = KvStore::new(MAX_POOL_BYTES, Some(Mem::sectored(ROOM, 4096)));
        let (mut e, n) = round_trip(&bytes, &mut store, route, &k);
        assert!(n > 0, "{route:?}");
        answers_as_fresh(&bytes, &mut e, n);
        assert_eq!(
            written(store.region_mut().unwrap()),
            0,
            "{route:?}: let go once back"
        );
    }
}

/// A spill that fails part way leaves nothing of what it wrote.
#[test]
fn a_spill_that_fails_part_way_is_zeroed() {
    let bytes = fixture::build(&Spec::tiny());
    let k = key(Tier::best());
    let mut e = engine(&bytes);
    computed(&mut e);
    let mut store = KvStore::new(MAX_POOL_BYTES, Some(Mem::sectored(ROOM, 512)));
    // The file's flush fails, after the table's and the whole file is on the
    // disk.
    store.region_mut().unwrap().fail_flush_after = Some(1);
    assert_eq!(
        store.park(&e, &k, REQUEST, Place::Spill),
        Err(Unkept::Failed)
    );
    assert_eq!((store.place(REQUEST), store.unscrubbed()), (None, 0));
    assert_eq!(written(store.region_mut().unwrap()), 0);
    // A write that fails at the file's start leaves nothing either.
    store.region_mut().unwrap().fail_once_at = Some(2 * TABLE_MIN);
    assert_eq!(
        store.park(&e, &k, REQUEST, Place::Spill),
        Err(Unkept::Failed)
    );
    assert_eq!(written(store.region_mut().unwrap()), 0);
}

/// A named file whose zeros never take goes to the back each time: the files
/// behind it are zeroed, and it keeps its name and its room.
#[test]
fn a_file_that_never_zeroes_does_not_hold_the_others_up() {
    let mut store = KvStore::new(MAX_POOL_BYTES, Some(Mem::sectored(4 * ROOM, 512)));
    store.spill(1, 64 << 10, feed(64 << 10, 1)).unwrap();
    store.spill(2, 64 << 10, feed(64 << 10, 2)).unwrap();
    let mut mem = store.into_region().unwrap();
    let first = 2 * TABLE_MIN;
    mem.fail_range = Some((first, first + 512));
    let mut store = KvStore::new(MAX_POOL_BYTES, Some(mem));
    assert_eq!(store.tidy(u64::MAX), Tidy::Failed);
    assert_eq!(store.tidy(u64::MAX), Tidy::More);
    assert_eq!(store.unscrubbed(), 1);
    let mem = store.region_mut().unwrap();
    let second = (first + (64 << 10)) as usize;
    assert!(
        mem.bytes[second..second + (64 << 10)]
            .iter()
            .all(|b| *b == 0)
    );
    for _ in 0..3 {
        assert_eq!(store.tidy(u64::MAX), Tidy::Failed);
    }
    assert_eq!((store.unscrubbed(), store.scrub_failures()), (1, 4));
}

/// A gap the store would spill into is inside the probed region and starts on
/// a block, whatever the named files around it.
#[test]
fn room_is_inside_the_region_and_on_a_block() {
    let mut big = KvStore::new(MAX_POOL_BYTES, Some(Mem::sectored(4 * ROOM, 4096)));
    big.spill(1, 64 << 10, feed(64 << 10, 1)).unwrap();
    big.spill(2, 3 * ROOM as u64, feed(3 * ROOM, 2)).unwrap();
    assert!(big.forget(1));
    let mut mem = big.into_region().unwrap();
    mem.bytes.truncate(2 * ROOM);
    let mut short = KvStore::new(MAX_POOL_BYTES, Some(mem));
    // The big file runs past the end: no gap past it, only the one before.
    assert_eq!(
        short.spill(3, 2 * ROOM as u64, feed(2 * ROOM, 3)),
        Err(Unkept::NoRoom)
    );
    short.spill(4, 64 << 10, feed(64 << 10, 4)).unwrap();
    assert!(short.forget(4));
}
