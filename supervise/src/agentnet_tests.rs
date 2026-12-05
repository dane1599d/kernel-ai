//! A packaged agent's network (P5 task 14, [`agentnet`]): the check the
//! supervisor and the kernel both run, each refusal a hostile input, and how
//! the network rides with the badge through `installed-agent`, a run and the
//! saved state, a remove and an undo.

use super::agentnet::{self, AgentNet, Refused};
use super::*;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

const BASE: &str = "llm caps=serve\nshell caps=serve\npkg caps=serve+call dir=pkg";
/// The line's ceiling: two hosts, two ports, 64 MiB a day.
const CEILING: &str = "netdest=proto:tcp,ports:443+8443,hosts:kai.test+example.org";
const AGENT: &str =
    "helper program=comphost caps=serve+component+call uses=llm+shell start=pkg agent=pkg";

fn spec(extra: &str) -> ServiceSpec {
    let plan = parse_plan(&format!("{BASE}\n{AGENT} {extra}"));
    assert_eq!(plan.errors, Vec::<String>::new(), "{extra}");
    plan.services
        .into_iter()
        .find(|s| s.name == "helper")
        .unwrap()
}

fn check(spec: &ServiceSpec, dest: &str, mib: u32) -> Result<netdest::Dest, Refused> {
    agentnet::check(
        AgentNet { dest, mib },
        spec.agent_pkg,
        spec.netdest.as_ref(),
        spec.net_mib,
    )
}

#[test]
fn a_manifests_net_within_its_line_is_the_agents_own() {
    let line = spec(&format!("{CEILING} net_mib=64"));
    let dest = check(&line, "proto:tcp,ports:443,hosts:api.kai.test", 10).unwrap();
    assert_eq!(dest.hosts, ["api.kai.test"]);
    assert!(dest.within(line.netdest.as_ref().unwrap()));
    assert_ne!(
        Some(&dest),
        line.netdest.as_ref(),
        "the manifest's, not the line's"
    );
    // Up to the line's own bytes a day.
    assert!(check(&line, "proto:tcp,ports:443,hosts:kai.test", 64).is_ok());
}

#[test]
fn the_bytes_a_day_are_held_to_the_line_and_never_past_512() {
    assert_eq!(agentnet::ceiling(None), 512);
    assert_eq!(agentnet::ceiling(Some(64)), 64);
    assert_eq!(agentnet::ceiling(Some(512)), 512);
    // `net_mib=` cannot be over 512, but the ceiling holds even if it were.
    assert_eq!(agentnet::ceiling(Some(10_000)), 512);
    let dest = "proto:tcp,ports:443,hosts:kai.test";
    let capped = spec(&format!("{CEILING} net_mib=64"));
    assert_eq!(
        check(&capped, dest, 65),
        Err(Refused::Budget {
            asked: 65,
            most: 64
        })
    );
    // With no `net_mib=`, the most is 512, not the default 10.
    let open = spec(CEILING);
    assert_eq!(open.net_mib, None);
    assert!(check(&open, dest, 512).is_ok());
    assert!(check(&open, dest, 11).is_ok());
    assert_eq!(
        check(&open, dest, 513),
        Err(Refused::Budget {
            asked: 513,
            most: 512
        })
    );
    assert_eq!(
        check(&open, dest, 0),
        Err(Refused::Budget {
            asked: 0,
            most: 512
        })
    );
    assert_eq!(
        check(&open, dest, u32::MAX),
        Err(Refused::Budget {
            asked: u32::MAX,
            most: 512
        })
    );
}

