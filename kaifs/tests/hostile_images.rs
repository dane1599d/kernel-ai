//! Hostile whole images (kaifs hardening; disks become untrusted input in P7).
//! A block the newest commit reaches (a node, an allocator block or a record)
//! is changed and then signed again: the checksum in its pointer, and in every
//! parent's up to the superblock, is rewritten, so the change reaches the
//! parsers behind the checksums. Every reader must answer or refuse, never
//! panic, and read a number of nodes bounded by the disk's size: a hostile tree
//! that names one node under every entry, at every level, would otherwise cost
//! a number of reads that grows with its depth as a power.

#[path = "../../testkit/hostile.rs"]
mod hostile;
#[path = "hostile/map.rs"]
mod map;

use hostile::XorShift;
use kaifs::check::{Cache, Leaves, check, summarise};
use kaifs::format::{BlockPtr, KIND_NODE, PTR_BYTES};
use kaifs::fs::{HOME, SYSTEM};
use kaifs::items::K_INODE;
use kaifs::ns_check::check_namespace;
use kaifs::repair::repair;
use kaifs::repair_fs::{mount_to_repair, repair_fs};
use kaifs::tree::{Child, KEY_BYTES, Key, Node};
use kaifs::vol::SnapKind;
use kaifs::{BLOCK, Block, CsumKind, FileType, Fs, MemDisk, ROOT};
use map::{Holder, Map, What, block};
use std::collections::BTreeSet;
use std::rc::Rc;

const BLOCKS: u64 = 2048;

/// A disk with history in two volumes: folders, inline and record data,
/// attributes, actions with their undo snapshots, the trash, and a named
/// snapshot.
fn sample() -> MemDisk {
    let mut fs = Fs::mkfs(MemDisk::new(BLOCKS), [9; 16], "hostile").unwrap();
    for n in 0..24u64 {
        fs.begin(n + 1).unwrap();
        fs.set_volume([HOME, SYSTEM][n as usize % 2]).unwrap();
        let dir = match fs.lookup(ROOT, "d").unwrap() {
            Some(e) => e.ino,
            None => fs.mkdir(ROOT, "d").unwrap(),
        };
        let f = fs.create(dir, &format!("f{n}")).unwrap();
        fs.write_file(f, &vec![n as u8 + 1; 100 + (n as usize * 911) % 6000])
            .unwrap();
        if n % 5 == 0 {
            fs.set_xattr(f, "user.n", &[n as u8; 12]).unwrap();
        }
        if n % 7 == 6 {
            fs.trash(dir, &format!("f{}", n - 2)).unwrap();
        }
        fs.commit().unwrap();
    }
    fs.set_volume(HOME).unwrap();
    fs.snapshot_as(SnapKind::Named, 0, 0).unwrap();
    fs.commit().unwrap();
    fs.into_dev()
}

/// Every reader on `disk`, whatever it holds; returns the nodes read.
fn battery(disk: MemDisk) -> u64 {
    let Ok(mut fs) = Fs::mount(disk) else {
        return 0;
    };
    let mut cache = Cache::default();
    let _ = check(&mut fs, &mut cache);
    let _ = check_namespace(&mut fs, &mut cache);
    for (id, _) in fs.volumes() {
        if fs.set_volume(id).is_err() {
            continue;
        }
        let mut stack = vec![ROOT];
        let mut seen = BTreeSet::new();
        while let Some(dir) = stack.pop() {
            if !seen.insert(dir) || seen.len() > 500 {
                continue;
            }
            let _ = fs.xattrs(dir);
            let _ = fs.path(None, dir);
            let Ok(names) = fs.list(dir, None, 200) else {
                continue;
            };
            for listed in names {
                let ino = listed.entry.ino;
                match fs.stat(ino).map(|i| i.kind) {
                    Ok(FileType::Dir) => stack.push(ino),
                    Ok(FileType::File) => {
                        let _ = fs.read_at(ino, 0, 1 << 16);
                        let _ = fs.history(ino);
                    }
                    Err(_) => {}
                }
            }
        }
        let _ = fs.undo_records();
        let _ = fs.trash_list();
        let _ = fs.changes(0);
    }
    // A writer on it, and repair, must refuse or go on too.
    if fs.set_volume(HOME).is_ok() {
        let _ = fs
            .create(ROOT, "after")
            .and_then(|f| fs.write_file(f, b"later"));
        let _ = fs.commit();
    }
    for (id, _) in fs.volumes() {
        if fs.set_volume(id).is_ok() {
            let _ = repair(&mut fs);
        }
    }
    fs.io.node_reads
}

