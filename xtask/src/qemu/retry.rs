//! Starting QEMU again when it could not bind a port xtask picked for it.
//!
//! [`super::free_port`] binds port 0, reads the port and lets go of it, and QEMU
//! binds it a moment later; another process (a case running beside this one,
//! slirp, anything that connects out) can take it between the two, and QEMU
//! then exits before the guest starts, with
//!
//! ```text
//! qemu-system-x86_64: -qmp tcp:127.0.0.1:39381,server=on,wait=off: Failed to find an available port: Address already in use
//! ```
//!
//! The taker can also be QEMU itself: the monitor's port and QMP's are picked
//! one after the other with neither held, so both can be one number, and `-qmp`
//! then finds it bound by `-monitor`.
//!
//! Only that line is retried, at most [`TRIES`] times in all, each time with a
//! fresh port for the option that named the taken one and no other, or two equal
//! ports would move together and clash on every try. Any other early exit fails
//! as it always did.

/// How many times a case is started in all.
pub(super) const TRIES: usize = 3;

/// A port QEMU could not bind, from its stderr.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Clash {
    /// The option that named it: `-qmp` or `-monitor`.
    pub option: &'static str,
    pub port: u16,
}

impl Clash {
    /// What the log calls the option's port.
    fn name(self) -> &'static str {
        match self.option {
            "-qmp" => "QMP",
            _ => "monitor",
        }
    }
}

/// Whether a line of QEMU's stderr says that it could not bind a port xtask
/// picked: one of the local TCP options (`-qmp` or `-monitor`, always
/// `tcp:127.0.0.1:<port>,...`) failed for want of a port. An unrelated failure,
/// even the same exit status, is not one.
pub(super) fn clash(line: &str) -> Option<Clash> {
    if !(line.contains("Failed to find an available port")
        || line.contains("Address already in use"))
    {
        return None;
    }
    ["-qmp", "-monitor"].into_iter().find_map(|option| {
        let after = line.split_once(&format!("{option} tcp:127.0.0.1:"))?.1;
        let digits = after.split(|c: char| !c.is_ascii_digit()).next()?;
        Some(Clash {
            option,
            port: digits.parse().ok()?,
        })
    })
}

/// `args` with the option that named the taken port moved to `new`.
fn moved(args: &[String], taken: Clash, new: u16) -> Vec<String> {
    let (from, to) = (
        format!("tcp:127.0.0.1:{},", taken.port),
        format!("tcp:127.0.0.1:{new},"),
    );
    let mut args = args.to_vec();
    for at in 1..args.len() {
        if args[at - 1] == taken.option {
            args[at] = args[at].replace(&from, &to);
        }
    }
    args
}

/// One start of the case: the arguments, the monitor and QMP ports they hold,
/// and the clash it hit, if that is why it failed.
pub(super) type Start<'a> =
    dyn FnMut(&[String], u16, Option<u16>, &mut Option<Clash>) -> Result<(), String> + 'a;

/// Runs `start` with `args` and, while it fails for a port QEMU could not bind,
/// again with that port swapped for one `fresh` gives, up to [`TRIES`] starts
/// in all. The result is the last start's.
pub(super) fn retrying(
    args: &[String],
    monitor: u16,
    qmp: Option<u16>,
    start: &mut Start<'_>,
    fresh: &mut dyn FnMut() -> Result<u16, String>,
) -> Result<(), String> {
    let (mut args, mut monitor, mut qmp) = (args.to_vec(), monitor, qmp);
    for attempt in 1.. {
        let mut taken = None;
        let result = start(&args, monitor, qmp, &mut taken);
        let Some(taken) = taken.filter(|_| attempt < TRIES) else {
            return result;
        };
        let new = fresh()?;
        println!(
            "xtask: {} port {} was taken; starting again with {new} (try {} of {TRIES})",
            taken.name(),
            taken.port,
            attempt + 1
        );
        args = moved(&args, taken, new);
        if taken.option == "-qmp" {
            qmp = Some(new);
        } else {
            monitor = new;
        }
    }
    unreachable!("the loop returns on its last try")
}

#[cfg(test)]
mod tests {
    use super::*;

    const REAL: &str = "qemu-system-x86_64: -qmp tcp:127.0.0.1:39381,server=on,wait=off: Failed to find an available port: Address already in use";

