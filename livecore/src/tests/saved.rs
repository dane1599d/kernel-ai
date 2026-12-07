//! An app's state across a reboot: the kernel starts empty, and the host
//! starts from the record comphost saved in the app's folder.

use super::fake::{self, Bug, Fake, Spec};
use super::{SETTINGS, V1, call, host, host_with, kernel, ledger};
use crate::Fault;
use crate::host::{EXIT_NO_VERSION, Env, Host, Report, Restored};
use crate::local::LocalEnv;
use crate::saved::{self, Record};
use crate::settings::Settings;
use alloc::boxed::Box;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;
use kabi::Error;
use kabi::live::kind;

/// The kernel's env, with comphost's disk: read in on restore, and written
/// with each checkpoint the kernel took, as comphost's `SysEnv::report` does.
struct WithDisk {
    inner: LocalEnv<Fake>,
    disk: Rc<RefCell<Option<Record>>>,
}

impl Env for WithDisk {
    type Instance = Fake;

    fn fetch(&mut self, label: &str) -> Result<Vec<u8>, Error> {
        self.inner.fetch(label)
    }

    fn report(&mut self, report: &Report<'_>) -> Result<(), Error> {
        self.inner.report(report)?;
        if report.kind == kind::CHECKPOINT {
            let mut disk = self.disk.borrow_mut();
            let generation = disk.as_ref().map_or(0, |record| record.generation + 1);
            *disk = Some(Record {
                generation,
                schema: report.schema as u32,
                checkpoint: report.blob.to_vec(),
            });
        }
        Ok(())
    }

    fn restore(&mut self) -> Result<Restored, Error> {
        let mut restored = self.inner.restore()?;
        saved::merge(&mut restored, self.disk.borrow().clone());
        Ok(restored)
    }

    fn load(&mut self, module: &[u8], quiet: bool) -> Result<Fake, Fault> {
        self.inner.load(module, quiet)
    }

    fn now_ms(&self) -> u64 {
        self.inner.now_ms()
    }

    fn instance_seed(&mut self) -> u64 {
        self.inner.instance_seed()
    }

    fn log(&mut self, text: &str) {
        self.inner.log(text);
    }
}

/// What comphost would have written by now: the kernel's checkpoint.
fn saved_of(kernel: &crate::local::Kernel) -> Record {
    let ledger = ledger(kernel);
    Record {
        generation: ledger.counters.checkpoints,
        schema: ledger.schema as u32,
        checkpoint: kernel.component.borrow().checkpoint().to_vec(),
    }
}

fn boot(kernel: &crate::local::Kernel, disk: Option<Record>) -> Host<WithDisk> {
    boot_on(kernel, Rc::new(RefCell::new(disk)))
}

/// [`boot`] on a disk the test holds too.
fn boot_on(kernel: &crate::local::Kernel, disk: Rc<RefCell<Option<Record>>>) -> Host<WithDisk> {
    let env = WithDisk {
        inner: kernel.env(20, Box::new(fake::load)),
        disk,
    };
    Host::start(env, "counter", Settings::parse(SETTINGS).unwrap()).unwrap()
}

fn say(host: &mut Host<WithDisk>, request: &str) -> String {
    String::from_utf8(host.handle(0, request.as_bytes()).unwrap()).unwrap()
}

#[test]
fn after_a_reboot_the_app_starts_from_its_saved_state() {
    let before = kernel(&[V1]);
    let mut first = host(&before);
    call(&mut first, "add");
    call(&mut first, "add");
    let record = saved_of(&before);
    // The reboot: a new kernel with an empty ledger, and the disk's record.
    let after = kernel(&[V1]);
    let mut host = boot(&after, Some(record));
    let reply = alloc::string::String::from_utf8(host.handle(0, b"get").unwrap()).unwrap();
    assert_eq!(reply, "ok 2 schema 1");
    assert_eq!(ledger(&after).active(), Some("1"));
    assert!(
        after
            .log
            .borrow()
            .iter()
            .any(|line| line == "live: counter 1 restored from its saved state")
    );
}

