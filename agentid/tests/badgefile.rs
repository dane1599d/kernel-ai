//! `kai-agents 1` and a roster that resumes from it (agents plan P4a, r229's
//! follow-up; P4c-1): a shell that restarts mints no badge this boot already
//! gave, and gives each saved agent its own badge back.

use agentid::badgefile::{File, HEADER, Saved, format, parse};
use agentid::{FIRST_PACKAGED, InstallError, MAX_PACKAGED, Roster};
use kaiagent::Manifest;

fn manifest(id: &str) -> Manifest {
    let text = format!(
        "kai-app 1\nid {id}\nabi 1.0\nagent 1\nclass background\n\
         model tokens/day=50000 kv=1024 pool=64m\nactions fs_list\nmemory none\nnet none\n"
    );
    Manifest::parse(&text).unwrap()
}

fn next(next: u32) -> File {
    File {
        next,
        agents: Vec::new(),
    }
}

fn saved(badge: u32, name: &str) -> Saved {
    Saved {
        badge,
        name: name.into(),
        sha: [badge as u8; 32],
    }
}

const SHA: &str = "0505050505050505050505050505050505050505050505050505050505050505";

#[test]
fn a_saved_file_reads_back() {
    for n in [FIRST_PACKAGED, 6, 4_000, u32::MAX] {
        assert_eq!(parse(&format(&next(n))), Ok(next(n)));
    }
    let file = File {
        next: 9,
        agents: vec![saved(5, "notes"), saved(8, "mail")],
    };
    let text = format(&file);
    assert_eq!(
        text,
        format!(
            "{HEADER}\nnext 9\nagent 5 notes {SHA}\nagent 8 mail {}\n",
            "08".repeat(32)
        )
    );
    assert_eq!(parse(&text), Ok(file));
}

#[test]
fn a_file_out_of_shape_is_refused_whole() {
    let bad = [
        String::new(),
        String::from("next 6\n"),
        String::from("kai-agents 2\nnext 6\n"),
        format!("{HEADER}\n"),
        format!("{HEADER}\nnext 6\nnext 7\n"),
        format!("{HEADER}\nnext +6\n"),
        format!("{HEADER}\nnext 06\n"),
        format!("{HEADER}\nnext \n"),
        format!("{HEADER}\nnext 6 \n"),
        format!("{HEADER}\nnext 4294967296\n"),
        format!("{HEADER}\nnext {}\n", FIRST_PACKAGED - 1),
        format!("{HEADER}\nnext 0\n"),
        format!("{HEADER}\r\nnext 6\n"),
        // Agent lines: shape, badges, names and hashes.
        format!("{HEADER}\nnext 6\nagent 5 notes\n"),
        format!("{HEADER}\nnext 6\nagent 5 notes {SHA} x\n"),
        format!("{HEADER}\nnext 6\nagent 05 notes {SHA}\n"),
        format!("{HEADER}\nnext 6\nagent 4 notes {SHA}\n"),
        format!("{HEADER}\nnext 6\nagent 6 notes {SHA}\n"),
        format!("{HEADER}\nnext 9\nagent 7 notes {SHA}\nagent 6 mail {SHA}\n"),
        format!("{HEADER}\nnext 9\nagent 6 notes {SHA}\nagent 6 mail {SHA}\n"),
        format!("{HEADER}\nnext 9\nagent 6 notes {SHA}\nagent 7 notes {SHA}\n"),
        format!("{HEADER}\nnext 6\nagent 5 No/tes {SHA}\n"),
        format!("{HEADER}\nnext 6\nagent 5 kai {SHA}\n"),
        format!(
            "{HEADER}\nnext 6\nagent 5 notes {}\n",
            "ab".repeat(32).to_uppercase()
        ),
        format!("{HEADER}\nnext 6\nagent 5 notes {}\n", &SHA[1..]),
        format!("{HEADER}\nnext 6\n\nagent 5 notes {SHA}\n"),
    ];
    for text in &bad {
        assert!(parse(text).is_err(), "{text:?} was taken");
    }
    let mut full = format!("{HEADER}\nnext 100\n");
    for n in 0..=MAX_PACKAGED as u32 {
        full.push_str(&format!("agent {} a{n} {SHA}\n", FIRST_PACKAGED + n));
    }
    assert!(parse(&full).is_err(), "more agents than the roster holds");
}

/// r229: a roster made again, as a restarted shell makes it, and resumed from
/// the saved next, mints the badge after the last one handed out, not the first.
#[test]
fn a_resumed_roster_mints_no_badge_twice() {
    let mut first = Roster::new();
    let given = first.install(manifest("notes")).unwrap().badge();
    let saved = format(&next(first.next_badge()));
    let mut again = Roster::new();
    again.resume_at(parse(&saved).unwrap().next);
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

/// P4c-1: a saved agent gets its own badge back, only one this roster minted
/// (packaged, below next) that no live agent holds, and minting goes on past it.
#[test]
fn a_restored_agent_has_its_badge_back_and_no_other() {
    let mut roster = Roster::new();
    roster.resume_at(9);
    let id = roster.restore(6, manifest("notes")).unwrap();
    assert_eq!(id.badge(), 6);
    assert_eq!(roster.by_name("notes").map(|a| a.id()), Some(id));
    assert!(roster.caller(6).is_ok());
    for badge in [1, 4, 9, 10, u32::MAX] {
        assert_eq!(
            roster.restore(badge, manifest("mail")),
            Err(InstallError::NotMinted),
            "{badge}"
        );
    }
    assert_eq!(
        roster.restore(6, manifest("mail")),
        Err(InstallError::NotMinted)
    );
    assert!(matches!(
        roster.restore(7, manifest("notes")),
        Err(InstallError::Taken(_))
    ));
    assert_eq!(roster.install(manifest("todo")).unwrap().badge(), 9);
}
