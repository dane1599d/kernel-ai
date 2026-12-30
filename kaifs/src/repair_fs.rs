//! `check --repair` on a whole filesystem: the space and history rules, then
//! each volume's namespace rules ([`crate::repair`]), each step its own commit.
//!
//! 0. **Space.** Before anything is written, every block still reached, as far
//!    as its nodes read, is taken out of free and pending space: each volume's
//!    live tree and snapshots with their records, the volume table and the
//!    allocator's chain. No repair write can then land on a block something
//!    names, and the commit writes the allocator's base anew. A pending run
//!    that overlaps is dropped whole; the rest of it is the GC's. A disk that
//!    does not mount is mounted by [`mount_to_repair`] from the newest commit
//!    whose volume table reads, its allocator rebuilt from what every commit on
//!    the rings reaches.
//! 7. **History.** A snapshot whose blocks or namespace do not check is
//!    dropped, with the UNDO records it backs, and so is an UNDO record that
//!    does not decode or hold. Those actions lose their undo; nothing else
//!    changes. The blocks wait for the GC. A snapshot whose root is newer than
//!    it, that gives a block another birth than its volume's trees agree on, or
//!    that reaches a block of another structure, does not check
//!    ([`crate::repair_births`]): a writer trusts births to know what a
//!    snapshot still reads.
//!
//! Before those, a volume table that does not check (its root newer than its
//! commit, a pointer newer than the node holding it, a node whose item count is
//! too low) is written again whole from the entries that read, its own commit;
//! the old one's blocks wait for the GC. Entries a low count hides are lost,
//! whole volumes among them, and a snapshot with such a node is dropped.
//! Then rules 1-6 run on each volume's live tree, in volume order. It refuses
//! what [`repair`] refuses.

use crate::Error;
use crate::allocator::{Allocator, run_of};
use crate::buddy::Run;
use crate::check::{Cache, Held, Leaves, summarise, tree_runs};
use crate::csum::Csum;
use crate::dev::BlockDev;
use crate::format::{self, BlockPtr};
use crate::fs::{Faults, Fs, Io, Snap, record_of};
use crate::io::Meta;
use crate::ns_check::{check_tree, undo_holds};
use crate::repair::repair;
use crate::repair_births::{Others, chosen, live_runs};
use crate::tree::{Child, Key, Node, Tree};
use crate::vol::decode_undo;
use alloc::collections::BTreeSet;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// Applies every rule and commits what each changed. Returns one line a change,
/// a volume's lines led by its name; none if the filesystem kept them all.
pub fn repair_fs<D: BlockDev>(fs: &mut Fs<D>) -> Result<Vec<String>, Error> {
    if !fs.writable() {
        return Err(Error::ReadOnly);
    }
    if !fs.repairable() {
        return Err(Error::Unsupported(
            "an unknown compat feature: repair refuses",
        ));
    }
    if !fs.is_clean() {
        return Err(Error::Invalid("an open transaction"));
    }
    let active = fs.volume();
    let result = all(fs);
    fs.set_volume(active)?;
    result
}

fn all<D: BlockDev>(fs: &mut Fs<D>) -> Result<Vec<String>, Error> {
    let mut lines = Vec::new();
    let taken = space(fs);
    if taken > 0 {
        lines.push(format!(
            "{taken} blocks something reaches were free or pending: taken back"
        ));
        fs.commit()?;
    }
    if let Some(line) = volume_table(fs)? {
        lines.push(line);
        fs.commit()?;
    }
    for (id, name) in fs.volumes() {
        fs.set_volume(id)?;
        let mut fixes = history(fs)?;
        fixes.extend(repair(fs)?);
        lines.extend(fixes.into_iter().map(|fix| format!("{name}: {fix}")));
    }
    Ok(lines)
}

