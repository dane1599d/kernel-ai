//! `agent=pkg` and a packaged agent's badge (row P3): the plan line that may
//! carry one, the kernel's check at SPAWN, and the supervisor's `installed-
//! agent` and `run … agent=`.

use super::agentbadge::{Bindings, MAX_BOUND, Refused};
use super::*;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use kabi::handle::agent;

const BASE: &str = "llm caps=serve\nshell caps=serve\npkg caps=serve+call dir=pkg";
const AGENT: &str =
    "helper program=comphost caps=serve+component+call uses=llm+shell start=pkg agent=pkg";

fn plan(line: &str) -> Plan {
    parse_plan(&format!("{BASE}\n{line}"))
}

#[test]
fn agent_pkg_is_a_start_pkg_comphost_line_with_both_badged_routes() {
    let good = plan(AGENT);
    assert_eq!(good.errors, Vec::<String>::new());
    let spec = good.services.iter().find(|s| s.name == "helper").unwrap();
    assert!(spec.agent_pkg && spec.agent.is_none());
    let grants = good.grants("helper", "comphost").unwrap();
    assert!(grants.agent_pkg && grants.agent.is_none());
    assert_eq!(
        grants.pinned,
        ["llm", "shell"],
        "its badge's routes are pinned"
    );
    for (bad, why) in [
        (
            AGENT.replace(" start=pkg", ""),
            "agent=pkg is for a start=pkg line",
        ),
        (
            AGENT.replace(" start=pkg", " start=demand"),
            "agent=pkg is for a start=pkg line",
        ),
        (
            AGENT.replace("program=comphost", "program=crasher"),
            "agent=pkg is for a start=pkg line",
        ),
        (
            AGENT.replace("uses=llm+shell", "uses=llm"),
            "agent=pkg needs a route to shell",
        ),
        (
            AGENT.replace("uses=llm+shell", "uses=shell"),
            "agent= needs a route to llm",
        ),
    ] {
        let errors = plan(&bad).errors;
        assert!(errors.iter().any(|e| e.contains(why)), "{bad}: {errors:?}");
    }
    // Its grants are for comphost alone.
    assert!(good.grants("helper", "crasher").is_err());
}

fn bound(lines: &[(u64, &str)]) -> Bindings {
    let mut bindings = Bindings::new();
    for (badge, name) in lines {
        bindings.bind(*badge, name);
    }
    bindings
}

/// Each of the kernel's checks, on its own.
#[test]
fn the_kernel_stamps_a_packaged_badge_only_where_every_check_holds() {
    let none = Bindings::new();
    // 0: no badge, as every caller before ABI 1.7; and none for agent=pkg.
    assert_eq!(none.check("notes", false, 0, true), Ok(None));
    assert_eq!(none.check("helper", true, 0, true), Err(Refused::NoBadge));
    assert_eq!(
        none.check("helper", true, 5, false),
        Err(Refused::NotSupervisor)
    );
    assert_eq!(
        none.check("notes", false, 5, true),
        Err(Refused::NotPackagedLine)
    );
    for badge in [1, 2, 3, 4, u64::from(u32::MAX) + 1, u64::MAX] {
        assert_eq!(
            none.check("helper", true, badge, true),
            Err(Refused::NotPackagedBadge),
            "{badge}"
        );
    }
    assert_eq!(
        none.check("helper", true, agent::FIRST_PACKAGED, true),
        Ok(Some(5))
    );
    assert_eq!(
        none.check("helper", true, u64::from(u32::MAX), true),
        Ok(Some(u64::from(u32::MAX)))
    );
}

/// One holder per badge: bound to the first line it runs on, free only to
/// that line's next run.
#[test]
fn a_badge_is_its_first_lines_for_the_boot() {
    let bindings = bound(&[(7, "helper")]);
    assert_eq!(bindings.check("helper", true, 7, true), Ok(Some(7)));
    assert_eq!(
        bindings.check("other", true, 7, true),
        Err(Refused::Bound(String::from("helper")))
    );
    // A reinstall's newer badge for the same line is its own.
    assert_eq!(bindings.check("helper", true, 9, true), Ok(Some(9)));
    let many: Vec<(u64, String)> = (0..MAX_BOUND as u64)
        .map(|n| (5 + n, format!("a{n}")))
        .collect();
    let mut full = Bindings::new();
    for (badge, name) in &many {
        full.bind(*badge, name);
    }
    assert_eq!(full.check("late", true, 9_999, true), Err(Refused::Full));
    assert_eq!(full.check("a0", true, 5, true), Ok(Some(5)));
}

#[test]
fn run_carries_a_badge_and_installed_agent_names_one() {
    let run = Run::parse("run helper version=p-0a1b2c3d4e5f agent=7").unwrap();
    assert_eq!(run.agent, Some(7));
    assert_eq!(Run::parse(&run.encode()), Some(run));
    assert_eq!(
        Run::parse("run helper version=p-0a1b2c3d4e5f")
            .unwrap()
            .agent,
        None
    );
    for bad in [
        "run helper version=p-0a1b2c3d4e5f agent=",
        "run helper version=p-0a1b2c3d4e5f agent=07",
        "run helper version=p-0a1b2c3d4e5f agent=+7",
        "run helper version=p-0a1b2c3d4e5f agent=4294967296",
        "run helper version=p-0a1b2c3d4e5f badge=7",
        "run helper version=p-0a1b2c3d4e5f agent=7 more",
        "withdraw helper version=p-0a1b2c3d4e5f agent=7",
    ] {
        assert!(
            Run::parse(bad).is_none() && Run::parse_withdraw(bad).is_none(),
            "{bad}"
        );
    }
    let installed = InstalledAgent::parse("installed-agent helper badge=7").unwrap();
    assert_eq!((installed.name, installed.badge), ("helper", 7));
    assert_eq!(InstalledAgent::parse(&installed.encode()), Some(installed));
    for bad in [
        "installed-agent helper",
        "installed-agent helper badge=x",
        "installed-agent helper badge=7 more",
    ] {
        assert!(InstalledAgent::parse(bad).is_none(), "{bad}");
    }
}