#[test]
fn the_kernel_s_ledger_wins_and_no_record_starts_fresh() {
    let k = kernel(&[V1]);
    let mut first = host(&k);
    call(&mut first, "add");
    // The kernel still holds the app (a host restart, not a reboot): an older
    // record on disk is not used.
    let stale = Record {
        generation: 0,
        schema: 1,
        checkpoint: Vec::new(),
    };
    let mut again = boot(&k, Some(stale));
    let reply = alloc::string::String::from_utf8(again.handle(0, b"get").unwrap()).unwrap();
    assert_eq!(reply, "ok 1 schema 1");
    // Nothing anywhere: a fresh start.
    let empty = kernel(&[V1]);
    let mut fresh = boot(&empty, None);
    let reply = alloc::string::String::from_utf8(fresh.handle(0, b"get").unwrap()).unwrap();
    assert_eq!(reply, "ok 0 schema 1");
}

#[test]
fn a_saved_state_the_version_refuses_disables_it_instead_of_starting_empty() {
    let k = kernel(&[V1]);
    let bad = Record {
        generation: 1,
        schema: 99,
        checkpoint: alloc::vec![0x82, 0x18, 99, 1],
    };
    let mut host = boot(&k, Some(bad));
    let status = alloc::string::String::from_utf8(host.handle(0, b"ctl status").unwrap()).unwrap();
    assert!(status.contains("disabled"), "{status}");
}

/// `ctl reset` writes the fresh state over the refused one on disk before it
/// answers, so the next boot starts from it instead of disabling the app
/// again. Until the reset, the refused state is never written over.
#[test]
fn a_reset_replaces_the_refused_saved_state_so_the_next_boot_is_not_disabled() {
    let disk = Rc::new(RefCell::new(Some(Record {
        generation: 1,
        schema: 99,
        checkpoint: alloc::vec![0x82, 0x18, 99, 1],
    })));
    let before = kernel(&[V1]);
    let mut host = boot_on(&before, disk.clone());
    assert!(say(&mut host, "ctl status").contains("disabled"));
    assert_eq!(disk.borrow().as_ref().map(|r| r.schema), Some(99), "kept");
    assert!(say(&mut host, "ctl reset").starts_with("ok counter started fresh"));
    assert_eq!(
        disk.borrow().as_ref().map(|r| (r.generation, r.schema)),
        Some((2, 1))
    );
    // The reboot: a new kernel with an empty ledger, and the same disk.
    let after = kernel(&[V1]);
    let mut host = boot_on(&after, disk);
    let status = say(&mut host, "ctl status");
    assert!(!status.contains("disabled"), "{status}");
    assert_eq!(say(&mut host, "get"), "ok 0 schema 1");
}

/// A restore imports the state with the storage in view, after a reboot and
/// after a host restart alike: a migration that reads storage must see it.
#[test]
fn a_restored_version_sees_the_stored_keys() {
    let before = kernel(&[V1]);
    let mut first = host(&before);
    call(&mut first, "kadd");
    call(&mut first, "kadd");
    // A host restart: the kernel's ledger, STEADY.
    let mut again = host_with(&before, 11, SETTINGS);
    assert_eq!(call(&mut again, "viewed"), "ok viewed 2");
    // A reboot: an empty kernel, and the disk's record.
    let after = kernel(&[V1]);
    let mut host = boot(&after, Some(saved_of(&before)));
    assert_eq!(say(&mut host, "viewed"), "ok viewed 2");
}

/// A saved state that does not fit with its storage once restored is not
/// started fresh over the same storage either, since init's state does not
/// fit with it: the version fails to start, rather than the kernel refusing
/// its RESTORED and ending the host at every start.
#[test]
fn a_fresh_start_that_would_not_fit_with_the_saved_storage_fails_to_start() {
    let padded = Spec {
        // 65,535 bytes alone; with the one stored key, 5 more.
        bug: Bug::Pad(65_530),
        ..Spec::new("1", 1)
    };
    let k = kernel(&[padded]);
    let storage = [(String::from("k"), alloc::vec![1])].into_iter().collect();
    let record = Record {
        generation: 1,
        schema: 1,
        checkpoint: crate::state::join(&[0x82, 0x01, 0x05], &storage).unwrap(),
    };
    let env = WithDisk {
        inner: k.env(20, Box::new(fake::load)),
        disk: Rc::new(RefCell::new(Some(record))),
    };
    let Err(exit) = Host::start(env, "counter", Settings::parse(SETTINGS).unwrap()) else {
        panic!("the version started");
    };
    assert_eq!(exit.code, EXIT_NO_VERSION, "{}", exit.why);
    assert!(exit.why.contains("over 64 KiB"), "{}", exit.why);
}