/// Each refusal, as a supervisor that is wrong or compromised might pass it.
#[test]
fn a_net_past_the_line_is_refused_whatever_the_supervisor_says() {
    let line = spec(CEILING);
    let wider = [
        // Another port, another host, a parent of the line's host.
        "proto:tcp,ports:80,hosts:kai.test",
        "proto:tcp,ports:443,hosts:other.test",
        "proto:tcp,ports:443,hosts:test",
        "proto:tcp,ports:any,hosts:kai.test",
        "proto:udp,ports:443,hosts:kai.test",
        // A literal address the line does not name.
        "proto:tcp,addrs:10.0.2.2,ports:443,hosts:kai.test",
    ];
    for dest in wider {
        assert!(check(&line, dest, 1).is_err(), "{dest}");
    }
    assert_eq!(
        check(&line, "proto:tcp,ports:443,hosts:other.test", 1),
        Err(Refused::Wider)
    );
    assert_eq!(
        check(&line, "proto:tcp,ports:443,hosts:any", 1),
        Err(Refused::AnyHost)
    );
    assert!(matches!(
        check(&line, "proto:tcp,ports:443,hosts:", 1),
        Err(Refused::Unreadable(_))
    ));
    assert!(matches!(
        check(&line, "nonsense", 1),
        Err(Refused::Unreadable(_))
    ));
    // A line with no `netdest=` has no ceiling to hold it within.
    assert_eq!(
        check(&spec(""), "proto:tcp,ports:443,hosts:kai.test", 1),
        Err(Refused::NoCeiling)
    );
    // Only an agent=pkg line takes one.
    let plan = parse_plan(&format!("{BASE}\nnotes caps=net {CEILING}"));
    let notes = plan.services.iter().find(|s| s.name == "notes").unwrap();
    assert_eq!(
        check(notes, "proto:tcp,ports:443,hosts:kai.test", 1),
        Err(Refused::NotPackagedLine)
    );
}

/// Q5: a shared suffix is anyone's, so no agent's network names one, even
/// under a line that would cover it.
#[test]
fn a_shared_suffix_is_refused_under_any_line() {
    let line = spec("netdest=proto:tcp,ports:443,hosts:github.io+co.uk+me.github.io");
    for host in ["github.io", "co.uk", "GitHub.IO"] {
        let dest = format!("proto:tcp,ports:443,hosts:{host}");
        assert!(
            matches!(check(&line, &dest, 1), Err(Refused::Shared(_))),
            "{host}"
        );
    }
    // A top-level domain, or a spelling with a trailing dot: refused too.
    for host in ["com", "github.io.", "co.uk."] {
        let dest = format!("proto:tcp,ports:443,hosts:{host}");
        assert!(check(&line, &dest, 1).is_err(), "{host}");
    }
    // One party's site under a shared suffix is not shared.
    assert!(check(&line, "proto:tcp,ports:443,hosts:me.github.io", 1).is_ok());
}

#[test]
fn the_net_reads_back_as_written_and_nothing_else() {
    let net = AgentNet {
        dest: "proto:tcp,ports:443,hosts:kai.test",
        mib: 10,
    };
    assert_eq!(net.encode(), "proto:tcp,ports:443,hosts:kai.test 10");
    assert_eq!(AgentNet::parse(&net.encode()), Some(net));
    for bad in [
        "",
        "proto:tcp,ports:443,hosts:kai.test",
        "proto:tcp,ports:443,hosts:kai.test 010",
        "proto:tcp,ports:443,hosts:kai.test +10",
        "proto:tcp,ports:443,hosts:kai.test 10m",
        "proto:tcp,ports:443,hosts:kai.test 10 more",
        "proto:tcp,ports:443,hosts:kai.test  10",
        "proto:tcp,ports:443,hosts:kai.test 99999999999",
    ] {
        assert_eq!(AgentNet::parse(bad), None, "{bad:?}");
    }
}