    #[test]
    fn the_real_qmp_line_is_a_clash_and_an_unrelated_failure_is_not() {
        assert_eq!(
            clash(REAL),
            Some(Clash {
                option: "-qmp",
                port: 39381
            })
        );
        let monitor = REAL.replace("-qmp", "-monitor").replace("39381", "4444");
        assert_eq!(
            clash(&monitor),
            Some(Clash {
                option: "-monitor",
                port: 4444
            })
        );
        for other in [
            "qemu-system-x86_64: -drive file=x.img: Could not open 'x.img': No such file or directory",
            "qemu-system-x86_64: -netdev user,id=n,hostfwd=tcp::8080-:80: Could not set up host forwarding rule 'tcp::8080-:80'",
            "qemu-system-x86_64: -accel kvm: failed to initialize kvm: Permission denied",
            // The right words, for an option xtask does not pick a port for.
            "qemu-system-x86_64: -vnc :1: Failed to find an available port: Address already in use",
            "qemu-system-x86_64: -qmp tcp:127.0.0.1:39381,server=on,wait=off: Invalid parameter",
        ] {
            assert_eq!(clash(other), None, "{other}");
        }
    }

    #[test]
    fn a_taken_port_is_swapped_in_the_option_that_holds_it() {
        let args: Vec<String> = [
            "-monitor",
            "tcp:127.0.0.1:1111,server=on,wait=off",
            "-qmp",
            "tcp:127.0.0.1:2222,server=on,wait=off",
            "-netdev",
            "user,id=n,guestfwd=tcp:10.0.2.100:443-cmd:x relay 127.0.0.1:2222",
        ]
        .map(String::from)
        .into();
        let taken = Clash {
            option: "-qmp",
            port: 2222,
        };
        let after = moved(&args, taken, 3333);
        assert_eq!(after[1], args[1]);
        assert_eq!(after[3], "tcp:127.0.0.1:3333,server=on,wait=off");
        assert_eq!(after[5], args[5], "another use of the number is left");
    }

    /// What each start was given: its arguments, monitor port and QMP port.
    type Starts = Vec<(Vec<String>, u16, Option<u16>)>;

    fn local(port: u16) -> String {
        format!("tcp:127.0.0.1:{port},server=on,wait=off")
    }

    /// A starter with its monitor on `monitor` and QMP on 2222 that clashes on
    /// its first `clashes` starts, on `-qmp`, then runs.
    fn run(monitor: u16, clashes: usize) -> (Result<(), String>, Starts) {
        let args = [
            "-monitor".into(),
            local(monitor),
            "-qmp".into(),
            local(2222),
        ];
        let mut seen = Vec::new();
        let mut next = 5000;
        let result = retrying(
            &args,
            monitor,
            Some(2222),
            &mut |args, monitor, qmp, taken| {
                seen.push((args.to_vec(), monitor, qmp));
                if seen.len() <= clashes {
                    *taken = Some(Clash {
                        option: "-qmp",
                        port: qmp.unwrap(),
                    });
                    return Err("QEMU exited with exit status: 1".into());
                }
                Ok(())
            },
            &mut || {
                next += 1;
                Ok(next)
            },
        );
        (result, seen)
    }

    #[test]
    fn a_clash_starts_the_case_again_on_a_fresh_port() {
        // 2222 is QMP's own number: the two must come apart on the second start.
        for monitor in [1111, 2222] {
            let (result, seen) = run(monitor, 1);
            assert_eq!(result, Ok(()));
            assert_eq!(seen.len(), 2);
            assert_eq!(seen[0].2, Some(2222));
            assert_eq!(seen[1].2, Some(5001));
            assert_eq!(seen[1].1, monitor, "the monitor port is not touched");
            assert_eq!(seen[1].0[1], local(monitor), "nor its argument");
            assert_eq!(seen[1].0[3], local(5001));
        }
    }

    #[test]
    fn three_clashes_are_the_error_and_a_failure_that_is_not_one_is_not_retried() {
        let (result, seen) = run(1111, 3);
        assert_eq!(result, Err("QEMU exited with exit status: 1".into()));
        assert_eq!(seen.len(), TRIES);
        assert_eq!(
            seen.iter().map(|s| s.2).collect::<Vec<_>>(),
            [Some(2222), Some(5001), Some(5002)]
        );
        let mut starts = 0;
        let result = retrying(
            &[],
            1,
            None,
            &mut |_, _, _, _| {
                starts += 1;
                Err("FAIL: never saw [\"x\"] on the console".into())
            },
            &mut || Ok(9),
        );
        assert!(result.is_err());
        assert_eq!(starts, 1);
    }
}
