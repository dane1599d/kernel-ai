//! Maildir file names for writing imported messages: the unique-name rule
//! only (`<seconds>.M<micros>P<pid>Q<count>.<host>`), and the `:2,` flags
//! of a file in `cur`. Making the file in `tmp`, then linking it into `new`
//! or `cur`, is the caller's; no filesystem call is made here.
//!
//! A name is unique for one writer while its clock moves forward: `Q` counts
//! each name this [`Namer`] gave, so two in the same microsecond differ.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// Gives one writer's file names.
#[derive(Clone, Debug)]
pub struct Namer {
    pid: u64,
    host: String,
    count: u64,
}

impl Namer {
    /// A writer that is process `pid` on host `host`. In the host, `/` and
    /// `:` are written `\057` and `\072`, as the rule asks, and a control
    /// or `.` as `\NNN` too, so the name stays one path part of three
    /// fields; an empty host is `localhost`.
    pub fn new(pid: u64, host: &str) -> Self {
        let host = if host.is_empty() { "localhost" } else { host };
        let mut escaped = String::with_capacity(host.len());
        for c in host.chars() {
            match c {
                '/' | ':' | '.' | '\\' => escaped.push_str(&format!("\\{:03o}", u32::from(c))),
                c if c.is_control() => escaped.push_str(&format!("\\{:03o}", u32::from(c))),
                c => escaped.push(c),
            }
        }
        Namer {
            pid,
            host: escaped,
            count: 0,
        }
    }

    /// The next unique name, at `seconds` and `micros` past the epoch.
    pub fn next(&mut self, seconds: u64, micros: u32) -> String {
        self.count += 1;
        format!(
            "{seconds}.M{:06}P{}Q{}.{}",
            micros % 1_000_000,
            self.pid,
            self.count,
            self.host
        )
    }
}

/// A Maildir flag of a message in `cur`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Flag {
    /// `D`: a draft.
    Draft,
    /// `F`: flagged.
    Flagged,
    /// `P`: passed on (bounced or forwarded).
    Passed,
    /// `R`: replied to.
    Replied,
    /// `S`: seen.
    Seen,
    /// `T`: trashed.
    Trashed,
}

impl Flag {
    fn letter(self) -> char {
        match self {
            Flag::Draft => 'D',
            Flag::Flagged => 'F',
            Flag::Passed => 'P',
            Flag::Replied => 'R',
            Flag::Seen => 'S',
            Flag::Trashed => 'T',
        }
    }

    /// The flags an mbox message's `Status` and `X-Status` headers give:
    /// `R` read is seen; `A` answered is replied, `F` flagged, `T` a draft
    /// and `D` deleted is trashed.
    pub fn from_status(status: &str, x_status: &str) -> Vec<Flag> {
        let mut flags = Vec::new();
        if status.contains('R') {
            flags.push(Flag::Seen);
        }
        for (letter, flag) in [
            ('A', Flag::Replied),
            ('F', Flag::Flagged),
            ('T', Flag::Draft),
            ('D', Flag::Trashed),
        ] {
            if x_status.contains(letter) {
                flags.push(flag);
            }
        }
        flags.sort_unstable();
        flags.dedup();
        flags
    }
}

/// `name` with its `:2,` flags, in ASCII order, each once: the name of the
/// file in `cur`.
pub fn in_cur(name: &str, flags: &[Flag]) -> String {
    let mut flags = flags.to_vec();
    flags.sort_unstable();
    flags.dedup();
    let letters: String = flags.iter().map(|f| f.letter()).collect();
    format!("{name}:2,{letters}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_follow_the_unique_name_rule() {
        let mut namer = Namer::new(42, "kai");
        assert_eq!(namer.next(1_700_000_000, 7), "1700000000.M000007P42Q1.kai");
        assert_eq!(namer.next(1_700_000_000, 7), "1700000000.M000007P42Q2.kai");
        assert_eq!(
            namer.next(1_700_000_001, 2_000_003),
            "1700000001.M000003P42Q3.kai"
        );
    }

    #[test]
    fn the_host_cannot_add_a_field_or_a_path_part() {
        let mut namer = Namer::new(1, "a/b:c.d\\e\n");
        let name = namer.next(1, 0);
        assert_eq!(name, "1.M000000P1Q1.a\\057b\\072c\\056d\\134e\\012");
        assert_eq!(name.matches('.').count(), 2);
        assert!(!name.contains('/') && !name.contains(':'));
        assert!(Namer::new(1, "").next(1, 0).ends_with(".localhost"));
    }

    #[test]
    fn flags_are_sorted_once_after_2() {
        let name = in_cur("1.M0P1Q1.kai", &[Flag::Seen, Flag::Flagged, Flag::Seen]);
        assert_eq!(name, "1.M0P1Q1.kai:2,FS");
        assert_eq!(in_cur("x", &[]), "x:2,");
        assert_eq!(
            Flag::from_status("RO", "AF"),
            [Flag::Flagged, Flag::Replied, Flag::Seen]
        );
        assert_eq!(Flag::from_status("O", ""), []);
    }
}
