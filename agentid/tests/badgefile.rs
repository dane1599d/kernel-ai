//! `kai-agents 1` and a roster that resumes from it (agents plan P4a, r229's
//! follow-up): a shell that restarts mints no badge this boot already gave.

use agentid::badgefile::{HEADER, format, parse};
use agentid::{FIRST_PACKAGED, Roster};
use kaiagent::Manifest;

fn manifest(id: &str) -> Manifest {
    let text = format!(
        "kai-app 1\nid {id}\nabi 1.0\nagent 1\nclass background\n\
         model tokens/day=50000 kv=1024 pool=64m\nactions fs_list\nmemory none\nnet none\n"
    );
    Manifest::parse(&text).unwrap()
}

#[test]
fn a_saved_next_reads_back() {
    for next in [FIRST_PACKAGED, 6, 4_000, u32::MAX] {
        assert_eq!(parse(&format(next)), Ok(next));
    }
}

#[test]
fn a_file_out_of_shape_is_refused_whole() {
    let bad = [
        String::new(),
        String::from("next 6\n"),
        String::from("kai-agents 2\nnext 6\n"),
        format!("{HEADER}\n"),
        format!("{HEADER}\nnext 6\nnext 7\n"),
        format!("{HEADER}\nnext 6\nagent 5 notes\n"),
        format!("{HEADER}\nnext +6\n"),
        format!("{HEADER}\nnext 06\n"),
        format!("{HEADER}\nnext \n"),
        format!("{HEADER}\nnext 6 \n"),
        format!("{HEADER}\nnext 4294967296\n"),
        format!("{HEADER}\nnext {}\n", FIRST_PACKAGED - 1),
        format!("{HEADER}\nnext 0\n"),
        format!("{HEADER}\r\nnext 6\n"),
    ];
    for text in &bad {
        assert!(parse(text).is_err(), "{text:?} was taken");
    }
}

/// r229: a roster made again, as a restarted shell makes it, and resumed from
/// the saved next, mints the badge after the last one handed out, not the first.
#[test]
fn a_resumed_roster_mints_no_badge_twice() {
    let mut first = Roster::new();
    let given = first.install(manifest("notes")).unwrap().badge();
    let saved = format(first.next_badge());
    let mut again = Roster::new();
    again.resume_at(parse(&saved).unwrap());
    let minted = again.install(manifest("mail")).unwrap().badge();
    assert_eq!(given, FIRST_PACKAGED);
    assert_eq!(minted, given + 1);
}

#[test]
fn resuming_never_goes_back() {
    let mut roster = Roster::new();
    roster.install(manifest("notes")).unwrap();
    roster.install(manifest("mail")).unwrap();
    roster.resume_at(FIRST_PACKAGED);
    assert_eq!(roster.next_badge(), FIRST_PACKAGED + 2);
    assert_eq!(
        roster.install(manifest("todo")).unwrap().badge(),
        FIRST_PACKAGED + 2
    );
}