/// Mounts `dev` for `check --repair`: as [`Fs::mount`] does, or, when that
/// fails, with the allocator rebuilt (rule 0) under the newest commit whose
/// volume table reads. Every block that a commit on the rings still reaches,
/// as far as it reads, is in use, and the rest of the data area is free; the
/// rebuilt allocator is committed at once, above every commit on the rings, so
/// the disk mounts again even if the repair stops there. Returns the line
/// saying so.
pub fn mount_to_repair<D: BlockDev>(mut dev: D) -> Result<(Fs<D>, Vec<String>), Error> {
    let faults = Faults::default();
    let error = match Fs::newest(&mut dev) {
        Ok((sb, rules)) => match Fs::load(&mut dev, &sb, faults) {
            Ok(loaded) => {
                let mut fs = Fs::assemble(dev, &sb, rules, loaded, faults);
                fs.read_ring_history(&sb)?;
                return Ok((fs, Vec::new()));
            }
            Err(e) => e,
        },
        Err(e) => e,
    };
    let (supers, rules) = Fs::with_tables(&mut dev)?;
    if !rules.repairable {
        return Err(Error::Unsupported(
            "an unknown compat feature: repair refuses",
        ));
    }
    let area = format::data_area(dev.info().blocks);
    let mut runs: Vec<Run> = Vec::new();
    let mut seen = BTreeSet::new();
    let mut chosen = None;
    for sb in &supers {
        let chain = Allocator::chain_blocks(&mut dev, sb.csum_kind, &sb.alloc);
        runs.extend(chain.iter().map(run_of));
        let Ok(loaded) = Fs::load_tables(&mut dev, sb, Allocator::new(area), faults) else {
            continue;
        };
        reached(
            &mut Fs::assemble(&mut dev, sb, rules, loaded, faults),
            &mut runs,
            &mut seen,
        );
        chosen = chosen.or(Some(*sb));
    }
    let sb = chosen.ok_or(error)?;
    let loaded = Fs::load_tables(&mut dev, &sb, Allocator::new(area), faults)?;
    let mut fs = Fs::assemble(dev, &sb, rules, loaded, faults);
    if !fs.writable() {
        return Err(Error::ReadOnly);
    }
    // Its commit goes above every slot, so no later mount sees the newer ones
    // it passed over: the count and the mark go up now, and that commit keeps
    // them.
    fs.read_ring_history(&sb)?;
    let used = fs.io.alloc.claim(&runs);
    // Above every commit on the rings, so a mount takes this one.
    let newest = format::read_rings(&mut fs.io.dev)?
        .first()
        .map_or(sb.generation, |s| s.generation);
    fs.io.txn = fs.io.txn.max(newest + 1);
    fs.commit()?;
    let line = format!(
        "the disk does not mount ({error:?}): generation {} mounted, the newest whose volume table reads, its allocator rebuilt from what {} commits reach, {used} blocks in use",
        sb.generation,
        supers.len()
    );
    Ok((fs, alloc::vec![line]))
}

/// The volume table written again whole if it does not check; the line saying
/// so. One whose entries do not read is left as it is.
fn volume_table<D: BlockDev>(fs: &mut Fs<D>) -> Result<Option<String>, Error> {
    let Some(root) = fs.volumes_root().filter(|r| !r.is_null()) else {
        return Ok(None);
    };
    let why = match root.birth > fs.committed {
        true => Some(String::from("its root is newer than its commit")),
        false => summarise(&mut fs.io, &root, Leaves::Entries, &mut Cache::default()).err(),
    };
    let Some(why) = why else {
        return Ok(None);
    };
    let mut items: Vec<(Key, Vec<u8>)> = Vec::new();
    let from = Key::new(0, 0, 0);
    let mut keep = |k: &Key, v: &[u8]| {
        items.push((*k, v.to_vec()));
        true
    };
    if fs
        .volumes
        .scan(&from, &mut Meta(&mut fs.io), &mut keep)
        .is_err()
    {
        return Ok(None);
    }
    let mut table = Tree::default();
    for (key, raw) in items {
        table.insert(key, raw, &mut Meta(&mut fs.io))?;
    }
    fs.volumes = table;
    Ok(Some(format!(
        "the volume table does not check ({why}): written again from the entries that read"
    )))
}

/// Rule 0. Returns the blocks taken back.
fn space<D: BlockDev>(fs: &mut Fs<D>) -> u64 {
    let mut runs: Vec<Run> = Vec::new();
    reached(fs, &mut runs, &mut BTreeSet::new());
    fs.io.alloc.claim(&runs)
}