/// `installed-agent` carries the network beside the badge; the supervisor
/// keeps it only within the line, and a run takes the badge's own.
#[test]
fn the_net_rides_with_the_badge_and_is_held_to_the_line() {
    let line = spec(&format!("{CEILING} net_mib=64"));
    let text = "installed-agent helper badge=7 net=proto:tcp,ports:443,hosts:kai.test mib=10";
    let installed = InstalledAgent::parse(text).unwrap();
    assert_eq!(installed.encode(), text);
    assert_eq!(
        installed.net,
        Some(AgentNet {
            dest: "proto:tcp,ports:443,hosts:kai.test",
            mib: 10
        })
    );
    for bad in [
        "installed-agent helper badge=7 net=proto:tcp,ports:443,hosts:kai.test",
        "installed-agent helper badge=7 mib=10 net=proto:tcp,ports:443,hosts:kai.test",
        "installed-agent helper badge=7 net=proto:tcp,ports:443,hosts:kai.test mib=x",
        "installed-agent helper badge=7 net=a mib=1 more",
    ] {
        assert_eq!(InstalledAgent::parse(bad), None, "{bad}");
    }
    let mut seen = Seen::default();
    seen.install(installed, &line).unwrap();
    assert_eq!(
        seen.net("helper", 7),
        Some("proto:tcp,ports:443,hosts:kai.test 10")
    );
    // Wider than the line, or past its bytes: refused, and the badge's
    // network stays as it was.
    for wide in [
        "installed-agent helper badge=8 net=proto:tcp,ports:443,hosts:other.test mib=10",
        "installed-agent helper badge=8 net=proto:tcp,ports:443,hosts:kai.test mib=65",
        "installed-agent helper badge=8 net=proto:tcp,ports:443,hosts:github.io mib=1",
    ] {
        let wide = InstalledAgent::parse(wide).unwrap();
        assert_eq!(seen.install(wide, &line), Err(AGENT_NET_REFUSED));
    }
    assert!(!seen.holds("helper", 8));
    assert!(seen.holds("helper", 7));
    // `net none`: the badge runs with no network.
    let none = InstalledAgent::parse("installed-agent helper badge=9").unwrap();
    seen.install(none, &line).unwrap();
    assert_eq!(seen.net("helper", 9), None);
    assert_eq!(seen.net("helper", 7), None, "only the newest badge runs");
}

/// A remove withdraws the version and the agent ends with its handle; an
/// undo of the remove is a new `installed-agent` and `run`, held to the line
/// again, and a restarted supervisor keeps what it saved.
#[test]
fn a_remove_and_its_undo_go_through_the_same_check() {
    let line = spec(&format!("{CEILING} net_mib=64"));
    let mut seen = Seen::default();
    let first = "installed-agent helper badge=7 net=proto:tcp,ports:443,hosts:kai.test mib=10";
    seen.install(InstalledAgent::parse(first).unwrap(), &line)
        .unwrap();
    let mut record = Record::new("helper");
    record.version = Some("p-0a1b2c3d4e5f".into());
    record.agent = Some(7);
    record.net = seen.net("helper", 7).map(ToString::to_string);
    // Saved and restored with the badge.
    let restored = decode(encode(core::slice::from_ref(&record)).as_bytes());
    assert_eq!(restored, [record.clone()]);
    let again = Seen::restore(&restored);
    assert_eq!(
        again.net("helper", 7),
        Some("proto:tcp,ports:443,hosts:kai.test 10")
    );
    // The remove: the version goes, so nothing runs it, nor its network.
    record.version = None;
    // The undo comes back through `installed-agent`: a wider network than
    // the line's is refused there, as at the first install.
    let wider = "installed-agent helper badge=7 net=proto:tcp,ports:443,hosts:other.test mib=10";
    assert_eq!(
        seen.install(InstalledAgent::parse(wider).unwrap(), &line),
        Err(AGENT_NET_REFUSED)
    );
    seen.install(InstalledAgent::parse(first).unwrap(), &line)
        .unwrap();
    assert_eq!(
        seen.net("helper", 7),
        Some("proto:tcp,ports:443,hosts:kai.test 10")
    );
}

