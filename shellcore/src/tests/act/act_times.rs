//! The latency case's line (`kabi::plan::ACT_TIMES`): where a request's time
//! went in the shell before llm saw it, in times alone; a person's shell, which
//! never has the word, logs none and reads no clock for it.

use super::*;

fn times(host: &FakeHost) -> Vec<String> {
    host.audit
        .borrow()
        .iter()
        .filter(|line| line.starts_with("act ") && line.contains(" to llm "))
        .cloned()
        .collect()
}

#[test]
fn the_latency_cases_shell_logs_each_calls_way_to_llm_in_times_alone() {
    let (host, mut shell) = with_calls(vec![call(RR)]);
    shell.log_act_times(true);
    host.step_ns.set(2_000_000);
    let reply = shell.eval("switch to round robin");
    assert_eq!(
        reply,
        ok("Done: policy round-robin (was interactive). undo")
    );
    let lines = times(&host);
    assert_eq!(lines.len(), 1, "{lines:?}");
    let line = &lines[0];
    assert!(
        line.contains(" us after the line came: ")
            && line.contains(" us before try_act, state_for ")
            && line.contains(" us, apps::wire ")
            && line.contains(" us, host.state "),
        "{line}"
    );
    // Every mark is a later read of the clock, each 2 ms on.
    assert!(!line.contains(" to llm 0 us "), "{line}");
    for word in ["switch", "round", "robin"] {
        assert!(!line.contains(word), "{line}");
    }
}

#[test]
fn a_persons_shell_logs_no_times_and_reads_no_clock_for_them() {
    let (host, mut shell) = with_calls(vec![call(RR)]);
    let before = host.clock.get();
    let off = shell.act_clock();
    assert_eq!((off, host.clock.get()), (0, before));
    shell.eval("switch to round robin");
    assert!(times(&host).is_empty());
}
