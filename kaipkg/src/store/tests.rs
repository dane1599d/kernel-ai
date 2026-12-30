use super::*;
use crate::memvol::MemVolume;
use alloc::vec;

/// A volume whose writes to `current` fail, as a full disk's would.
struct Full(MemVolume);

impl Volume for Full {
    fn begin(&mut self, action: u64) -> Result<(), String> {
        self.0.begin(action)
    }
    fn commit(&mut self) -> Result<(), String> {
        self.0.commit()
    }
    fn abort(&mut self) -> Result<(), String> {
        self.0.abort()
    }
    fn read(&mut self, path: &str) -> Result<Option<Vec<u8>>, String> {
        self.0.read(path)
    }
    fn list(&mut self, dir: &str) -> Result<Vec<String>, String> {
        self.0.list(dir)
    }
    fn write(&mut self, path: &str, bytes: &[u8]) -> Result<(), String> {
        match path == CURRENT {
            true => Err("no space".into()),
            false => self.0.write(path, bytes),
        }
    }
    fn append(&mut self, path: &str, bytes: &[u8]) -> Result<(), String> {
        self.0.append(path, bytes)
    }
    fn rename(&mut self, from: &str, to: &str) -> Result<(), String> {
        self.0.rename(from, to)
    }
    fn remove(&mut self, path: &str) -> Result<(), String> {
        self.0.remove(path)
    }
}

struct NoLedger;

impl Ledger for NoLedger {
    fn switched(&mut self, _: &mut dyn Volume, _: u64, _: &Generation) -> Result<(), String> {
        Ok(())
    }
    fn collected(&mut self, _: &mut dyn Volume, _: &[u64], _: usize) -> Result<(), String> {
        Ok(())
    }
}

#[test]
fn a_switch_that_fails_partway_aborts_its_action() {
    let mut vol = Full(MemVolume::default());
    let mut cx = Ctx {
        vol: &mut vol,
        ledger: &mut NoLedger,
        now: Time(1),
        action: 1,
    };
    let failed = Store::default().setup(&mut cx, Vec::new());
    assert_eq!(failed, Err(Error::Store("no space".into())));
    assert!(vol.0.files().is_empty(), "nothing of it is kept");
    // No action is left open to block the next writer.
    assert_eq!(vol.0.begin(2), Ok(()));
}

/// An entry whose signed length is far over what a package may be.
fn too_big() -> Entry {
    Entry {
        name: "big".into(),
        version: crate::version::Version::new(1, 0, 0),
        sha: [0; 32],
        size: crate::bundle::MAX_BYTES as u64 + 1,
        depends: Vec::new(),
        grants: Vec::new(),
        effects: Vec::new(),
        yanked: false,
    }
}

/// A source that counts what it is asked for and always has a piece.
struct Endless(usize);

impl Source for Endless {
    fn fetch(&mut self, _: &Entry, _: u64, len: usize) -> Result<Vec<u8>, String> {
        self.0 += 1;
        Ok(vec![0; len])
    }
}

#[test]
fn an_entry_longer_than_a_package_may_be_is_refused_before_any_piece_is_fetched() {
    let mut vol = MemVolume::default();
    let mut cx = Ctx {
        vol: &mut vol,
        ledger: &mut NoLedger,
        now: Time(1),
        action: 1,
    };
    let mut source = Endless(0);
    let entry = too_big();
    let result = Store::default().fetch(&mut cx, &mut source, &entry, false);
    assert_eq!(result, Err(Error::Refused(Refused::BadHash("big".into()))));
    assert_eq!(source.0, 0, "nothing was fetched");
    assert!(vol.files().is_empty(), "and no partial was kept");
}
