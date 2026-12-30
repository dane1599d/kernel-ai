//! The waits a case puts a limit on, each from one console line to a later one,
//! by the host's clock.

use super::console::says;
use std::io::Write;
use std::time::{Duration, Instant};

/// A wait a person sits through, and the longest it may take.
#[derive(Clone, Copy)]
pub struct Limit {
    pub what: &'static str,
    /// The line it starts on; `None` for QEMU's own start.
    pub from: Option<&'static str>,
    /// The next line that ends it.
    pub to: &'static str,
    pub most: Duration,
    /// The bytes moved meanwhile, to say the rate too; 0 for none.
    pub bytes: u64,
}

#[derive(Clone, Copy)]
enum Wait {
    Before,
    Since(Instant),
    Took(Duration),
}

/// A case's limits, and where each wait stands.
pub(super) struct Waits(Vec<(&'static Limit, Wait)>);

impl Waits {
    /// `limits`, with QEMU started at `start`.
    pub(super) fn new(limits: &'static [Limit], start: Instant) -> Self {
        let wait = |limit: &Limit| limit.from.map_or(Wait::Since(start), |_| Wait::Before);
        Self(limits.iter().map(|limit| (limit, wait(limit))).collect())
    }

    /// Reads a console line that came at `now`.
    pub(super) fn line(&mut self, line: &str, now: Instant) {
        for (limit, wait) in &mut self.0 {
            *wait = match *wait {
                Wait::Before if limit.from.is_some_and(|from| says(line, from)) => Wait::Since(now),
                Wait::Since(start) if says(line, limit.to) => Wait::Took(now - start),
                same => same,
            };
        }
    }

    /// A line for each wait, and those of them that went over or never ended.
    fn told(&self) -> (Vec<String>, Vec<String>) {
        let mut over = Vec::new();
        let lines = self.0.iter().map(|(limit, wait)| {
            let time = |took: Duration| match limit.bytes {
                0 => format!("{:.1} s", took.as_secs_f64()),
                bytes => {
                    let rate = bytes as f64 / 1e6 / took.as_secs_f64();
                    format!("{:.1} s, {rate:.1} MB/s", took.as_secs_f64())
                }
            };
            let (took, kept) = match *wait {
                Wait::Before => (String::from("never began"), false),
                Wait::Since(_) => (String::from("never ended"), false),
                Wait::Took(took) => (time(took), took <= limit.most),
            };
            let line = format!("{}: {took} (limit {})", limit.what, time(limit.most));
            if !kept {
                over.push(line.clone());
            }
            line
        });
        (lines.collect(), over)
    }

    /// Prints each wait, into the job's summary too, and fails when one went
    /// over its limit.
    pub(super) fn verdict(&self) -> Result<(), String> {
        let (lines, over) = self.told();
        for line in &lines {
            println!("xtask: wait: {line}");
        }
        // A unit test's waits are not the job's.
        if !cfg!(test)
            && !lines.is_empty()
            && let Ok(path) = std::env::var("GITHUB_STEP_SUMMARY")
            && let Ok(mut summary) = std::fs::OpenOptions::new().append(true).open(path)
        {
            let _ = writeln!(summary, "- {}", lines.join("\n- "));
        }
        match over.is_empty() {
            true => Ok(()),
            false => Err(format!("over the limit: {}", over.join("; "))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::console::REPLY;
    use super::{Limit, Waits};
    use std::time::{Duration, Instant};

    const LIMITS: &[Limit] = &[
        Limit {
            what: "start",
            from: None,
            to: "Ready on ",
            most: Duration::from_secs(20),
            bytes: 0,
        },
        Limit {
            what: "answer",
            from: Some("kai> ask "),
            to: REPLY,
            most: Duration::from_secs(20),
            bytes: 0,
        },
        Limit {
            what: "import",
            from: Some("allow? allow"),
            to: "updated: imported ",
            most: Duration::from_secs(20),
            bytes: 100_000_000,
        },
    ];

    /// The waits of a console whose lines came at these seconds.
    fn told(lines: &[(u64, &str)]) -> (Vec<String>, Vec<String>) {
        let start = Instant::now();
        let mut waits = Waits::new(LIMITS, start);
        for (at, line) in lines {
            waits.line(line, start + Duration::from_secs(*at));
        }
        waits.told()
    }

    #[test]
    fn each_wait_runs_from_its_line_to_the_next_that_ends_it() {
        let (lines, over) = told(&[
            (5, "Ready on 4 CPU(s)."),
            (6, "allow? allow"),
            (7, "= Importing"),
            (16, "[updated] updated: imported qwen3-0.6b"),
            // A second start: the first one's time stands.
            (40, "Ready on 4 CPU(s)."),
            (50, "kai> ask what is 2 plus 2"),
            // No answer yet: a program's line, and a reply with no words.
            (51, "[llm] a = b"),
            (52, "= \r"),
            (53, "= 4"),
            (54, "= and more"),
        ]);
        assert_eq!(
            lines,
            [
                "start: 5.0 s (limit 20.0 s)",
                "answer: 3.0 s (limit 20.0 s)",
                "import: 10.0 s, 10.0 MB/s (limit 20.0 s, 5.0 MB/s)",
            ]
        );
        assert!(over.is_empty(), "{over:?}");
    }

    #[test]
    fn a_wait_over_its_limit_or_with_no_end_is_named() {
        let (lines, over) = told(&[
            (5, "Ready on 4 CPU(s)."),
            (6, "allow? allow"),
            (37, "[updated] updated: imported qwen3-0.6b"),
            (50, "kai> ask what is 2 plus 2"),
            (51, "! the model cannot run"),
        ]);
        assert_eq!(over, lines[1..]);
        assert_eq!(
            over,
            [
                "answer: never ended (limit 20.0 s)",
                "import: 31.0 s, 3.2 MB/s (limit 20.0 s, 5.0 MB/s)",
            ]
        );
        assert_eq!(told(&[]).1[1], "answer: never began (limit 20.0 s)");
    }
}