/// The node at `addr`, changed by one of a hostile disk's moves.
fn changed_node(rng: &mut XorShift, node: Node) -> Node {
    match node {
        Node::Branch(level, mut children) => {
            let n = children.len();
            match rng.below(3) {
                // One child named twice, or under every entry.
                0 => children[rng.below(n)].1 = children[rng.below(n)].1.clone(),
                1 => {
                    let first = children[0].1.clone();
                    children.iter_mut().for_each(|c| c.1 = first.clone());
                }
                _ => children[rng.below(n)].0 = Key::new(rng.next() % 64, 1, rng.next() % 8),
            }
            Node::Branch(level, children)
        }
        Node::Leaf(mut items) => {
            match (rng.below(3), items.len()) {
                (0, _) | (_, 0) => items.clear(),
                (1, n) => items[rng.below(n)].0 = Key::new(rng.next() % 64, 1, rng.next() % 8),
                (_, n) => {
                    let value = &mut items[rng.below(n)].1;
                    let len = value.len();
                    let mut bytes = hostile::mutate(rng, value);
                    bytes.resize(len, 0);
                    *value = bytes;
                }
            }
            Node::Leaf(items)
        }
    }
}

#[test]
fn hostile_signed_images_are_answered_or_refused_in_bounded_work() {
    let base = sample();
    let mut map = Map::of(&mut base.clone());
    let addrs: Vec<u64> = map.blocks.keys().copied().collect();
    assert!(addrs.len() > 40, "{} blocks", addrs.len());
    let budget = 8 * BLOCKS;
    let cases = if cfg!(debug_assertions) { 150 } else { 1_500 };
    let mut rng = XorShift::new(41);
    let mut most = 0;
    for case in 0..cases {
        let mut disk = base.clone();
        let addr = addrs[rng.below(addrs.len())];
        let (_, ptr, what) = map.blocks[&addr];
        let changed: Block = match (what, rng.below(2)) {
            (What::Node, 0) => {
                changed_node(&mut rng, Node::decode(&block(&disk, addr)).unwrap()).encode()
            }
            _ => {
                let at = ptr.addr + rng.below(ptr.blocks as usize) as u64;
                let mut bytes = hostile::mutate(&mut rng, &block(&disk, at));
                bytes.resize(BLOCK, 0);
                disk.put(at, Rc::new(bytes.try_into().unwrap()));
                block(&disk, addr)
            }
        };
        disk.put(addr, Rc::new(changed));
        map.sign(&mut disk, addr);
        let reads = battery(disk);
        assert!(
            reads < budget,
            "case {case}: {reads} nodes read, block {addr} ({what:?})"
        );
        most = most.max(reads);
        map = Map::of(&mut base.clone());
    }
    eprintln!("{cases} hostile images: at most {most} nodes read");
}

/// Nodes written to unused blocks, `levels` branches high, each of whose
/// `fanout` entries names the one node below; the leaf holds `items`.
fn shared_tree(
    disk: &mut MemDisk,
    at: u64,
    levels: u8,
    fanout: u64,
    items: Vec<(Key, Vec<u8>)>,
) -> BlockPtr {
    let sign = |disk: &mut MemDisk, addr: u64, node: &Node| {
        let bytes = node.encode();
        disk.put(addr, Rc::new(bytes));
        BlockPtr {
            addr,
            birth: 1,
            blocks: 1,
            kind: KIND_NODE,
            level: node.level(),
            flags: 0,
            csum: CsumKind::Seahash64.sum(&bytes),
        }
    };
    let mut ptr = sign(disk, at, &Node::Leaf(items));
    for level in 1..=levels {
        let children = (0..fanout)
            .map(|i| {
                let key = match i {
                    0 => Key::MIN,
                    _ => Key::new(u64::MAX - fanout + i, 0, 0),
                };
                (key, Child::Clean(ptr))
            })
            .collect();
        ptr = sign(disk, at + u64::from(level), &Node::Branch(level, children));
    }
    ptr
}

