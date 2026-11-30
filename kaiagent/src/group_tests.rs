//! A group grant is decided by whose row it is, not by its name's start: a
//! package `notes-vault`'s rows are `notes_vault_*`, which `notes_*` names but
//! does not hold (bug hunt 8, H8-8).

use super::*;
use agentabi::Owner;

const GOOD: &str = "kai-app 1\nid notes-agent\nabi 1.0\nagent 1\nclass background\n\
    model tokens/day=50000 kv=1024 pool=64m\nactions ui_open notes_* fs_*\n\
    memory read write\nnet none\n";

#[test]
fn a_package_group_holds_only_that_packages_rows() {
    let m = Manifest::parse(GOOD).unwrap();
    assert!(m.holds("notes_open", &Owner::App("notes")));
    assert!(m.holds("notes", &Owner::App("notes")));
    assert!(m.allows("notes_vault_open"));
    assert!(!m.holds("notes_vault_open", &Owner::App("notes-vault")));
    assert!(!m.holds("notes_open", &Owner::Service("fs")));
}

#[test]
fn an_os_group_holds_only_the_oss_rows() {
    let m = Manifest::parse(GOOD).unwrap();
    for owner in [Owner::Kernel, Owner::Shell, Owner::Service("fs")] {
        assert!(m.holds("fs_read", &owner), "{owner:?}");
    }
    assert!(m.allows("fs_vault_open"));
    assert!(!m.holds("fs_vault_open", &Owner::App("fs-vault")));
    assert!(!m.holds("fs_read", &Owner::App("fs")));
}

#[test]
fn a_row_entry_is_its_name_whoever_runs_it() {
    let m = Manifest::parse(GOOD).unwrap();
    assert!(m.holds("ui_open", &Owner::Shell));
    assert!(!m.holds("ui_close", &Owner::Shell));
}