/// A state saved before 1.8's networks still reads, with none.
#[test]
fn a_state_from_before_the_net_reads_with_none() {
    let old = "supervisor-state 7\nhelper 0 0 0 0 0 0 0 p-0a1b2c3d4e5f 7 10";
    let records = decode(old.as_bytes());
    assert_eq!(records.len(), 1);
    assert_eq!((records[0].agent, &records[0].net), (Some(7), &None));
    assert_eq!(records[0].recent, [10]);
    // A damaged network drops its line.
    let bad = "supervisor-state 8\nhelper 0 0 0 0 0 0 0 p-0a1b2c3d4e5f 7 kai.test 01";
    assert!(decode(bad.as_bytes()).is_empty());
}

/// A built-in agent's own `netdest=` is counted at 10 MiB a day unless its
/// line says; Kai's, the person's own, is not.
#[test]
fn a_built_in_agents_netdest_is_counted_and_kais_is_not() {
    let goals = parse_plan(&format!(
        "{BASE}\ngoals caps=call uses=llm agent=goals netdest=proto:tcp,ports:443,hosts:kai.test"
    ));
    assert_eq!(goals.errors, Vec::<String>::new());
    assert_eq!(
        goals.grants("goals", "goals").unwrap().net_mib,
        Some(agentnet::DEFAULT_MIB)
    );
    let said = parse_plan(&format!(
        "{BASE}\ngoals caps=call uses=llm agent=goals netdest=proto:tcp,ports:443,hosts:kai.test net_mib=3"
    ));
    assert_eq!(said.grants("goals", "goals").unwrap().net_mib, Some(3));
    let shell = parse_plan(
        "llm caps=serve\nshell caps=call uses=llm agent=kai netdest=proto:tcp,ports:443,hosts:kai.test",
    );
    assert_eq!(shell.errors, Vec::<String>::new());
    assert_eq!(shell.grants("shell", "shell").unwrap().net_mib, None);
}

/// What SPAWN gives the line: an agent=pkg line's own `netdest=` is only
/// its ceiling, so `net none` (or a caller from before 1.8) gets no
/// `NetDest` at all; another line keeps its own and takes none passed.
#[test]
fn net_none_under_a_line_with_a_netdest_gets_no_netdest() {
    let plan = parse_plan(&format!("{BASE}\n{AGENT} {CEILING} net_mib=64"));
    let line = plan.grants("helper", "comphost").unwrap();
    assert!(line.netdest.is_some() && line.net_mib == Some(64));
    let mut none = line.clone();
    agentnet::grant(&mut none, None).unwrap();
    assert_eq!((none.netdest, none.net_mib), (None, None));
    let mut some = line.clone();
    let net = AgentNet {
        dest: "proto:tcp,ports:443,hosts:kai.test",
        mib: 1,
    };
    agentnet::grant(&mut some, Some(net)).unwrap();
    assert_eq!(some.netdest, netdest::Dest::parse(net.dest).ok());
    assert_eq!(some.net_mib, Some(1));
    // A refused network changes nothing the caller could use.
    let mut wide = line.clone();
    let other = AgentNet {
        dest: "proto:tcp,ports:443,hosts:other.test",
        mib: 1,
    };
    assert_eq!(agentnet::grant(&mut wide, Some(other)), Err(Refused::Wider));
    // Another line keeps its own, and takes none passed.
    let plan = parse_plan(&format!("{BASE}\nnotes caps=net {CEILING} net_mib=5"));
    let mut notes = plan.grants("notes", "notes").unwrap();
    agentnet::grant(&mut notes, None).unwrap();
    assert!(notes.netdest.is_some() && notes.net_mib == Some(5));
    assert_eq!(
        agentnet::grant(&mut notes, Some(net)),
        Err(Refused::NotPackagedLine)
    );
}

