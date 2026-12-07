//! P5 task 14, `kai:agent@0.1.1`: which agent lines may reach the network
//! through `fetch`. Only an `agent=pkg` line with a `netdest=` ceiling takes
//! `net` and a route to `fetch`: its component's requests go on the record
//! its manifest names, whose hosts and bytes its install card showed (P5
//! plan question 10). A built-in agent's line never does, Kai's (the
//! person's shell) aside, and the search index's holds no network at all,
//! whatever is put on it (ADR 0013 §4).

use super::*;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

const BASE: &str =
    "llm caps=serve\nshell caps=serve\npkg caps=serve+call dir=pkg\nfetch caps=serve+net";
const CEILING: &str = "netdest=proto:tcp,ports:443,hosts:kai.test";

fn errors(line: &str) -> Vec<String> {
    parse_plan(&format!("{BASE}\n{line}")).errors
}

fn refused(line: &str, why: &str) {
    let errors = errors(line);
    assert!(errors.iter().any(|e| e.contains(why)), "{line}: {errors:?}");
}

#[test]
fn a_packaged_agent_with_a_ceiling_takes_net_and_fetch() {
    let line = format!(
        "helper program=comphost caps=serve+component+call+net uses=llm+shell+fetch start=pkg agent=pkg {CEILING}"
    );
    assert_eq!(errors(&line), Vec::<String>::new());
    let plan = parse_plan(&format!("{BASE}\n{line}"));
    let grants = plan.grants("helper", "comphost").unwrap();
    assert_eq!(grants.uses, ["llm", "shell", "fetch"]);
    assert!(grants.agent_pkg);
}

#[test]
fn a_packaged_agent_without_a_ceiling_takes_neither() {
    let why = "takes net and a route to fetch only with a netdest=";
    for more in [
        "caps=serve+component+call+net uses=llm+shell",
        "caps=serve+component+call uses=llm+shell+fetch",
    ] {
        refused(
            &format!("helper program=comphost {more} start=pkg agent=pkg"),
            why,
        );
    }
}

#[test]
fn a_built_in_agent_takes_no_net_and_no_route_to_fetch() {
    let why = "a built-in agent's line takes no net and no route to fetch";
    for line in [
        "goals caps=call+net uses=llm+shell agent=goals",
        "goals caps=call uses=llm+shell+fetch agent=goals",
        "maint caps=call+net uses=llm+shell agent=maint",
        "maint caps=call uses=llm+shell+fetch agent=maint",
    ] {
        refused(line, why);
        // Not even with a ceiling of its own.
        refused(&format!("{line} {CEILING}"), why);
    }
    // Kai's lines are the person's shell: they keep their route to fetch.
    for line in kabi::plan::SHELL_LINES {
        let text = format!(
            "llm caps=serve\ndesktop caps=serve\npkg caps=serve\nindex caps=serve\n{}\n{}",
            kabi::plan::CC,
            kabi::plan::with_updated(line, "")
        );
        assert_eq!(parse_plan(&text).errors, Vec::<String>::new(), "{line}");
    }
}

/// ADR 0013 §4: `search` holds no `NetDest` and never will. The index's line
/// gets no network even with `netdest=` on it, with or without its folders,
/// and neither does any line running `search`.
#[test]
fn the_index_gets_no_net_whatever_is_put_on_its_line() {
    let why = "takes no netdest=, net_mib=, net or state";
    for line in [
        format!("index program=search caps=call uses=llm agent=index {CEILING}"),
        format!("index program=search caps=call uses=llm agent=index dir=index {CEILING}"),
        format!("index program=search caps=call uses=llm agent=index {CEILING} net_mib=10"),
        String::from("index program=search caps=call+net uses=llm agent=index"),
        format!("search caps=call uses=llm {CEILING}"),
    ] {
        refused(&line, why);
    }
    // Its route to fetch is refused as a built-in agent's.
    refused(
        "index program=search caps=call uses=llm+fetch agent=index",
        "a built-in agent's line takes no net and no route to fetch",
    );
    // The index's own line, as kabi plans it, holds none.
    let plan = parse_plan(&format!("llm caps=serve\n{}", kabi::plan::INDEX));
    assert_eq!(plan.errors, Vec::<String>::new());
    let index = plan.services.iter().find(|s| s.name == "index").unwrap();
    assert!(index.netdest.is_none() && index.net_mib.is_none());
}

/// r268: comphost's agent mode sends its narrowed handles on route 2, so an
/// `agent=pkg` line that routes to `fetch` routes to it third.
#[test]
fn a_packaged_agents_route_to_fetch_is_its_third() {
    let line = |uses: &str| {
        format!(
            "helper program=comphost caps=serve+component+call+net uses={uses} start=pkg agent=pkg {CEILING}"
        )
    };
    assert_eq!(errors(&line("llm+shell+fetch")), Vec::<String>::new());
    let why = "routes to fetch third, after llm and shell";
    for uses in ["llm+shell+pkg+fetch", "fetch+llm+shell", "llm+fetch+shell"] {
        refused(&line(uses), why);
    }
}