#[test]
fn a_tree_that_names_one_node_under_every_entry_is_refused_at_its_second_visit() {
    let base = sample();
    let map = Map::of(&mut base.clone());
    // Free blocks for the crafted nodes.
    let free = Fs::mount(base.clone()).unwrap().io.alloc.state().free;
    let &(at, _) = free.iter().find(|(_, len)| *len >= 32).unwrap();
    assert!(map.blocks.range(at..at + 32).next().is_none());
    // A volume's live tree, 12 levels of 40 entries over one leaf: 40^12 leaf
    // visits for a scan that trusts it.
    let mut disk = base.clone();
    let mut fs = Fs::mount(base.clone()).unwrap();
    fs.set_volume(HOME).unwrap();
    let live = fs.live_root().unwrap();
    let mut items: Vec<(Key, Vec<u8>)> = Vec::new();
    fs.scan_raw(&Key::MIN, &mut |k, v| {
        items.push((*k, v.to_vec()));
        items.len() < 20
    })
    .unwrap();
    let root = shared_tree(&mut disk, at, 12, 40, items);
    let mut map = map;
    let (holder, ..) = map.blocks[&live.addr];
    map.point(&mut disk, holder, root);
    let mut fs = Fs::mount(disk).unwrap();
    fs.set_volume(HOME).unwrap();
    assert!(fs.stat(ROOT).is_ok(), "a lookup follows one path");
    // A listing stops at the folder's last name, in the first copy; a walk of
    // the whole tree comes to the second copy and stops there.
    assert!(fs.list(ROOT, None, usize::MAX).is_ok());
    assert!(fs.scan_raw(&Key::MIN, &mut |_, _| true).is_err());
    assert!(fs.changes(0).is_err());
    assert!(fs.io.node_reads < 100, "{} nodes read", fs.io.node_reads);
    let mut cache = Cache::default();
    assert!(check(&mut fs, &mut cache).is_err());
    assert!(fs.io.node_reads < 200, "{} nodes read", fs.io.node_reads);
    // And the volume table itself: the mount refuses it.
    let mut disk = base.clone();
    let mut map = Map::of(&mut disk);
    let mut entries: Vec<(Key, Vec<u8>)> = Vec::new();
    let table = map.sb.volumes;
    if let Node::Leaf(items) = Node::decode(&block(&disk, table.addr)).unwrap() {
        entries = items;
    }
    if !entries.is_empty() {
        let root = shared_tree(&mut disk, at + 16, 12, 40, entries);
        map.point(&mut disk, Holder::Volumes, root);
        assert!(Fs::mount(disk).is_err());
    }
}

/// Home with a live tree two levels deep, a named snapshot of it, then one
/// file changed: live nodes from after the snapshot hold pointers to nodes
/// the snapshot shares. Returns the disk and the snapshot's generation.
fn changed_after_a_snapshot() -> (MemDisk, u64) {
    let mut fs = Fs::mkfs(MemDisk::new(BLOCKS), [5; 16], "births").unwrap();
    fs.set_volume(HOME).unwrap();
    let dir = fs.mkdir(ROOT, "d").unwrap();
    for n in 0..200u32 {
        let f = fs.create(dir, &format!("file-{n:03}")).unwrap();
        fs.write_file(f, &[n as u8; 300]).unwrap();
    }
    let big = fs.create(dir, "big").unwrap();
    fs.write_file(big, &[7; 9000]).unwrap();
    fs.commit().unwrap();
    fs.snapshot_as(SnapKind::Named, 0, 0).unwrap();
    let snapshot = fs.commit().unwrap();
    let f = fs.lookup(dir, "file-000").unwrap().unwrap().ino;
    fs.write_file(f, b"changed after the snapshot").unwrap();
    fs.write_file(big, &[8; 9000]).unwrap();
    fs.commit().unwrap();
    (fs.into_dev(), snapshot)
}

fn check_of(disk: MemDisk) -> Result<kaifs::check::Report, String> {
    let mut fs = Fs::mount(disk).unwrap();
    check(&mut fs, &mut Cache::default())
}