/// Adds to `runs` every run `fs` reaches, as far as it reads: the allocator's
/// chain, the volume table, and each volume's live tree and snapshots with
/// their records.
fn reached<D: BlockDev>(fs: &mut Fs<D>, runs: &mut Vec<Run>, seen: &mut BTreeSet<(u64, Csum)>) {
    runs.extend(fs.io.alloc.chain().iter().map(run_of));
    if let Some(root) = fs.volumes_root() {
        reach(&mut fs.io, &root, false, runs, seen);
    }
    for (id, _) in fs.volumes() {
        let mut roots: Vec<BlockPtr> = fs.live_root_of(id).into_iter().collect();
        if let Some((_, snaps)) = fs.volume_state(id) {
            roots.extend(snaps.values().map(|s| s.root));
        }
        for root in roots {
            reach(&mut fs.io, &root, true, runs, seen);
        }
    }
}

/// Every run the tree `ptr` names reaches, as far as its nodes read: its nodes
/// and, in a tree of `values`, their records. Each pointer is followed once, so
/// a hostile tree that names a node twice, or itself, ends.
pub(crate) fn reach<D: BlockDev>(
    io: &mut Io<D>,
    ptr: &BlockPtr,
    values: bool,
    runs: &mut Vec<Run>,
    seen: &mut BTreeSet<(u64, Csum)>,
) {
    if ptr.is_null() || !seen.insert((ptr.addr, ptr.csum)) {
        return;
    }
    runs.push(run_of(ptr));
    match io.load_node(ptr) {
        Err(_) => {}
        Ok(Node::Leaf(items)) if values => {
            let records = items.iter().filter_map(|(_, raw)| record_of(raw));
            runs.extend(records.map(|(record, _)| run_of(&record)));
        }
        Ok(Node::Leaf(_)) => {}
        Ok(Node::Branch(_, children)) => {
            for (_, child) in children {
                if let Child::Clean(child) = child {
                    reach(io, &child, values, runs, seen);
                }
            }
        }
    }
}