/// r261: the shell's card waits on `may-run-agent`, which holds the
/// manifest's network to the line before anything is asked.
#[test]
fn may_run_agent_holds_the_manifests_net_to_the_line() {
    let plan = parse_plan(&format!("{BASE}\n{AGENT} {CEILING} net_mib=64"));
    assert_eq!(plan.errors, Vec::<String>::new());
    let pids = [None, None, Some(11), None];
    let held: Vec<(&ServiceSpec, Option<u64>)> = plan.services.iter().zip(pids).collect();
    let text = "may-run-agent helper net=proto:tcp,ports:443,hosts:kai.test mib=10";
    let (name, net) = parse_may_run_agent(text).unwrap();
    assert_eq!(encode_may_run_agent(name, net), text);
    assert_eq!(may_run_agent(name, net, &held, 11), Ok(()));
    for wide in [
        "may-run-agent helper net=proto:tcp,ports:443,hosts:other.test mib=10",
        "may-run-agent helper net=proto:tcp,ports:443,hosts:kai.test mib=65",
        "may-run-agent helper net=proto:tcp,ports:443,hosts:github.io mib=1",
    ] {
        let (name, net) = parse_may_run_agent(wide).unwrap();
        assert_eq!(
            may_run_agent(name, net, &held, 11),
            Err(AGENT_NET_REFUSED),
            "{wide}"
        );
    }
    for bad in [
        "may-run-agent helper net=proto:tcp,ports:443,hosts:kai.test",
        "may-run-agent helper net=proto:tcp,ports:443,hosts:kai.test mib=10 more",
        "may-run-agent helper mib=10 net=proto:tcp,ports:443,hosts:kai.test",
        "may-run-agent  helper",
    ] {
        assert_eq!(parse_may_run_agent(bad), None, "{bad}");
    }
}

/// r261: the networks the supervisor keeps fit its saved state, so a later
/// remove can still be saved: past [`MAX_NETS`] an install is refused.
#[test]
fn the_nets_kept_fit_the_saved_state() {
    let line = spec("netdest=proto:tcp,ports:443,hosts:example.org");
    let host = |line: usize, n: usize| format!("{}{line}x{n}.example.org", "a".repeat(56));
    let net = |line: usize| {
        let hosts: Vec<String> = (0..8).map(|n| host(line, n)).collect();
        format!("proto:tcp,ports:443,hosts:{}", hosts.join("+"))
    };
    let mut seen = Seen::default();
    let mut records = Vec::new();
    let mut refused = None;
    for at in 0..MAX_SEEN {
        let name = format!("agent{at}");
        let dest = net(at);
        let installed = InstalledAgent {
            name: &name,
            badge: 5 + at as u64,
            net: Some(AgentNet {
                dest: &dest,
                mib: 512,
            }),
        };
        match seen.install(installed, &line) {
            Ok(()) => {
                let mut record = Record::new(&name);
                record.version = Some("p-0a1b2c3d4e5f".into());
                record.agent = Some(5 + at as u64);
                record.recent = vec![3_600_000, 3_660_000];
                record.net = seen.net(&name, 5 + at as u64).map(ToString::to_string);
                records.push(record);
            }
            Err(why) => {
                refused = Some((at, why));
                break;
            }
        }
    }
    let (at, why) = refused.expect("an install past the most is refused");
    assert_eq!(why, AGENT_NETS_FULL);
    assert!(at > 5, "{at}");
    // Those kept, with every other line of a 64-line plan, each with a
    // pid, a start time and two recent restarts, fit the state.
    for n in records.len()..64 {
        let mut record = Record::new(&format!("service-{n:02}"));
        (record.pid, record.started_ms, record.restarts) = (1000 + n as u64, 86_400_000, 12);
        record.recent = vec![3_600_000, 3_660_000];
        records.push(record);
    }
    assert!(encode(&records).len() <= kabi::MAX_STATE);
    // A line installed again replaces its own network, counted once.
    let again = net(0);
    let installed = InstalledAgent {
        name: "agent0",
        badge: 4000,
        net: Some(AgentNet {
            dest: &again,
            mib: 1,
        }),
    };
    assert_eq!(seen.install(installed, &line), Ok(()));
}
