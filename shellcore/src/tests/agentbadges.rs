//! The roster's packaged agents across a shell restart (agents plan P4a,
//! r229's follow-up; P4c-1): the file is saved before a badge is minted, a
//! restarted shell mints past it, and the start's reconcile with `pkg` gives
//! each installed agent its badge back and nothing else.

use super::agentstep::manifest;
use super::*;

const SHA: [u8; 32] = [0xab; 32];

fn hex(sha: &[u8; 32]) -> String {
    sha.iter().map(|b| format!("{b:02x}")).collect()
}

fn named(id: &str) -> kaiagent::Manifest {
    let mut manifest = manifest();
    manifest.id = String::from(id);
    manifest
}

fn answer(host: &FakeHost, request: &str, said: Result<&str, &str>) {
    let said = said.map(String::from).map_err(String::from);
    host.agent_pkg.borrow_mut().push((request.into(), said));
}

/// `pkg` installs `notes-agent` at `sha`, with its manifest and a run.
fn installs_notes(host: &FakeHost, sha: &[u8; 32], badge: u32) {
    answer(
        host,
        "agent-list",
        Ok(&format!("\nnotes-agent {}", hex(sha))),
    );
    let manifest = format!(
        "notes-agent sha256={} place=installed may-run=yes\n{}",
        hex(sha),
        manifest().format()
    );
    answer(host, "agent-manifest notes-agent", Ok(&manifest));
    let run = format!("agent-run notes-agent badge={badge}");
    answer(host, &run, Ok("notes-agent as p-0a1b2c3d4e5f"));
}

/// A shell started on `host`'s disk, reconciled with a `pkg` that installs
/// no agent unless `host` says otherwise.
fn started(host: &Rc<FakeHost>) -> Shell {
    answer(host, "agent-list", Ok(""));
    let mut shell = shell(host);
    assert!(shell.reconcile_agents());
    shell
}

fn asked(host: &FakeHost) -> Vec<String> {
    host.agent_asked.borrow().clone()
}

/// r229: a shell made again on the same disk, as a restart makes it, gives a
/// new agent the badge after the last one, never one this boot gave.
#[test]
fn a_restarted_shell_mints_past_the_saved_badge() {
    let host = FakeHost::new();
    let first = started(&host).install_agent(manifest(), SHA).unwrap();
    let saved = host.agents_file.borrow().clone();
    let want = format!("kai-agents 1\nnext 6\nagent 5 notes-agent {}\n", hex(&SHA));
    assert_eq!(saved, Some(want));
    let again = started(&host)
        .install_agent(named("mail-agent"), SHA)
        .unwrap();
    assert_eq!(first.badge(), agentid::FIRST_PACKAGED);
    assert_eq!(again.badge(), first.badge() + 1);
}

/// The file is written first: a write that fails mints no badge and puts no
/// agent on the roster.
#[test]
fn a_badge_not_saved_is_not_minted() {
    let host = FakeHost::new();
    let mut shell = started(&host);
    host.agents_write_fails.set(true);
    let refused = shell.install_agent(manifest(), SHA).unwrap_err();
    assert!(refused.contains("could not be saved"), "{refused}");
    assert!(shell.roster_mut().by_name("notes-agent").is_none());
    assert_eq!(shell.roster_mut().next_badge(), agentid::FIRST_PACKAGED);
}

/// A file out of shape is kept aside and a fresh one written; this run
/// installs nothing, every agent `pkg` installs is removed (no badge for it
/// is known), and the next start installs again.
#[test]
fn a_file_out_of_shape_is_set_aside_and_its_agents_removed() {
    let host = FakeHost::new();
    *host.agents_file.borrow_mut() = Some(String::from("kai-agents 1\nnext 06\n"));
    installs_notes(&host, &SHA, 5);
    answer(&host, "agent-remove notes-agent", Ok("generation 3 from 2"));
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
    assert!(shell.reconcile_agents());
    assert!(asked(&host).contains(&String::from("pkg agent-remove notes-agent")));
    let refused = shell.install_agent(manifest(), SHA).unwrap_err();
    assert!(refused.contains("until the shell restarts"), "{refused}");
    assert!(shell.roster_mut().by_name("notes-agent").is_none());
    let id = started(&host).install_agent(manifest(), SHA).unwrap();
    assert_eq!(id.badge(), agentid::FIRST_PACKAGED);
}