/// Rule 7, on the active volume.
fn history<D: BlockDev>(fs: &mut Fs<D>) -> Result<Vec<String>, Error> {
    let mut fixes = Vec::new();
    let mut cache = Cache::default();
    let (next_oid, committed) = (fs.next_oid(), fs.committed);
    let others = Others::before(fs, fs.volume());
    let snaps: Vec<(u64, Snap)> = fs.snapshots().iter().map(|(id, s)| (*id, *s)).collect();
    let mut bad = BTreeSet::new();
    let mut read: Vec<(u64, Vec<Held>)> = Vec::new();
    for (sid, snap) in &snaps {
        let root = snap.root;
        let runs = match root.birth > snap.generation {
            true => Err(String::from("its root is newer than it")),
            false => check_tree(fs, &root, snap.next_oid, snap.generation, &mut cache)
                .and_then(|_| tree_runs(&mut fs.io, &root, &mut cache)),
        };
        let runs = runs.and_then(|runs| match others.clash(&runs) {
            Some(why) => Err(why),
            None => Ok(runs),
        });
        match runs {
            Ok(runs) => read.push((*sid, runs)),
            Err(why) => {
                fixes.push(format!("snapshot {sid} does not check ({why}): dropped"));
                bad.insert(*sid);
            }
        }
    }
    // The births the volume's trees agree on, the live tree's word too.
    let root = fs.live_root().unwrap_or(BlockPtr::NULL);
    let live = live_runs(fs, &root, &others, &mut cache).ok();
    let lists: Vec<&[Held]> = read.iter().map(|(_, runs)| &runs[..]).collect();
    let births = chosen(&lists, live.as_deref());
    for (sid, runs) in &read {
        if let Some(why) = births.disagree(runs) {
            let why = format!("{why}, against its volume's other trees");
            fixes.push(format!("snapshot {sid} does not check ({why}): dropped"));
            bad.insert(*sid);
        }
    }
    let mut kept = fs.snapshots().clone();
    kept.retain(|id, _| !bad.contains(id));
    for (txn, parts) in fs.undo_raw()? {
        let numbers: Vec<u64> = parts.iter().map(|(part, _)| *part).collect();
        let whole = numbers
            .iter()
            .enumerate()
            .all(|(i, &part)| part == i as u64);
        let values: Vec<Vec<u8>> = parts.into_iter().map(|(_, value)| value).collect();
        let holds = whole
            && decode_undo(txn, &values).is_ok_and(|u| undo_holds(&u, &kept, committed, next_oid));
        if !holds {
            fs.drop_undo(txn, &numbers)?;
            fixes.push(format!("the undo record of {txn} does not hold: dropped"));
        }
    }
    for sid in bad {
        fs.drop_snapshot(sid)?;
    }
    if !fixes.is_empty() {
        fs.commit()?;
    }
    Ok(fixes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::check;
    use crate::fs::HOME;
    use crate::items::{K_DATA, ROOT};
    use crate::ns_check::check_namespace;
    use crate::tree::{Key, Tree};
    use crate::vol::{encode_snapshot, encode_undo, snap_key, undo_key};
    use crate::{BLOCK, MemDisk};
    use alloc::rc::Rc;
    use alloc::vec;

    /// Sixty actions in `home`, each a new file: sixty undo snapshots and UNDO
    /// records, and a live tree over two levels.
    fn populated() -> Fs<MemDisk> {
        let mut fs = Fs::mkfs(MemDisk::new(4096), [3; 16], "repair").unwrap();
        fs.set_volume(HOME).unwrap();
        for i in 0..60u64 {
            fs.begin(i + 1).unwrap();
            let f = fs.create(ROOT, &format!("file {i}")).unwrap();
            fs.write_file(f, &vec![i as u8; 300 + i as usize * 50])
                .unwrap();
            fs.commit().unwrap();
        }
        fs
    }

    fn checks(fs: &mut Fs<MemDisk>) -> Result<(), String> {
        let mut cache = Cache::default();
        check(fs, &mut cache)?;
        check_namespace(fs, &mut cache).map(|_| ())
    }

    fn remount(fs: Fs<MemDisk>) -> Fs<MemDisk> {
        let mut fs = Fs::mount(fs.into_dev()).unwrap();
        fs.set_volume(HOME).unwrap();
        fs
    }

    /// Repairs `fs`, which must not check; after, it must, and a second repair
    /// finds nothing.
    fn repaired(fs: Fs<MemDisk>) -> (Fs<MemDisk>, Vec<String>) {
        let mut fs = remount(fs);
        assert!(checks(&mut fs).is_err(), "the damage went unnoticed");
        let lines = repair_fs(&mut fs).unwrap();
        let mut fs = remount(fs);
        checks(&mut fs).unwrap_or_else(|e| panic!("{e} after {lines:#?}"));
        assert_eq!(repair_fs(&mut fs).unwrap(), Vec::<String>::new());
        (fs, lines)
    }

    #[test]
    fn a_sound_filesystem_is_left_alone() {
        let mut fs = remount(populated());
        assert_eq!(repair_fs(&mut fs).unwrap(), Vec::<String>::new());
    }

    #[test]
    fn blocks_a_tree_reaches_but_the_allocator_holds_unused_are_taken_back() {
        let mut fs = populated();
        let root = fs.live_root().unwrap();
        let txn = fs.io.txn;
        fs.io.alloc.free_later(txn, run_of(&root));
        fs.commit().unwrap();
        let (_, lines) = repaired(fs);
        assert_eq!(
            lines,
            ["1 blocks something reaches were free or pending: taken back"]
        );
    }

    #[test]
    fn an_allocator_that_does_not_read_is_rebuilt_from_what_the_commits_reach() {
        let fs = populated();
        let chain = fs.io.alloc.chain().to_vec();
        let mut dev = fs.into_dev();
        // A delta in the middle of the chain: no commit's allocator reads.
        dev.put(chain[chain.len() / 2].addr, Rc::new([0x33; BLOCK]));
        assert!(Fs::mount(dev.clone()).is_err());
        let (mut fs, lines) = mount_to_repair(dev).unwrap();
        assert_eq!(lines.len(), 1, "{lines:#?}");
        assert!(
            lines[0].starts_with("the disk does not mount"),
            "{lines:#?}"
        );
        assert_eq!(repair_fs(&mut fs).unwrap(), Vec::<String>::new());
        let mut fs = remount(fs);
        checks(&mut fs).unwrap();
        // It writes again without touching what the trees hold.
        let f = fs.create(ROOT, "after").unwrap();
        fs.write_file(f, &vec![9; 20_000]).unwrap();
        fs.commit().unwrap();
        checks(&mut remount(fs)).unwrap();
    }

    #[test]
    fn a_snapshot_that_does_not_check_is_dropped_with_its_undo_record() {
        let mut fs = populated();
        let undo = fs.undo_records().unwrap()[0].clone();
        let root = fs.snapshots()[&undo.snapshot].root;
        fs.io.dev.put(root.addr, Rc::new([0x5A; BLOCK]));
        let (mut fs, lines) = repaired(fs);
        assert_eq!(lines.len(), 2, "{lines:#?}");
        let dropped = format!("home: snapshot {} does not check", undo.snapshot);
        assert!(lines[0].starts_with(&dropped), "{lines:#?}");
        assert_eq!(
            lines[1],
            format!(
                "home: the undo record of {} does not hold: dropped",
                undo.txn
            )
        );
        assert!(!fs.snapshots().contains_key(&undo.snapshot));
        assert_eq!(fs.undo_record(undo.txn).unwrap(), None);
        assert_eq!(fs.undo_records().unwrap().len(), 59);
    }

    #[test]
    fn an_undo_record_that_does_not_decode_is_dropped() {
        let mut fs = populated();
        let txn = fs.undo_records().unwrap()[10].txn;
        fs.volumes
            .insert(
                undo_key(HOME, txn, 0),
                vec![0xEE; 40],
                &mut Meta(&mut fs.io),
            )
            .unwrap();
        fs.commit().unwrap();
        let (mut fs, lines) = repaired(fs);
        let want = format!("home: the undo record of {txn} does not hold: dropped");
        assert_eq!(lines, [want]);
        assert_eq!(fs.undo_records().unwrap().len(), 59);
    }

    #[test]
    fn an_undo_record_naming_an_object_past_the_counter_is_dropped() {
        let mut fs = populated();
        let mut undo = fs.undo_records().unwrap()[5].clone();
        undo.objects.push(fs.next_oid() + 10);
        for (part, value) in encode_undo(&undo).unwrap().into_iter().enumerate() {
            let key = undo_key(HOME, undo.txn, part as u64);
            fs.volumes
                .insert(key, value, &mut Meta(&mut fs.io))
                .unwrap();
        }
        fs.commit().unwrap();
        let (fs, lines) = repaired(fs);
        let want = format!(
            "home: the undo record of {} does not hold: dropped",
            undo.txn
        );
        assert_eq!(lines, [want]);
        // Its snapshot stays, for retention to drop.
        assert!(fs.snapshots().contains_key(&undo.snapshot));
    }

    #[test]
    fn a_live_tree_whose_nodes_verify_but_do_not_hold_together_is_rebuilt() {
        let mut fs = populated();
        let digest = |fs: &mut Fs<MemDisk>| {
            let ns = check_namespace(fs, &mut Cache::default()).unwrap();
            ns.volumes[&HOME].live.digest
        };
        let before = digest(&mut fs);
        // The first leaf split in two: one item, under a quarter full and not
        // the last, then the rest.
        let root = fs.live_root().unwrap();
        let Node::Branch(level, mut children) = fs.io.load_node(&root).unwrap() else {
            panic!("a live tree of one leaf");
        };
        let Child::Clean(first) = children[0].1 else {
            unreachable!("a node read from disk is clean");
        };
        let Node::Leaf(mut items) = fs.io.load_node(&first).unwrap() else {
            panic!("a live tree over three levels");
        };
        let rest = items.split_off(1);
        let rest_key = rest[0].0;
        let a = fs.io.store_node(&Node::Leaf(items).encode(), 0).unwrap();
        let b = fs.io.store_node(&Node::Leaf(rest).encode(), 0).unwrap();
        children[0].1 = Child::Clean(a);
        children.insert(1, (rest_key, Child::Clean(b)));
        let root = fs
            .io
            .store_node(&Node::Branch(level, children).encode(), level)
            .unwrap();
        let vol = fs.vol_mut();
        vol.live = Tree::open(root);
        vol.live_changed = true;
        fs.commit().unwrap();
        let (mut fs, lines) = repaired(fs);
        assert_eq!(lines.len(), 1, "{lines:#?}");
        assert!(lines[0].starts_with("home: the live tree does not check"));
        assert!(lines[0].ends_with("rebuilt from its items"));
        assert_eq!(digest(&mut fs), before);
    }

    /// The object id `name` names in the root.
    fn ino(fs: &mut Fs<MemDisk>, name: &str) -> u64 {
        fs.lookup(ROOT, name).unwrap().unwrap().ino
    }

    /// The first block of the record `ino`'s data item at 0 names.
    fn record_at_0(fs: &mut Fs<MemDisk>, ino: u64) -> u64 {
        let raw = fs.get_raw(&Key::new(ino, K_DATA, 0)).unwrap().unwrap();
        record_of(&raw).unwrap().0.addr
    }

    /// `populated()`, with file 58's data item naming file 59's record, as an
    /// allocator used twice can leave; the two files' object ids, and what
    /// file 59 reads.
    fn sharing() -> (Fs<MemDisk>, u64, u64, Vec<u8>) {
        let mut fs = populated();
        // Over what an item holds inline: both are records.
        let (a, b) = (ino(&mut fs, "file 58"), ino(&mut fs, "file 59"));
        let raw = fs.get_raw(&Key::new(b, K_DATA, 0)).unwrap().unwrap();
        let bytes = fs.read_file(b).unwrap();
        fs.set(Key::new(a, K_DATA, 0), raw).unwrap();
        fs.commit().unwrap();
        assert_eq!(record_at_0(&mut fs, a), record_at_0(&mut fs, b));
        (fs, a, b, bytes)
    }

    /// Two files whose data items name one record (bug hunt 5, H5-14): the
    /// rebuilt tree gives the second a copy in a record of its own, so each
    /// block is named once, both read what they read before, and a second
    /// repair finds nothing.
    #[test]
    fn two_items_naming_one_record_each_get_their_own() {
        let (fs, a, b, bytes) = sharing();
        let (mut fs, lines) = repaired(fs);
        let copied = format!("home: file {b}: data at 0 given a record of its own");
        assert!(lines.contains(&copied), "{lines:#?}");
        assert_ne!(record_at_0(&mut fs, a), record_at_0(&mut fs, b));
        assert_eq!(fs.read_file(a).unwrap(), bytes);
        assert_eq!(fs.read_file(b).unwrap(), bytes);
    }

    /// The same on a disk filled to its reserve (bug hunt 5, H5-14): a copy
    /// may not take what the rebuild and its commit need, so the second item
    /// is dropped instead, and the repair still commits.
    #[test]
    fn an_item_sharing_a_record_is_dropped_when_a_copy_would_take_the_reserve() {
        let (mut fs, a, b, bytes) = sharing();
        // Blocks held by nothing, down to the reserve: the GC's. A commit
        // gives back what the one before it freed, so fill until one does not.
        fs.freeing(|fs| {
            loop {
                while fs.io.alloc.free_blocks() > fs.io.alloc.reserve() {
                    fs.io.alloc.alloc(0).unwrap();
                }
                fs.commit().unwrap();
                if fs.io.alloc.free_blocks() <= fs.io.alloc.reserve() {
                    break;
                }
            }
        });
        let (mut fs, lines) = repaired(fs);
        let what = "data in a record another item names (no room for a copy)";
        let dropped = format!("home: file {b}: dropped {what} at 0");
        assert!(lines.contains(&dropped), "{lines:#?}");
        assert!(fs.get_raw(&Key::new(b, K_DATA, 0)).unwrap().is_none());
        assert_eq!(fs.read_file(a).unwrap(), bytes);
    }

    /// A snapshot whose root names a node at the last address there is (bug
    /// hunt 5, H5-15): check refuses it, and repair drops it without working
    /// out where that node's run would end.
    #[test]
    fn a_snapshot_rooted_past_the_disk_is_dropped() {
        let mut fs = populated();
        let root = BlockPtr {
            addr: u64::MAX,
            birth: 1,
            blocks: 1,
            kind: format::KIND_NODE,
            level: 0,
            flags: 0,
            csum: [0; 32],
        };
        let snap = Snap::named(root, fs.committed, fs.next_oid());
        let key = snap_key(HOME, 1_000);
        fs.volumes
            .insert(key, encode_snapshot(&snap), &mut Meta(&mut fs.io))
            .unwrap();
        fs.commit().unwrap();
        let (fs, lines) = repaired(fs);
        assert_eq!(lines.len(), 1, "{lines:#?}");
        let dropped = "home: snapshot 1000 does not check";
        assert!(lines[0].starts_with(dropped), "{lines:#?}");
        assert!(!fs.snapshots().contains_key(&1_000));
    }
}
