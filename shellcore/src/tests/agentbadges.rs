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
    has_manifest(host, "notes-agent", sha, badge);
}

/// `pkg`'s `agent-manifest` answer for `id` at `sha`, and its run.
fn has_manifest(host: &FakeHost, id: &str, sha: &[u8; 32], badge: u32) {
    let text = format!(
        "{id} sha256={} place=installed may-run=yes\n{}",
        hex(sha),
        named(id).format()
    );
    answer(host, &format!("agent-manifest {id}"), Ok(&text));
    let run = format!("agent-run {id} badge={badge}");
    answer(host, &run, Ok("as p-0a1b2c3d4e5f"));
}

/// Whether `host` was asked to take any agent off.
fn took_off(host: &FakeHost) -> bool {
    asked(host)
        .iter()
        .any(|a| a.contains("agent-remove") || a.contains("agent-retire"))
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
    let told = shell.take_notices().join("\n");
    assert!(
        told.contains("notes-agent (the roster has no badge"),
        "{told}"
    );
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
        let told = shell.take_notices().join("\n");
        assert!(told.contains("notes-agent (pkg does not install"), "{told}");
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

/// r238: a pass that loses `pkg` halfway changes nothing, so its retry gives
/// each agent its badge back once and takes none off.
#[test]
fn a_retried_reconcile_restores_each_agent_once() {
    let host = FakeHost::new();
    let text = format!(
        "kai-agents 1\nnext 7\nagent 5 notes-agent {0}\nagent 6 mail-agent {0}\n",
        hex(&SHA)
    );
    *host.agents_file.borrow_mut() = Some(text.clone());
    let list = format!("\nnotes-agent {0}\nmail-agent {0}", hex(&SHA));
    answer(&host, "agent-list", Ok(&list));
    has_manifest(&host, "notes-agent", &SHA, 5);
    answer(&host, "agent-manifest mail-agent", Err(fake_agents::SILENT));
    let mut shell = shell(&host);
    assert!(!shell.reconcile_agents());
    assert!(shell.roster_mut().by_name("notes-agent").is_none());
    host.agent_pkg
        .borrow_mut()
        .retain(|(a, _)| a != "agent-manifest mail-agent");
    has_manifest(&host, "mail-agent", &SHA, 6);
    assert!(shell.reconcile_agents());
    assert!(!took_off(&host), "{:?}", asked(&host));
    let roster = shell.roster_mut();
    assert_eq!(roster.by_name("notes-agent").unwrap().id().badge(), 5);
    assert_eq!(roster.by_name("mail-agent").unwrap().id().badge(), 6);
    let runs = asked(&host)
        .iter()
        .filter(|a| a.contains("agent-run notes-agent"))
        .count();
    assert_eq!(runs, 1);
    assert_eq!(host.agents_file.borrow().as_deref(), Some(text.as_str()));
    assert!(asked(&host).contains(&format!("llm agent-add 5\n{}", manifest().format())));
}

/// r238: `pkg` lists the saved package but answers `err` for its manifest
/// (its supervisor slow at boot): it stays installed and saved, not run, its
/// name taken this run, and the next start gives its badge back.
#[test]
fn a_manifest_not_had_leaves_the_agent_installed() {
    let host = FakeHost::new();
    let text = format!("kai-agents 1\nnext 7\nagent 6 notes-agent {}\n", hex(&SHA));
    *host.agents_file.borrow_mut() = Some(text.clone());
    let list = format!("\nnotes-agent {}", hex(&SHA));
    answer(&host, "agent-list", Ok(&list));
    answer(
        &host,
        "agent-manifest notes-agent",
        Err("the supervisor did not answer"),
    );
    let mut shell = shell(&host);
    assert!(shell.reconcile_agents());
    assert!(!took_off(&host), "{:?}", asked(&host));
    assert!(shell.roster_mut().by_name("notes-agent").is_none());
    assert!(shell.take_notices().is_empty());
    assert_eq!(host.agents_file.borrow().as_deref(), Some(text.as_str()));
    assert!(shell.install_agent(manifest(), SHA).is_err());
    assert_eq!(
        shell
            .install_agent(named("mail-agent"), SHA)
            .unwrap()
            .badge(),
        7
    );
    host.agent_pkg.borrow_mut().clear();
    installs_notes(&host, &SHA, 6);
    let list = format!("\nnotes-agent {0}\nmail-agent {0}", hex(&SHA));
    host.agent_pkg
        .borrow_mut()
        .retain(|(a, _)| a != "agent-list");
    answer(&host, "agent-list", Ok(&list));
    has_manifest(&host, "mail-agent", &SHA, 7);
    let mut again = shell_of(&host);
    assert_eq!(
        again
            .roster_mut()
            .by_name("notes-agent")
            .unwrap()
            .id()
            .badge(),
        6
    );
}

/// r238: an install the roster refuses writes nothing, so the file still
/// reads at the next start.
#[test]
fn an_install_the_roster_refuses_leaves_the_file_whole() {
    let host = FakeHost::new();
    let mut shell = started(&host);
    shell.install_agent(manifest(), SHA).unwrap();
    let saved = host.agents_file.borrow().clone();
    let refused = shell.install_agent(manifest(), SHA).unwrap_err();
    assert!(refused.contains("already an agent"), "{refused}");
    assert_eq!(*host.agents_file.borrow(), saved);
    assert!(agentid::badgefile::parse(&saved.unwrap()).is_ok());
}

/// A shell started on `host`, reconciled with what `host`'s pkg answers.
fn shell_of(host: &Rc<FakeHost>) -> Shell {
    let mut shell = shell(host);
    assert!(shell.reconcile_agents());
    shell
}

/// rc82: agents left installed but not restored hold their places in the
/// file, so no install takes the roster past its cap.
#[test]
fn kept_agents_count_toward_the_cap() {
    let host = FakeHost::new();
    let next = agentid::FIRST_PACKAGED + agentid::MAX_PACKAGED as u32;
    let mut text = format!("kai-agents 1\nnext {next}\n");
    let mut list = String::new();
    for n in 0..agentid::MAX_PACKAGED as u32 {
        text.push_str(&format!(
            "agent {} a{n} {}\n",
            agentid::FIRST_PACKAGED + n,
            hex(&SHA)
        ));
        list.push_str(&format!("\na{n} {}", hex(&SHA)));
    }
    *host.agents_file.borrow_mut() = Some(text.clone());
    // pkg lists them all, and has no manifest for any this start.
    answer(&host, "agent-list", Ok(&list));
    let mut shell = shell_of(&host);
    let refused = shell.install_agent(named("mail-agent"), SHA).unwrap_err();
    assert!(refused.contains("32 agents are installed"), "{refused}");
    assert_eq!(host.agents_file.borrow().as_deref(), Some(text.as_str()));
}

/// rc82: the start's notice names only the removes `pkg` made.
#[test]
fn the_notice_names_only_what_pkg_removed() {
    let host = FakeHost::new();
    let list = format!("\nnotes-agent {0}\nmail-agent {0}", hex(&SHA));
    answer(&host, "agent-list", Ok(&list));
    answer(&host, "agent-remove notes-agent", Ok("generation 3 from 2"));
    answer(
        &host,
        "agent-remove mail-agent",
        Err("not removed: the disk is full"),
    );
    let mut shell = shell_of(&host);
    let told = shell.take_notices().join("\n");
    assert!(told.contains("notes-agent (the roster"), "{told}");
    assert!(!told.contains("mail-agent"), "{told}");
}

/// rc82: a saved agent whose `agent-list` line is out of shape is kept, not
/// retired: nothing says it is not installed.
#[test]
fn an_unread_list_line_keeps_its_agent() {
    let host = FakeHost::new();
    let text = format!("kai-agents 1\nnext 7\nagent 6 notes-agent {}\n", hex(&SHA));
    *host.agents_file.borrow_mut() = Some(text.clone());
    answer(&host, "agent-list", Ok("\nnotes-agent ABCD"));
    let mut shell = shell_of(&host);
    assert!(!took_off(&host), "{:?}", asked(&host));
    assert_eq!(host.agents_file.borrow().as_deref(), Some(text.as_str()));
    assert!(shell.install_agent(manifest(), SHA).is_err());
}

/// rc82: a retire's file write that fails is written again until it holds,
/// so the retired agent's line does not wait on disk for the next start.
#[test]
fn a_retire_not_saved_is_saved_again() {
    let host = FakeHost::new();
    let mut shell = started(&host);
    let id = shell.install_agent(manifest(), SHA).unwrap();
    host.agents_write_fails.set(true);
    shell.retire_agent(id).unwrap();
    assert!(
        host.agents_file
            .borrow()
            .as_deref()
            .unwrap()
            .contains("notes-agent")
    );
    shell.retry_badges();
    host.agents_write_fails.set(false);
    shell.retry_badges();
    assert_eq!(
        host.agents_file.borrow().as_deref(),
        Some("kai-agents 1\nnext 6\n")
    );
}

/// rc82: every retire tells llm `agent-retire`, again until llm says `ok`,
/// at start as after it.
#[test]
fn llm_is_told_of_each_retire_until_it_takes_it() {
    let host = FakeHost::new();
    let mut shell = started(&host);
    let id = shell.install_agent(manifest(), SHA).unwrap();
    answer(&host, "llm agent-retire 5", Err(fake_agents::SILENT));
    shell.retire_agent(id).unwrap();
    let told = |host: &FakeHost| {
        asked(host)
            .iter()
            .filter(|a| *a == "llm agent-retire 5")
            .count()
    };
    assert_eq!(told(&host), 1);
    shell.retry_badges();
    assert_eq!(told(&host), 2);
    host.agent_pkg.borrow_mut().clear();
    shell.retry_badges();
    shell.retry_badges();
    assert_eq!(told(&host), 3, "told until it said ok, then no more");
    // At start: a saved agent pkg does not install, llm silent at first.
    let host = FakeHost::new();
    let text = format!("kai-agents 1\nnext 7\nagent 6 notes-agent {}\n", hex(&SHA));
    *host.agents_file.borrow_mut() = Some(text);
    answer(&host, "llm agent-retire 6", Err(fake_agents::SILENT));
    answer(&host, "agent-list", Ok(""));
    let mut shell = shell_of(&host);
    host.agent_pkg.borrow_mut().clear();
    shell.retry_badges();
    let retires = asked(&host)
        .iter()
        .filter(|a| *a == "llm agent-retire 6")
        .count();
    assert_eq!(retires, 2);
}

/// r242: a retry that keeps failing is audited once, not every 2 s.
#[test]
fn a_failing_retry_is_audited_once() {
    let host = FakeHost::new();
    let mut shell = started(&host);
    let id = shell.install_agent(manifest(), SHA).unwrap();
    answer(&host, "llm agent-retire 5", Err(fake_agents::SILENT));
    host.agents_write_fails.set(true);
    shell.retire_agent(id).unwrap();
    for _ in 0..3 {
        shell.retry_badges();
    }
    let audit = host.audit.borrow().join("\n");
    assert_eq!(
        audit.matches("llm has not taken badge 5").count(),
        1,
        "{audit}"
    );
    assert_eq!(audit.matches("could not be saved").count(), 1, "{audit}");
}