/// Repairs `disk`, which `check` refuses, made from `base` by a lie about a
/// birth: after, it checks, home's snapshots read as in `base`, and a write
/// over the shared file commits and checks again.
fn repairs(disk: MemDisk, base: &MemDisk) {
    let snaps = |report: &kaifs::check::Report| {
        let home = &report.volumes[&HOME].snaps;
        home.iter()
            .map(|(id, t)| (*id, t.digest))
            .collect::<Vec<_>>()
    };
    let want = snaps(&check_of(base.clone()).unwrap());
    let (mut fs, _) = mount_to_repair(disk).unwrap();
    let lines = repair_fs(&mut fs).unwrap();
    assert!(!lines.is_empty());
    let mut fs = Fs::mount(fs.into_dev()).unwrap();
    for round in 0..2 {
        let mut cache = Cache::default();
        let report = check(&mut fs, &mut cache)
            .unwrap_or_else(|e| panic!("round {round}: {e} after {lines:#?}"));
        check_namespace(&mut fs, &mut cache).unwrap();
        assert_eq!(snaps(&report), want, "after {lines:#?}");
        fs.set_volume(HOME).unwrap();
        let dir = fs.lookup(ROOT, "d").unwrap().unwrap().ino;
        for name in ["big", "file-001", "file-199"] {
            let f = fs.lookup(dir, name).unwrap().unwrap().ino;
            fs.write_file(f, &[9; 5000]).unwrap();
        }
        fs.commit().unwrap();
    }
}

/// A writer frees a replaced block only when its pointer's birth is after the
/// newest snapshot, so `check` must refuse a pointer from the future: a tree's
/// root born after the tree's generation, a child or a record born after the
/// node that holds it. The kaifs_image fuzz body (P6 G29) found the first: a
/// live root's birth raised past the commit passed `check`, and the next write
/// freed the block a named snapshot still read as its root.
#[test]
fn a_pointer_born_after_its_tree_or_its_holder_is_refused() {
    let (base, snapshot) = changed_after_a_snapshot();
    assert!(check_of(base.clone()).is_ok());
    let map = Map::of(&mut base.clone());
    let live = Fs::mount(base.clone()).unwrap().live_root_of(HOME).unwrap();
    let committed = map.sb.generation;
    let (holder, ptr, _) = map.blocks[&live.addr];
    let mut disk = base.clone();
    map.clone().point(
        &mut disk,
        holder,
        BlockPtr {
            birth: committed + 1,
            ..ptr
        },
    );
    let refused = check_of(disk.clone()).unwrap_err();
    assert!(
        refused.contains("a tree root newer than its tree"),
        "{refused}"
    );
    repairs(disk, &base);
    // Holders written after the snapshot, so the snapshot does not read them.
    let parent = |node: u64| map.blocks[&node].1.birth;
    let after = |h: &Holder| match h {
        Holder::Child { node, .. } | Holder::Record { node, .. } => parent(*node) > snapshot,
        _ => false,
    };
    let child = map
        .blocks
        .values()
        .find(|(h, ..)| after(h) && matches!(h, Holder::Child { .. }));
    let record = map
        .blocks
        .values()
        .find(|(h, ..)| after(h) && matches!(h, Holder::Record { .. }));
    for (want, found) in [("a child newer", child), ("a record newer", record)] {
        let &(holder, ptr, _) = found.expect("the sample has one");
        let (Holder::Child { node, .. } | Holder::Record { node, .. }) = holder else {
            unreachable!()
        };
        let mut disk = base.clone();
        let birth = parent(node) + 1;
        map.clone()
            .point(&mut disk, holder, BlockPtr { birth, ..ptr });
        let refused = check_of(disk.clone()).unwrap_err();
        assert!(refused.contains(want), "{want}: {refused}");
        repairs(disk, &base);
    }
}

/// The same move one level down passes every rule above: a live node written
/// after the snapshot says a child it shares with the snapshot was born when
/// the node was. A write that replaced the child would free it, under the
/// snapshot, so `check` refuses one block reached with two births.
#[test]
fn a_block_two_trees_reach_with_two_births_is_refused() {
    let (base, snapshot) = changed_after_a_snapshot();
    let map = Map::of(&mut base.clone());
    let (holder, ptr, _) = *map
        .blocks
        .values()
        .find(|(h, p, w)| match h {
            Holder::Child { node, .. } => {
                *w == What::Node && p.birth <= snapshot && map.blocks[node].1.birth > snapshot
            }
            _ => false,
        })
        .expect("a live node after the snapshot over a node before it");
    let Holder::Child { node, .. } = holder else {
        unreachable!()
    };
    let mut disk = base.clone();
    let birth = map.blocks[&node].1.birth;
    map.clone()
        .point(&mut disk, holder, BlockPtr { birth, ..ptr });
    let refused = check_of(disk.clone()).unwrap_err();
    assert!(refused.contains("reached with two births"), "{refused}");
    repairs(disk, &base);
}

