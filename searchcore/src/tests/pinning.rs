//! The embedder's pin, hash and room (`pinning`), driven with a fake OS: a file
//! that goes, changes or fails mid-hash, a refused reservation, a failed check at
//! the map, and a restart from the pin on disk.

use crate::pinning::{Pinning, STEP, Source, WAIT_NS};
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};
use semindex::pinfile::Version;
use sha2::{Digest as _, Sha256};

const READ_NS: u64 = 20 * 1_000_000;

#[derive(Default)]
struct State {
    file: Option<(Version, Vec<u8>)>,
    open: bool,
    now: u64,
    pin: Vec<u8>,
    reserve_ok: bool,
    reserves: u32,
    live: Rc<Cell<i32>>,
    read_fails: bool,
    stat_fails: bool,
    reads: u32,
}

struct Region(Rc<Cell<i32>>);

impl Drop for Region {
    fn drop(&mut self) {
        self.0.set(self.0.get() - 1);
    }
}

#[derive(Clone)]
struct Fake(Rc<RefCell<State>>);

impl Source for Fake {
    type Region = Region;

    fn now_ns(&self) -> u64 {
        self.0.borrow().now
    }

    fn stat(&mut self) -> Result<Option<Version>, String> {
        if self.0.borrow().stat_fails {
            return Err(String::from("Busy"));
        }
        Ok(self.0.borrow().file.as_ref().map(|(v, _)| *v))
    }

    fn open(&mut self) -> Result<Version, String> {
        let mut s = self.0.borrow_mut();
        let version = s.file.as_ref().map(|(v, _)| *v).ok_or("gone")?;
        s.open = true;
        Ok(version)
    }

    fn read(&mut self, at: u64, buf: &mut [u8]) -> Result<usize, String> {
        let mut s = self.0.borrow_mut();
        s.now += READ_NS;
        s.reads += 1;
        if s.read_fails {
            return Err(String::from("disk error"));
        }
        let bytes = &s.file.as_ref().ok_or("gone")?.1;
        let from = (at as usize).min(bytes.len());
        let n = buf.len().min(bytes.len() - from);
        buf[..n].copy_from_slice(&bytes[from..from + n]);
        Ok(n)
    }

    fn stat_open(&mut self) -> Result<Version, String> {
        self.0
            .borrow()
            .file
            .as_ref()
            .map(|(v, _)| *v)
            .ok_or("gone".into())
    }

    fn close(&mut self) {
        self.0.borrow_mut().open = false;
    }

    fn reserve(&mut self, _: u64) -> Result<Region, String> {
        let mut s = self.0.borrow_mut();
        s.reserves += 1;
        if !s.reserve_ok {
            return Err(String::from("no room"));
        }
        s.live.set(s.live.get() + 1);
        Ok(Region(s.live.clone()))
    }

    fn read_pin(&mut self) -> Vec<u8> {
        self.0.borrow().pin.clone()
    }

    fn write_pin(&mut self, text: &[u8]) -> Result<(), String> {
        self.0.borrow_mut().pin = text.to_vec();
        Ok(())
    }

    fn say(&mut self, _: &str) {}
}

const SIZE: usize = 16 * STEP;

fn bytes() -> Vec<u8> {
    (0..SIZE).map(|n| (n % 251) as u8).collect()
}

