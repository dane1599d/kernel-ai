//! A running app that does not answer `kai-actions 1` costs one wait, not one
//! on every Kai turn: asked once for each start, and asked again after a
//! restart (a new pid).

use super::act::with_calls;
use super::*;
use alloc::vec;

fn asked(host: &FakeHost, app: &str) -> usize {
    let requests = host.app_requests.borrow();
    requests.iter().filter(|(name, _)| name == app).count()
}

#[test]
fn an_app_that_times_out_is_asked_once_until_it_restarts() {
    let none = || Err(ActError::Unavailable(String::from("no model")));
    let (host, mut shell) = with_calls(vec![none(), none(), none(), none()]);
    host.lists_services.set(true);
    *host.services.borrow_mut() = vec![(String::from("agentfix"), true)];
    for _ in 0..3 {
        host.app_errors
            .borrow_mut()
            .push_back(String::from("timeout agentfix did not answer in time"));
    }
    shell.eval("add a note saying buy milk");
    shell.eval("add a note saying buy eggs");
    assert_eq!(
        asked(&host, "agentfix"),
        1,
        "asked again on the second turn"
    );
    // Started again: another pid, so asked again, once.
    *host.services.borrow_mut() = vec![
        (String::from("netd"), true),
        (String::from("agentfix"), true),
    ];
    shell.eval("add a note saying buy bread");
    shell.eval("add a note saying buy tea");
    assert_eq!(
        asked(&host, "agentfix"),
        2,
        "not asked once after a restart"
    );
}