/// A file that could not be read is never written over, nothing is minted
/// from a number that is not known, and `pkg` is not asked to change a thing.
#[test]
fn an_unread_file_is_not_written_over() {
    let host = FakeHost::new();
    *host.agents_file.borrow_mut() = Some(String::from("kai-agents 1\nnext 9\n"));
    host.read_errors.borrow_mut().push("agents_read");
    let mut shell = shell(&host);
    assert!(shell.reconcile_agents());
    assert!(shell.install_agent(manifest(), SHA).is_err());
    assert_eq!(
        host.agents_file.borrow().as_deref(),
        Some("kai-agents 1\nnext 9\n")
    );
    assert!(host.agents_aside.borrow().is_none());
    assert!(asked(&host).is_empty(), "{:?}", asked(&host));
}

/// P4c-1: an agent the file saved and `pkg` installs with the same SHA-256
/// gets its own badge back, under the manifest `pkg` read, and is run.
#[test]
fn an_installed_agent_gets_its_badge_back_and_runs() {
    let host = FakeHost::new();
    let text = format!("kai-agents 1\nnext 8\nagent 6 notes-agent {}\n", hex(&SHA));
    *host.agents_file.borrow_mut() = Some(text.clone());
    installs_notes(&host, &SHA, 6);
    let mut shell = shell(&host);
    assert!(shell.roster_mut().by_name("notes-agent").is_none());
    assert!(shell.reconcile_agents());
    let agent = shell.roster_mut().by_name("notes-agent").unwrap();
    assert_eq!(agent.id().badge(), 6);
    assert!(agent.manifest().is_some());
    assert!(asked(&host).contains(&String::from("pkg agent-run notes-agent badge=6")));
    assert_eq!(host.agents_file.borrow().as_deref(), Some(text.as_str()));
    // Minting goes on past the saved next.
    let id = shell.install_agent(named("mail-agent"), SHA).unwrap();
    assert_eq!(id.badge(), 8);
}

/// An agent the file saved that `pkg` does not install, or installs at
/// another SHA-256, is retired: llm hears it, and the file drops it.
#[test]
fn a_saved_agent_pkg_does_not_install_is_retired() {
    for listed in [
        "",
        "\nnotes-agent 0000000000000000000000000000000000000000000000000000000000000000",
    ] {
        let host = FakeHost::new();
        let text = format!("kai-agents 1\nnext 7\nagent 6 notes-agent {}\n", hex(&SHA));
        *host.agents_file.borrow_mut() = Some(text);
        answer(&host, "agent-list", Ok(listed));
        answer(&host, "agent-remove notes-agent", Ok("generation 3 from 2"));
        let mut shell = shell(&host);
        assert!(shell.reconcile_agents());
        assert!(shell.roster_mut().by_name("notes-agent").is_none());
        assert!(asked(&host).contains(&String::from("llm agent-retire 6")));
        assert_eq!(
            host.agents_file.borrow().as_deref(),
            Some("kai-agents 1\nnext 7\n")
        );
    }
}

/// A manifest answer for another package than the saved one restores nothing.
#[test]
fn a_manifest_of_another_package_restores_nothing() {
    let host = FakeHost::new();
    let text = format!("kai-agents 1\nnext 7\nagent 6 notes-agent {}\n", hex(&SHA));
    *host.agents_file.borrow_mut() = Some(text);
    answer(
        &host,
        "agent-list",
        Ok(&format!("\nnotes-agent {}", hex(&SHA))),
    );
    let other = format!(
        "notes-agent sha256={} place=installed may-run=yes\n{}",
        hex(&[1; 32]),
        manifest().format()
    );
    answer(&host, "agent-manifest notes-agent", Ok(&other));
    let mut shell = shell(&host);
    assert!(shell.reconcile_agents());
    assert!(shell.roster_mut().by_name("notes-agent").is_none());
    assert!(asked(&host).contains(&String::from("llm agent-retire 6")));
}

/// Until `pkg` answers, the reconcile is tried again and no agent installs.
#[test]
fn no_agent_installs_before_pkg_is_heard() {
    let host = FakeHost::new();
    host.pkg_down.set(true);
    let mut shell = shell(&host);
    assert!(!shell.reconcile_agents());
    let refused = shell.install_agent(manifest(), SHA).unwrap_err();
    assert!(refused.contains("checked against pkg"), "{refused}");
    host.pkg_down.set(false);
    answer(&host, "agent-list", Ok(""));
    assert!(shell.reconcile_agents());
    assert!(shell.install_agent(manifest(), SHA).is_ok());
}

/// A retire drops the agent from the file, so no later start gives it back.
#[test]
fn a_retired_agent_leaves_the_file() {
    let host = FakeHost::new();
    let mut shell = started(&host);
    let id = shell.install_agent(manifest(), SHA).unwrap();
    shell.retire_agent(id).unwrap();
    assert_eq!(
        host.agents_file.borrow().as_deref(),
        Some("kai-agents 1\nnext 6\n")
    );
}