fn sha(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

fn version(changed: u64) -> Version {
    Version {
        object: 5,
        changed,
        mtime: 1_000 + changed,
        size: SIZE as u64,
    }
}

fn setup() -> (Rc<RefCell<State>>, Pinning<Fake>) {
    let state = Rc::new(RefCell::new(State {
        file: Some((version(1), bytes())),
        reserve_ok: true,
        ..State::default()
    }));
    let pinning = Pinning::new(Fake(state.clone()), sha(&bytes()));
    (state, pinning)
}

/// Calls `usable` until its hash is done.
fn finish(pinning: &mut Pinning<Fake>, v: Version, embeds: bool) -> (Option<bool>, u32) {
    for turn in 1.. {
        let answer = pinning.usable(v, embeds);
        if answer.is_some() {
            return (answer, turn);
        }
        assert!(turn < 100, "the hash never ended");
    }
    unreachable!()
}

#[test]
fn the_hash_goes_a_slice_a_call_and_the_pin_is_kept_for_a_restart() {
    let (state, mut pinning) = setup();
    let (answer, turns) = finish(&mut pinning, version(1), false);
    assert_eq!(answer, Some(true));
    assert!(
        turns > 3,
        "{turns} calls for 16 reads of 20 ms against a 50 ms slice"
    );
    assert!(!state.borrow().pin.is_empty());
    // A start with the file as it was: pinned at once, no read, no hash.
    let reads = state.borrow().reads;
    let mut again = Pinning::new(Fake(state.clone()), sha(&bytes()));
    assert_eq!(again.pinned_now(), Some(version(1)));
    assert_eq!(again.usable(version(1), true), Some(true));
    assert_eq!(state.borrow().reads, reads);
    // The file written to since (any field) is hashed again, not trusted.
    state.borrow_mut().file.as_mut().unwrap().0 = version(2);
    let mut later = Pinning::new(Fake(state.clone()), sha(&bytes()));
    assert_eq!(later.pinned_now(), None);
}

#[test]
fn a_version_admission_has_no_room_for_is_never_hashed() {
    let (state, mut pinning) = setup();
    state.borrow_mut().reserve_ok = false;
    assert_eq!(pinning.usable(version(1), false), Some(false));
    assert_eq!(state.borrow().reads, 0, "hashed before admission said");
    // Not asked again within the wait; asked again after it.
    assert_eq!(pinning.usable(version(1), false), Some(false));
    assert_eq!(state.borrow().reserves, 1);
    state.borrow_mut().now += WAIT_NS;
    state.borrow_mut().reserve_ok = true;
    assert_eq!(finish(&mut pinning, version(1), false).0, Some(true));
    assert_eq!(state.borrow().reserves, 2);
}

#[test]
fn a_file_removed_mid_hash_ends_the_hash_and_gives_the_room_back() {
    let (state, mut pinning) = setup();
    assert_eq!(pinning.usable(version(1), false), None);
    assert!(pinning.hashing());
    assert_eq!(state.borrow().live.get(), 1);
    state.borrow_mut().file = None;
    // What the service's loop does each look: the file is not there.
    assert_eq!(pinning.present(), Ok(None));
    assert!(
        !pinning.hashing(),
        "the loop would skip every walk from here"
    );
    assert!(!state.borrow().open, "the handle is closed");
    assert_eq!(state.borrow().live.get(), 0, "the room is given back");
}

#[test]
fn a_file_replaced_or_written_mid_hash_is_not_the_version_hashed() {
    let (state, mut pinning) = setup();
    assert_eq!(pinning.usable(version(1), false), None);
    // Replaced: another version at the path.
    state.borrow_mut().file.as_mut().unwrap().0 = version(2);
    assert_eq!(pinning.present(), Ok(Some(version(2))));
    assert!(!pinning.hashing());
    // Written in place after the last read: the handle's own stat says so at
    // the end, and the answer is no hash, not a pin.
    let (state, mut pinning) = setup();
    for _ in 0..40 {
        if pinning.usable(version(1), false).is_some() {
            break;
        }
        if state.borrow().reads == 15 {
            state.borrow_mut().file.as_mut().unwrap().0 = version(2);
        }
    }
    assert_eq!(pinning.usable(version(1), false), Some(false));
    assert_eq!(pinning.pinned_now(), None);
}

#[test]
fn a_hash_that_fails_gives_the_room_back_and_waits() {
    let (state, mut pinning) = setup();
    assert_eq!(pinning.usable(version(1), false), None);
    state.borrow_mut().read_fails = true;
    state.borrow_mut().now += 1_000_000_000;
    assert_eq!(finish(&mut pinning, version(1), false).0, Some(false));
    assert_eq!(state.borrow().live.get(), 0, "the 639 MB room is not held");
    let reads = state.borrow().reads;
    assert_eq!(pinning.usable(version(1), false), Some(false));
    assert_eq!(
        state.borrow().reads,
        reads,
        "not read again within the wait"
    );
}

#[test]
fn a_pinned_file_that_fails_its_check_at_the_map_is_no_longer_the_pin() {
    let (state, mut pinning) = setup();
    assert_eq!(finish(&mut pinning, version(1), false).0, Some(true));
    assert!(!state.borrow().pin.is_empty());
    pinning.refused(version(1));
    assert!(
        state.borrow().pin.is_empty(),
        "a restart would begin from it"
    );
    assert_eq!(state.borrow().live.get(), 0);
    assert_eq!(pinning.pinned_now(), None);
    // It waits before it is hashed again, and a restart is keyword only.
    assert_eq!(pinning.usable(version(1), true), Some(false));
    let again = Pinning::new(Fake(state.clone()), sha(&bytes()));
    assert!(!again.hashing());
    let mut again = again;
    assert_eq!(again.pinned_now(), None);
}

#[test]
fn no_room_is_asked_while_the_model_is_mapped() {
    let (state, mut pinning) = setup();
    assert_eq!(finish(&mut pinning, version(1), false).0, Some(true));
    let region = pinning
        .take_room(version(1))
        .expect("room kept for the load");
    pinning.mapped.set(true);
    let reserves = state.borrow().reserves;
    for _ in 0..3 {
        assert!(pinning.room());
    }
    assert_eq!(
        state.borrow().reserves,
        reserves,
        "a second region was reserved"
    );
    drop(region);
    assert_eq!(state.borrow().live.get(), 0);
}

#[test]
fn an_fs_error_mid_hash_ends_the_hash_and_waits() {
    let (state, mut pinning) = setup();
    assert_eq!(pinning.usable(version(1), false), None);
    assert!(pinning.hashing());
    state.borrow_mut().stat_fails = true;
    assert!(pinning.present().is_err());
    assert!(!pinning.hashing(), "the loop would spin without walking");
    assert!(!state.borrow().open);
    assert_eq!(state.borrow().live.get(), 0);
    state.borrow_mut().stat_fails = false;
    // It waits before it is begun again.
    assert_eq!(pinning.usable(version(1), false), Some(false));
}

#[test]
fn a_hash_begun_for_another_version_is_not_carried_on() {
    let (state, mut pinning) = setup();
    assert_eq!(pinning.usable(version(1), false), None);
    state.borrow_mut().file.as_mut().unwrap().0 = version(2);
    // `usable` is asked of the new version without `present` between.
    let answer = pinning.usable(version(2), false);
    assert_ne!(answer, Some(true), "the old hash was carried on");
    assert!(state.borrow().reads < 40);
}