/// A live node's pointer from after the snapshot over a leaf the snapshot
/// shares, its birth past every transaction: a writer that skipped `check`
/// must not free the leaf on that word. Every file written over, so the leaf
/// (it holds an inode) is replaced, three commits, and the snapshot still
/// reads.
#[test]
fn a_writer_frees_no_block_on_a_birth_past_its_transaction() {
    let (base, snapshot) = changed_after_a_snapshot();
    let map = Map::of(&mut base.clone());
    let mut probe = Fs::mount(base.clone()).unwrap();
    probe.set_volume(HOME).unwrap();
    let dir = probe.lookup(ROOT, "d").unwrap().unwrap().ino;
    let file = probe.lookup(dir, "file-100").unwrap().unwrap().ino;
    let holds_an_inode = |addr: u64| match Node::decode(&block(&base, addr)) {
        Ok(Node::Leaf(items)) => items
            .iter()
            .any(|(k, _)| k.kind == K_INODE && k.oid == file),
        _ => false,
    };
    let (holder, ptr, _) = *map
        .blocks
        .values()
        .find(|(h, p, w)| match h {
            Holder::Child { node, .. } => {
                *w == What::Node
                    && p.birth <= snapshot
                    && map.blocks[node].1.birth > snapshot
                    && holds_an_inode(p.addr)
            }
            _ => false,
        })
        .expect("a live node after the snapshot over a leaf before it");
    let mut disk = base.clone();
    map.clone().point(
        &mut disk,
        holder,
        BlockPtr {
            birth: 1 << 60,
            ..ptr
        },
    );
    let snaps = |report: kaifs::check::Report| report.volumes[&HOME].snaps.clone();
    let want = snaps(check_of(base).unwrap());
    let mut fs = Fs::mount(disk).unwrap();
    fs.set_volume(HOME).unwrap();
    for round in 0..3u8 {
        for n in 0..200u32 {
            let f = fs
                .lookup(dir, &format!("file-{n:03}"))
                .unwrap()
                .unwrap()
                .ino;
            fs.write_file(f, &[round; 300]).unwrap();
        }
        fs.commit().unwrap();
    }
    let report = check(&mut fs, &mut Cache::default()).unwrap();
    assert_eq!(snaps(report), want);
}

/// The memo is keyed by a node's address and checksum, not by its holder's
/// birth: a second pointer to a node summarised already, born before the
/// node's children, is refused all the same.
#[test]
fn the_memo_holds_every_pointer_to_a_node_to_its_own_birth() {
    let (base, _) = changed_after_a_snapshot();
    let mut fs = Fs::mount(base).unwrap();
    let root = fs.live_root_of(HOME).unwrap();
    let mut cache = Cache::default();
    summarise(&mut fs.io, &root, Leaves::Values, &mut cache).unwrap();
    let older = BlockPtr { birth: 1, ..root };
    let refused = summarise(&mut fs.io, &older, Leaves::Values, &mut cache).unwrap_err();
    assert!(refused.contains("a child newer than it"), "{refused}");
}

/// A node's header and pointers have reserved bytes a later minor version may
/// use, so `check` does not call a node that has them set damaged.
#[test]
fn reserved_bytes_in_a_node_still_check() {
    let (mut disk, _) = changed_after_a_snapshot();
    let root = Fs::mount(disk.clone()).unwrap().live_root_of(HOME).unwrap();
    assert!(root.level > 0, "a branch holds pointers");
    let mut changed = block(&disk, root.addr);
    // The header's last byte, and the last of the first child's pointer.
    changed[15] = 1;
    changed[16 + KEY_BYTES + PTR_BYTES - 1] = 1;
    disk.put(root.addr, Rc::new(changed));
    Map::of(&mut disk.clone()).sign(&mut disk, root.addr);
    check_of(disk).unwrap();
}

/// A volume table whose root is newer than its commit: repair writes the
/// table again.
#[test]
fn a_volume_table_newer_than_its_commit_is_written_again() {
    let (base, _) = changed_after_a_snapshot();
    let map = Map::of(&mut base.clone());
    let mut disk = base.clone();
    let ptr = map.sb.volumes;
    let birth = map.sb.generation + 1;
    map.clone()
        .point(&mut disk, Holder::Volumes, BlockPtr { birth, ..ptr });
    let refused = check_of(disk.clone()).unwrap_err();
    assert!(refused.contains("the volume table is newer"), "{refused}");
    repairs(disk, &base);
}
