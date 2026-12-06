//! The bodies of `supervise`'s state fuzz targets (plan P6 G26), which
//! `supervise/tests/hostile.rs` also runs over hostile mutations
//! (`testkit/hostile.rs`), the way `fuzz/harness.rs` serves its targets: a
//! later `fuzz/fuzz_targets/supervise_state.rs` includes this file by `#[path]`
//! and calls one of these with libFuzzer's input. Each must return for any
//! input, and only a bug in `supervise` may panic. [`keep_request`] reads
//! `kabi::MAX_NAME`, so that target needs `kabi` as well as `supervise`.
//!
//! What each holds: the supervisor's saved state, a `keep` request, a
//! `profile` request and its `ok` answer are read so that damaged bytes give
//! nothing (or an error), never a panic, and never more than their text says:
//! whatever is taken is exactly what its own encoding writes back.

#![allow(dead_code)]

use supervise::profile::{self, Set};
use supervise::{Record, decode, encode, keep};

/// The pid a `profile` answer is read for.
pub const ANSWER_PID: u64 = 31;

/// The saved state a supervisor reads at start (`supervise::decode`). A
/// damaged region gives fewer records, never a panic, and never a record its
/// text does not say: each record is tied back, field by field, to its own
/// line, read here by the state's layout for each version ([`expected`]), so
/// a decode that set `keep` or `stopped` from a v3 or v4 line, took a flag
/// from any word but `1`, or kept a line with a bad number, fails.
pub fn supervisor_state(data: &[u8]) {
    let records = decode(data);
    let Ok(text) = core::str::from_utf8(data) else {
        assert!(records.is_empty(), "records from bytes that are not UTF-8");
        return;
    };
    assert_eq!(records, expected(text), "{text:?}");
    for record in &records {
        assert!(!record.name.is_empty(), "{text:?}");
        assert!(!record.name.contains(char::is_whitespace), "{text:?}");
    }
    let again = encode(&records);
    assert_eq!(decode(again.as_bytes()), records, "{text:?}");
}

/// The records `text` says, line by line, from the layout of each version:
///
/// - `supervisor-state 8`: as 7, with the packaged agent's network after
///   the badge, two words: `- -`, or a destination and its MiB a day (digits,
///   no leading zero, within `u32`);
/// - `supervisor-state 7`: as 6, with the packaged agent's badge (`-`, or
///   digits at least 5) after the version;
/// - `supervisor-state 6`: name, restarts, quick failures, gave up, stopped,
///   keep, pid, started, the package version (`-` or `p-` and 12 lower-case
///   hex digits), then the recent restarts;
/// - `supervisor-state 5`: the same without the version;
/// - `supervisor-state 4`: the same without keep;
/// - `supervisor-state 3`: the same without stopped or keep.
///
/// A flag is set only by the word `1`. A line with a word missing, a number
/// that is not all digits (a sign too) or past `u64::MAX`, or a version that
/// is not a label is left out; a state with another first line has none.
pub fn expected(text: &str) -> Vec<Record> {
    let mut lines = text.lines();
    let (stopped_at, keep_at, version_at, agent_at, net_at) = match lines.next() {
        Some("supervisor-state 8") => (Some(4), Some(5), Some(8), Some(9), Some(10)),
        Some("supervisor-state 7") => (Some(4), Some(5), Some(8), Some(9), None),
        Some("supervisor-state 6") => (Some(4), Some(5), Some(8), None, None),
        Some("supervisor-state 5") => (Some(4), Some(5), None, None, None),
        Some("supervisor-state 4") => (Some(4), None, None, None, None),
        Some("supervisor-state 3") => (None, None, None, None, None),
        _ => return Vec::new(),
    };
    let flags = usize::from(stopped_at.is_some()) + usize::from(keep_at.is_some());
    let (pid_at, started_at) = (4 + flags, 5 + flags);
    let fixed = 6
        + flags
        + usize::from(version_at.is_some())
        + usize::from(agent_at.is_some())
        + 2 * usize::from(net_at.is_some());
    let is_net = |i: usize| net_at.is_some_and(|at| i == at || i == at + 1);
    let mut out = Vec::new();
    'lines: for line in lines {
        let words: Vec<&str> = line.split_whitespace().collect();
        if words.len() < fixed {
            continue;
        }
        let mut numbers = Vec::new();
        for (i, word) in words.iter().enumerate() {
            let flag = i == 3 || Some(i) == stopped_at || Some(i) == keep_at;
            if i == 0 || flag || Some(i) == version_at || Some(i) == agent_at || is_net(i) {
                continue;
            }
            match number(word) {
                Some(n) => numbers.push((i, n)),
                None => continue 'lines,
            }
        }
        let version = match version_at.map(|i| words[i]) {
            None | Some("-") => None,
            Some(label) if is_label(label) => Some(label.to_string()),
            Some(_) => continue,
        };
        let agent = match agent_at.map(|i| words[i]) {
            None | Some("-") => None,
            Some(word) => match number(word).filter(|b| *b >= 5 && *b <= u64::from(u32::MAX)) {
                Some(badge) => Some(badge),
                None => continue,
            },
        };
        let net = match net_at.map(|i| (words[i], words[i + 1])) {
            None | Some(("-", "-")) => None,
            Some((dest, mib)) => {
                let plain = !mib.starts_with('0') || mib == "0";
                match number(mib).filter(|n| plain && *n <= u64::from(u32::MAX)) {
                    Some(_) => Some(format!("{dest} {mib}")),
                    None => continue,
                }
            }
        };
        let number = |i: usize| numbers.iter().find(|(at, _)| *at == i).unwrap().1;
        let flag = |at: Option<usize>| at.is_some_and(|i| words[i] == "1");
        out.push(Record {
            name: words[0].to_string(),
            restarts: number(1),
            quick_failures: number(2),
            gave_up: words[3] == "1",
            stopped: flag(stopped_at),
            keep: flag(keep_at),
            pid: number(pid_at),
            started_ms: number(started_at),
            recent: (fixed..words.len()).map(number).collect(),
            version,
            agent,
            net,
        });
    }
    out
}