/// The supervisor takes `run … agent=` only for a badge `pkg` told it of,
/// on an agent=pkg line, never a built-in's.
#[test]
fn a_run_names_only_a_badge_pkg_installed_for_that_line() {
    let plan = plan(&format!(
        "{AGENT}\nnotes program=comphost caps=serve+component start=pkg"
    ));
    let spec = |name: &str| plan.services.iter().find(|s| s.name == name).unwrap();
    let run = |text: &'static str| Run::parse(text).unwrap();
    let mut seen = Seen::default();
    let helper = run("run helper version=p-0a1b2c3d4e5f agent=7");
    assert_eq!(
        check_run_agent(&helper, spec("helper"), &seen),
        Err("err pkg installed no agent with that badge")
    );
    let install = |text| InstalledAgent::parse(text).unwrap();
    assert_eq!(
        seen.install(install("installed-agent notes badge=7"), spec("notes")),
        Err(NOT_AGENT_LINE)
    );
    for builtin in 0..agent::FIRST_PACKAGED {
        let text = format!("installed-agent helper badge={builtin}");
        assert!(
            seen.install(InstalledAgent::parse(&text).unwrap(), spec("helper"))
                .is_err()
        );
    }
    assert_eq!(
        seen.install(install("installed-agent helper badge=7"), spec("helper")),
        Ok(())
    );
    assert_eq!(check_run_agent(&helper, spec("helper"), &seen), Ok(()));
    // Another badge, no badge, or a badge on a line that takes none.
    let other = run("run helper version=p-0a1b2c3d4e5f agent=8");
    assert!(check_run_agent(&other, spec("helper"), &seen).is_err());
    let bare = run("run helper version=p-0a1b2c3d4e5f");
    assert!(check_run_agent(&bare, spec("helper"), &seen).is_err());
    let notes = run("run notes version=p-0a1b2c3d4e5f agent=7");
    assert_eq!(
        check_run_agent(&notes, spec("notes"), &seen),
        Err(NOT_AGENT_LINE)
    );
    let notes = run("run notes version=p-0a1b2c3d4e5f");
    assert_eq!(check_run_agent(&notes, spec("notes"), &seen), Ok(()));
    // A reinstall's newer badge replaces the old for that line.
    assert_eq!(
        seen.install(install("installed-agent helper badge=9"), spec("helper")),
        Ok(())
    );
    assert!(check_run_agent(&helper, spec("helper"), &seen).is_err());
}

/// r229: a badge newly bound for a spawn that failed is free again; one a
/// line already held stays its.
#[test]
fn a_failed_spawns_new_badge_is_released() {
    let mut bindings = Bindings::new();
    assert!(bindings.bind(7, "helper"));
    assert!(!bindings.bind(7, "helper"), "bound already");
    bindings.release(7);
    assert_eq!(bindings.check("other", true, 7, true), Ok(Some(7)));
}

/// r229: every badge a line has had stays its, not only the newest; and a
/// restarted supervisor knows its records' badges.
#[test]
fn a_lines_old_badge_is_never_another_lines() {
    let two = format!("{AGENT}\n{}", AGENT.replace("helper ", "other "));
    let plan = plan(&two);
    assert_eq!(plan.errors, Vec::<String>::new());
    let spec = |name: &str| plan.services.iter().find(|s| s.name == name).unwrap();
    let install = |text| InstalledAgent::parse(text).unwrap();
    let mut seen = Seen::default();
    assert_eq!(
        seen.install(install("installed-agent helper badge=7"), spec("helper")),
        Ok(())
    );
    assert_eq!(
        seen.install(install("installed-agent helper badge=9"), spec("helper")),
        Ok(())
    );
    assert_eq!(
        seen.install(install("installed-agent other badge=7"), spec("other")),
        Err("err that badge is another agent's")
    );
    let mut record = Record::new("helper");
    record.agent = Some(9);
    let restored = Seen::restore(&[record, Record::new("notes")]);
    assert!(restored.holds("helper", 9));
    assert!(!restored.holds("notes", 9));
}

/// Row P3, 2b-2: comphost's `agent` word runs nothing as an agent on a line
/// without a badge: such a line may not route to the shell at all (only an
/// agent line may), so its agent mode finds no route and does nothing, and
/// llm refuses an `agent-start` on a route with no badge.
#[test]
fn an_agent_word_without_a_badge_gets_no_route_to_the_shell() {
    let line = "loose program=comphost caps=serve+component+call uses=llm+shell start=pkg agent";
    let errors = plan(line).errors;
    assert!(
        errors
            .iter()
            .any(|e| e.contains("no route may go to shell")),
        "{errors:?}"
    );
    // With agent=pkg it plans, and its word reaches comphost as an argument.
    let good = plan(&format!("{AGENT} agent"));
    assert_eq!(good.errors, Vec::<String>::new());
    let spec = good.services.iter().find(|s| s.name == "helper").unwrap();
    assert!(spec.args.split(' ').any(|word| word == "agent"));
}
