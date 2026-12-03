//! A packaged agent's badge across a shell restart (agents plan P4a, r229's
//! follow-up): the next badge is saved before it is minted, and a restarted
//! shell mints past it.

use super::agentstep::manifest;
use super::*;

fn named(id: &str) -> kaiagent::Manifest {
    let mut manifest = manifest();
    manifest.id = String::from(id);
    manifest
}

/// r229: a shell made again on the same disk, as a restart makes it, gives a
/// new agent the badge after the last one, never one this boot gave.
#[test]
fn a_restarted_shell_mints_past_the_saved_badge() {
    let host = FakeHost::new();
    let first = shell(&host).install_agent(manifest()).unwrap();
    let saved = host.agents_file.borrow().clone();
    assert_eq!(saved.as_deref(), Some("kai-agents 1\nnext 6\n"));
    let again = shell(&host).install_agent(named("mail-agent")).unwrap();
    assert_eq!(first.badge(), agentid::FIRST_PACKAGED);
    assert_eq!(again.badge(), first.badge() + 1);
}

/// The file is written first: a write that fails mints no badge and puts no
/// agent on the roster.
#[test]
fn a_badge_not_saved_is_not_minted() {
    let host = FakeHost::new();
    let mut shell = shell(&host);
    host.agents_write_fails.set(true);
    let refused = shell.install_agent(manifest()).unwrap_err();
    assert!(refused.contains("could not be saved"), "{refused}");
    assert!(shell.roster_mut().by_name("notes-agent").is_none());
    assert_eq!(shell.roster_mut().next_badge(), agentid::FIRST_PACKAGED);
}

/// A file out of shape is kept aside and a fresh one written, so the next
/// start installs again; this run installs nothing, and the shell starts.
#[test]
fn a_file_out_of_shape_is_set_aside_and_installs_wait_for_a_restart() {
    let host = FakeHost::new();
    *host.agents_file.borrow_mut() = Some(String::from("kai-agents 1\nnext 06\n"));
    let mut shell = shell(&host);
    assert_eq!(
        host.agents_aside.borrow().as_deref(),
        Some("kai-agents 1\nnext 06\n")
    );
    assert_eq!(
        host.agents_file.borrow().as_deref(),
        Some("kai-agents 1\nnext 5\n")
    );
    let audit = host.audit.borrow().join("\n");
    assert!(audit.contains("agents file on disk was refused"), "{audit}");
    let refused = shell.install_agent(manifest()).unwrap_err();
    assert!(refused.contains("until the shell restarts"), "{refused}");
    assert!(shell.roster_mut().by_name("notes-agent").is_none());
    let id = super::shell(&host).install_agent(manifest()).unwrap();
    assert_eq!(id.badge(), agentid::FIRST_PACKAGED);
}

/// A file that could not be read is never written over, and nothing is
/// minted from a number that is not known.
#[test]
fn an_unread_file_is_not_written_over() {
    let host = FakeHost::new();
    *host.agents_file.borrow_mut() = Some(String::from("kai-agents 1\nnext 9\n"));
    host.read_errors.borrow_mut().push("agents_read");
    let mut shell = shell(&host);
    assert!(shell.install_agent(manifest()).is_err());
    assert_eq!(
        host.agents_file.borrow().as_deref(),
        Some("kai-agents 1\nnext 9\n")
    );
    assert!(host.agents_aside.borrow().is_none());
}