/// A saved number, read digit by digit here rather than with `str::parse`
/// as `decode` reads it, so a quirk both would share is seen: one or more
/// ASCII digits (no sign), at most `u64::MAX`.
fn number(word: &str) -> Option<u64> {
    if word.is_empty() {
        return None;
    }
    word.bytes().try_fold(0u64, |n, b| {
        let digit = b.checked_sub(b'0').filter(|d| *d <= 9)?;
        n.checked_mul(10)?.checked_add(u64::from(digit))
    })
}

/// A package version's label, read here rather than with `kabi`'s own check
/// so a change to that check is seen: `p-` and 12 lower-case hex digits.
fn is_label(word: &str) -> bool {
    word.strip_prefix("p-").is_some_and(|hex| {
        hex.len() == 12 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// `keep <name> on|off`: taken only as its three words, with a valid name, and
/// its encoding reads back as the same switch.
pub fn keep_request(data: &[u8]) {
    let Ok(text) = core::str::from_utf8(data) else {
        return;
    };
    let Some((name, on)) = keep::parse(text) else {
        return;
    };
    let words: Vec<&str> = text.split_whitespace().collect();
    assert_eq!(
        words,
        ["keep", name, if on { "on" } else { "off" }],
        "{text:?}"
    );
    assert!(name.len() <= kabi::MAX_NAME, "{text:?}");
    assert!(
        name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
        "{text:?}"
    );
    assert_eq!(keep::parse(&keep::encode(name, on)), Some((name, on)));
}

/// `profile <pid> <class> <pages|-> [cap]`: a request taken is one of the two
/// classes, and is exactly its own encoding, so no other spelling of a pid or
/// a quota reaches the kernel.
pub fn profile_request(data: &[u8]) {
    let Ok(text) = core::str::from_utf8(data) else {
        return;
    };
    let Some(set) = Set::parse(text) else {
        return;
    };
    assert!(set.class <= 1, "{text:?}");
    assert_eq!(set.encode().as_deref(), Some(text), "{text:?}");
}

/// The supervisor's `ok <class> <pages|->` answer, read back for an undo: for
/// the pid asked about, never `cap`, one of the two classes, and exactly its
/// own encoding. An `err` or a damaged answer is an error, never a panic.
pub fn profile_answer(data: &[u8]) {
    let Ok(text) = core::str::from_utf8(data) else {
        return;
    };
    let Ok(before) = profile::parse_before(ANSWER_PID, text) else {
        return;
    };
    assert_eq!(before.pid, ANSWER_PID, "{text:?}");
    assert!(!before.cap && before.class <= 1, "{text:?}");
    assert_eq!(profile::encode_before(before), text, "{text:?}");
}

/// Samples for the hostile runs: saved states of every version still read.
pub fn state_samples() -> Vec<Vec<u8>> {
    let mut shell = Record::new("shell");
    shell.restarts = 3;
    shell.quick_failures = 1;
    shell.recent = vec![1_000, 2_500, 90_000];
    shell.pid = 12;
    shell.started_ms = 90_001;
    let mut notes = Record::new("notes");
    notes.stopped = true;
    notes.keep = true;
    let mut net = Record::new("net-0");
    net.gave_up = true;
    let mut agent = Record::new("agentfix");
    agent.version = Some("p-0a1b2c3d4e5f".into());
    agent.agent = Some(9);
    agent.net = Some("proto:tcp,ports:443,hosts:kai.test 1".into());
    vec![
        encode(&[shell, notes, net, agent]).into_bytes(),
        b"supervisor-state 7\nagentfix 0 0 0 0 0 0 0 p-0a1b2c3d4e5f 9 10".to_vec(),
        b"supervisor-state 4\nshell 3 1 0 1 12 90001 1000 2500\nfs 0 0 0 0 0 0".to_vec(),
        b"supervisor-state 3\nshell 3 1 1 12 90001 1000\nfs 0 0 0 0 0".to_vec(),
    ]
}
