//! Running QEMU as a test: the console reader, the case's stages and cuts,
//! and the verdict at the end.

use super::console::{CPU_LINE, ci_warning, forbidden_verdict, says};
use super::keys::Typist;
use super::limits::Waits;
use super::retry::{self, Clash};
use super::{QEMU_PASS, from_programs, shutdown, without_stamp};
use crate::Accel;
use crate::cases::TestCase;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

/// How long a power-off case waits, once its lines are in, for QMP's
/// SHUTDOWN event.
const POWER_OFF_WAIT: Duration = Duration::from_secs(15);

/// A power-off case passes only on QEMU's `guest-shutdown`: a reset is a FAIL.
fn power_off_verdict(reason: Option<&str>) -> Result<(), String> {
    match reason {
        Some(shutdown::GUEST_SHUTDOWN) => Ok(()),
        Some(other) => Err(format!(
            "FAIL: QEMU stopped the guest for {other}, not a power-off"
        )),
        None => Err(String::from(
            "FAIL: the guest did not turn the machine off (QMP reported no shutdown)",
        )),
    }
}

/// How long a reset case waits, once QEMU has exited with status 0, for the
/// QMP listener to hand on the SHUTDOWN event QEMU sent before it went.
const RESET_WAIT: Duration = Duration::from_secs(10);

/// A reset case that ends QEMU with status 0 passes only on `guest-reset`:
/// under `-no-reboot` a power-off ends it with status 0 as well (bug hunt 5
/// H5-4). And only on the reset it names: the hardware watchdog's for a
/// `watchdog` case, never the watchdog's for any other, so a boot that hung
/// where it should have reset does not pass on the watchdog's reset.
fn reset_verdict(got: Option<&shutdown::Shutdown>, watchdog: bool) -> Result<(), String> {
    let Some(got) = got else {
        return Err(String::from(
            "FAIL: QEMU exited with status 0, but QMP reported no reset",
        ));
    };
    if got.reason != shutdown::GUEST_RESET {
        return Err(format!(
            "FAIL: QEMU stopped the guest for {}, not a reset",
            got.reason
        ));
    }
    match (got.watchdog, watchdog) {
        (true, false) => Err(String::from(
            "FAIL: the hardware watchdog reset the guest, not the guest itself",
        )),
        (false, true) => Err(String::from(
            "FAIL: the guest reset itself; the hardware watchdog never fired",
        )),
        _ => Ok(()),
    }
}

pub struct TestRun<'a> {
    pub case: &'a TestCase,
    pub accel: Accel,
    pub timeout: Duration,
    /// TCP port of the QEMU human monitor, used to inject keystrokes.
    pub monitor: u16,
    /// TCP port of QMP, for the case's `@` lines.
    pub qmp: Option<u16>,
    /// Lines the console must show exactly, worked out on the host (the
    /// `local-ask` case's golden answer).
    pub exact: Vec<String>,
    /// More text the console must contain, besides the case's own.
    pub contains: Vec<String>,
    /// A power cut: once a kernel line containing this text appears, QEMU is
    /// killed this much later, and the boot counts as done.
    pub cut: Option<(String, Duration)>,
    /// The case's `differs` text, and where the rest of the first kernel line
    /// containing it is put.
    pub capture: Option<(&'static str, Arc<Mutex<Option<String>>>)>,
}

/// Runs the case, starting QEMU again with a fresh port when it could not bind
/// the monitor's or QMP's ([`retry`]); any other failure is the case's.
pub fn run_test(
    qemu: &Path,
    args: &[String],
    target_dir: &Path,
    run: &TestRun,
) -> Result<(), String> {
    retry::retrying(
        args,
        run.monitor,
        run.qmp,
        &mut |args, monitor, qmp, clash| {
            run_once(qemu, args, target_dir, run, (monitor, qmp), clash)
        },
        &mut super::free_port,
    )
}

/// One start of the case, on the monitor and QMP ports `ports`. A QEMU that
/// exits for want of one of them says so in `clash`.
fn run_once(
    qemu: &Path,
    args: &[String],
    target_dir: &Path,
    run: &TestRun,
    ports: (u16, Option<u16>),
    clash: &mut Option<Clash>,
) -> Result<(), String> {
    let (accel, timeout) = (run.accel, run.timeout);
    let (monitor, qmp) = ports;
    let (stages, keys_on, stops) = (run.case.keys, run.case.keys_on, run.case.stops);
    let (powers_off, resets) = (run.case.powers_off, run.case.resets);
    let forbid = run.case.forbidden();
    let expect: Vec<String> = run
        .case
        .expect
        .iter()
        .map(|text| text.to_string())
        .collect();
    let expect = [expect, run.contains.clone()].concat();
    let exact: Vec<String> = run
        .exact
        .iter()
        .cloned()
        .chain(run.case.exact.iter().map(|line| line.to_string()))
        .collect();
    let started = Instant::now();
    let mut child = crate::wsl::command(qemu)
        .current_dir(target_dir)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot start QEMU: {e}"))?;
    let stdout = child.stdout.take().ok_or("QEMU stdout was not captured")?;
    let stderr = child.stderr.take().ok_or("QEMU stderr was not captured")?;
    // QEMU's own complaints go to the log as they came; a port it could not bind
    // is kept to be said again as the reason for starting it again.
    let complaints = thread::spawn(move || {
        let mut taken = None;
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            eprintln!("{line}");
            taken = taken.or_else(|| retry::clash(&line));
        }
        taken
    });
    // Heard from the start: the event comes once, maybe before the last line.
    let shutdown = match (powers_off || resets, qmp) {
        (true, Some(port)) => Some(shutdown::listen(port)),
        (true, None) => {
            return Err(String::from("a power-off or reset case needs a QMP socket"));
        }
        (false, _) => None,
    };
    let (ready_tx, ready_rx) = mpsc::channel();
    let (cut_tx, cut_rx) = mpsc::channel();
    let (seen_tx, seen_rx) = mpsc::channel();
    let cut_at = run.cut.clone();
    let capture = run.capture.clone();
    let waits = || Waits::new(run.case.limits, started);
    let all = (
        waits(),
        expect.clone(),
        exact.clone(),
        None,
        Vec::new(),
        None,
    );
    let mut waits = waits();
    // The echo runs apart from the reader, as in icount.rs: printing to a slow CI
    // log must never stop QEMU's output being read. A full pipe makes QEMU hold
    // the serial port busy, and the guest then waits for it with interrupts off,
    // so its CPUs miss ticks (#46 measured stalls of 100-770 ms under KVM).
    let (echo_tx, echo_rx) = mpsc::channel::<String>();
    let echo = thread::spawn(move || {
        for line in echo_rx {
            println!("  | {line}");
        }
    });
    let reader = thread::spawn(move || {
        let mut measure_start = None;
        let mut stage = 0;
        let mut typist = Typist::new(monitor, qmp);
        let (mut missing, mut unseen) = (expect, exact);
        let mut cpu_line = None;
        let mut warnings = Vec::new();
        let mut forbidden: Option<String> = None;
        for raw in BufReader::new(stdout).lines().map_while(Result::ok) {
            let _ = echo_tx.send(raw.clone());
            let line = without_stamp(&raw).to_string();
            waits.line(&line, Instant::now());
            // A forbidden text fails the case from any program's line too.
            if forbidden.is_none() && forbid.iter().any(|text| line.contains(text)) {
                forbidden = Some(line.trim_end().to_string());
            }
            missing.retain(|text| !line.contains(text.as_str()));
            unseen.retain(|text| line.trim_end_matches('\r') != text);
            // A boot that never ends by itself has failed by now: no wait for
            // the timeout.
            let failed = stops && forbidden.is_some();
            if failed || (stops || powers_off) && missing.is_empty() && unseen.is_empty() {
                let _ = seen_tx.send(failed);
            }
            // A named line sends the next stage, whoever printed it.
            if let (Some(&on), Some(&keys)) = (keys_on.get(stage), stages.get(stage))
                && says(&line, on)
            {
                stage += 1;
                typist.send(keys);
            }
            if let Some(text) = ci_warning(&line) {
                warnings.push(text.to_string());
            }
            if cpu_line.is_none() && !from_programs(&line) && line.contains(CPU_LINE) {
                cpu_line = Some(line.trim_end_matches('\r').to_string());
            }
            // Text from ring 3 (`[name] ...`) or the shell (`= ...`, `! ...`, `? ...`) may
            // say anything, and a `screen:` row copies whatever the screen shows, so
            // none of them counts as a kernel marker.
            if from_programs(&line) {
                continue;
            }
            if let Some((text, slot)) = &capture
                && let Some((_, rest)) = line.split_once(text)
                && let Ok(mut slot) = slot.lock()
                && slot.is_none()
            {
                *slot = Some(rest.trim_end_matches('\r').to_string());
            }
            if let Some((text, _)) = &cut_at
                && line.contains(text.as_str())
            {
                let _ = cut_tx.send(Instant::now());
            }
            if line.contains("boot-ok") {
                let _ = ready_tx.send(started.elapsed());
            } else if line.contains("skip keys") {
                stage += 1;
            } else if keys_on.is_empty() && line.contains("ready for keys") {
                if let Some(&keys) = stages.get(stage) {
                    stage += 1;
                    typist.send(keys);
                }
            } else if line.contains("measure-start") {
                measure_start = Some(Instant::now());
            } else if line.contains("measure-end")
                && let Some(start) = measure_start
            {
                println!(
                    "xtask: host wall time for the measurement: {} ms",
                    start.elapsed().as_millis()
                );
            }
        }
        (waits, missing, unseen, cpu_line, warnings, forbidden)
    });
    let mut cut_seen = None;
    let mut stopped = false;
    let mut shutdown_reason = None;
    let status = loop {
        if let Some(status) = child
            .try_wait()
            .map_err(|e| format!("waiting on QEMU: {e}"))?
        {
            break status;
        }
        if let Ok(failed) = seen_rx.try_recv() {
            // The lines after a forbidden one often say why it came.
            thread::sleep(Duration::from_secs(if failed { 2 } else { 0 }));
            // A power-off case: the guest must have turned the machine off,
            // not reset it (both pause QEMU under -no-shutdown).
            if let Some(events) = shutdown.as_ref().filter(|_| powers_off) {
                shutdown_reason = events.recv_timeout(POWER_OFF_WAIT).ok().map(|s| s.reason);
            }
            // Every expected line is in: nothing more is waited for.
            let _ = child.kill();
            stopped = true;
            break child.wait().map_err(|e| format!("waiting on QEMU: {e}"))?;
        }
        cut_seen = cut_seen.or_else(|| cut_rx.try_recv().ok());
        if let (Some(seen), Some((_, delay))) = (cut_seen, &run.cut)
            && seen.elapsed() >= *delay
        {
            // The power goes: QEMU stops at once, mid-write.
            let _ = child.kill();
            let _ = child.wait();
            let forbidden = reader.join().ok().and_then(|(.., forbidden)| forbidden);
            let _ = echo.join();
            println!("xtask: power cut {} ms after the line", delay.as_millis());
            // A cut boot still fails on a forbidden line it printed first.
            return forbidden_verdict(forbidden);
        }
        if started.elapsed() > timeout {
            // Where every vCPU is, before QEMU goes: a silent hang shows its code.
            crate::hang::dump(
                monitor,
                &target_dir.join("esp/boot").join(crate::esp::BUNDLE),
            );
            let _ = child.kill();
            let _ = child.wait();
            let read = reader.join();
            let _ = echo.join();
            let mut why = format!("timed out after {} s", timeout.as_secs());
            if let Ok((waits, .., forbidden)) = read {
                // A forbidden line before the hang is often why: say it too.
                if let Some(line) = forbidden {
                    why += &format!("; a forbidden line was on the console first: {line}");
                }
                if let Err(over) = waits.verdict() {
                    why += &format!("; {over}");
                }
            }
            return Err(why);
        }
        thread::sleep(Duration::from_millis(50));
    };
    // Before the guest ran: QEMU gave up with status 1 on a port it could not
    // bind. Said apart, so the case is started again.
    if !stopped
        && status.code() == Some(1)
        && let Some(taken) = complaints.join().ok().flatten()
    {
        let _ = reader.join();
        let _ = echo.join();
        *clash = Some(taken);
        return Err(format!(
            "FAIL: QEMU exited with {status}: it could not bind its {} port {}",
            taken.option, taken.port
        ));
    }
    let (waits, missing, unseen, cpu_line, warnings, forbidden) = reader.join().unwrap_or(all);
    // Every echoed line is out before the verdict.
    let _ = echo.join();
    for text in warnings {
        println!("::warning::{text}");
    }
    if let Some(line) = cpu_line {
        println!("xtask: guest {}", &line[line.find(CPU_LINE).unwrap_or(0)..]);
    }
    if let Ok(elapsed) = ready_rx.try_recv() {
        println!(
            "xtask: boot-to-ready {} ms (accel {:?}, includes firmware)",
            elapsed.as_millis(),
            accel
        );
    }
    let waited = waits.verdict();
    // Before QEMU's own verdict: a forbidden line is said however the run ended.
    forbidden_verdict(forbidden)?;
    let reset = resets && !stopped && status.code() == Some(0);
    if powers_off {
        power_off_verdict(shutdown_reason.as_deref())?;
    }
    // Status 0 under -no-reboot is a reset or a power-off: only QMP's reason
    // tells them apart. QEMU sent the event before it exited.
    if let Some(events) = shutdown.as_ref().filter(|_| reset) {
        let got = events.recv_timeout(RESET_WAIT).ok();
        reset_verdict(got.as_ref(), run.case.watchdog)?;
    }
    if stopped {
        println!("xtask: every expected line seen; QEMU stopped");
    } else if status.code() != Some(QEMU_PASS) && !reset {
        return Err(format!("FAIL: QEMU exited with {status}"));
    }
    if !missing.is_empty() {
        return Err(format!("FAIL: never saw {missing:?} on the console"));
    }
    if !unseen.is_empty() {
        return Err(format!("FAIL: never saw the exact lines {unseen:?}"));
    }
    waited.map_err(|over| format!("FAIL: {over}"))?;
    println!("xtask: PASS");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{power_off_verdict, reset_verdict};

    /// A QEMU that cannot bind its QMP port is started again with another, and
    /// the case passes on the second start; any other exit with status 1 is the
    /// case's FAIL. The "QEMU" is a script that clashes on its first start.
    #[cfg(unix)]
    #[test]
    fn a_qemu_that_could_not_bind_its_qmp_port_is_started_again() {
        use super::{TestRun, run_test};
        use crate::Accel;
        use crate::cases::{TestCase, case};
        use std::os::unix::fs::PermissionsExt;
        use std::time::Duration;

        let dir = std::env::temp_dir().join(format!("kai-qmp-retry-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("fake-qemu");
        // $2 is the -qmp option's value. The first start leaves a marker and
        // fails as QEMU does; the second says what the case expects.
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\n\
                 if [ ! -e '{m}' ]; then : > '{m}'; \
                 echo \"qemu-system-x86_64: -qmp $2: Failed to find an available port: Address already in use\" >&2; exit 1; fi\n\
                 case \"$2\" in *:2222,*) echo 'taken again' >&2; exit 1;; esac\n\
                 echo 'hello from the guest'; exec sleep 30\n",
                m = dir.join("first").display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let fake = TestCase {
            expect: &["hello from the guest"],
            stops: true,
            ..case("fake", "test=fake")
        };
        let run = TestRun {
            case: &fake,
            accel: Accel::Tcg,
            timeout: Duration::from_secs(20),
            monitor: 1111,
            qmp: Some(2222),
            exact: Vec::new(),
            contains: Vec::new(),
            cut: None,
            capture: None,
        };
        let args = ["-qmp", "tcp:127.0.0.1:2222,server=on,wait=off"].map(String::from);
        // The first start clashes on 2222; the script has no way to know the
        // fresh port, so the second start passes on it not being 2222.
        let result = run_test(&script, &args, &dir, &run);
        assert_eq!(result, Ok(()));
        // A start that exits with status 1 for anything else fails as before.
        std::fs::remove_file(dir.join("first")).unwrap();
        std::fs::write(
            &script,
            "#!/bin/sh\necho 'qemu: -drive: no such file' >&2; exit 1\n",
        )
        .unwrap();
        let failed = run_test(&script, &args, &dir, &run).unwrap_err();
        assert!(failed.contains("QEMU exited with"), "{failed}");
        assert!(!failed.contains("could not bind"), "{failed}");
        assert!(!dir.join("first").exists(), "not started a second time");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A case that saw every line it expects still fails on a wait over its
    /// limit, and one that times out names the wait that never ended. The "QEMU"
    /// is a shell that prints the lines.
    #[cfg(unix)]
    #[test]
    fn a_wait_over_its_limit_or_with_no_end_fails_the_case() {
        use super::super::limits::Limit;
        use super::{TestRun, run_test};
        use crate::Accel;
        use crate::cases::{TestCase, case};
        use std::path::Path;
        use std::sync::{Arc, Mutex};
        use std::time::Duration;

        const fn at_most(most: Duration) -> Limit {
            Limit {
                what: "the wait",
                from: Some("it starts"),
                to: "it ends",
                most,
                bytes: 0,
            }
        }
        const NONE: &[Limit] = &[at_most(Duration::ZERO)];
        const LONG: &[Limit] = &[at_most(Duration::from_secs(20))];
        let why = Arc::new(Mutex::new(None));
        let ran = |limits, timeout, script: &str| {
            let fake = TestCase {
                expect: &["it ends"],
                stops: true,
                forbid: &["it broke"],
                limits,
                ..case("fake", "test=fake")
            };
            let run = TestRun {
                case: &fake,
                accel: Accel::Tcg,
                timeout: Duration::from_secs(timeout),
                monitor: 1111,
                qmp: None,
                exact: Vec::new(),
                contains: Vec::new(),
                cut: None,
                capture: Some(("why: ", why.clone())),
            };
            let args = ["-c".to_string(), script.to_string()];
            run_test(Path::new("/bin/sh"), &args, &std::env::temp_dir(), &run)
        };
        let ends = "echo it starts; sleep 0.1; echo it ends; exec sleep 30";
        assert_eq!(ran(LONG, 20, ends), Ok(()));
        let over = ran(NONE, 20, ends).unwrap_err();
        assert!(
            over.starts_with("FAIL: over the limit: the wait: "),
            "{over}"
        );
        assert_eq!(
            ran(LONG, 2, "echo it starts; exec sleep 30").unwrap_err(),
            "timed out after 2 s; over the limit: the wait: never ended (limit 20.0 s)"
        );
        // A forbidden line ends it soon, not at the timeout, and the lines just
        // after it are still read.
        let broke = "echo it starts; echo it broke; sleep 0.5; echo why: so; exec sleep 30";
        assert_eq!(
            ran(LONG, 5, broke).unwrap_err(),
            "FAIL: a forbidden line was on the console: it broke"
        );
        assert_eq!(why.lock().unwrap().as_deref(), Some("so"));
    }

    /// Only `guest-shutdown` passes: a reset that paused QEMU is a FAIL, and so
    /// is no event at all.
    #[test]
    fn a_power_off_passes_only_on_a_guest_shutdown() {
        assert_eq!(power_off_verdict(Some("guest-shutdown")), Ok(()));
        let reset = power_off_verdict(Some("guest-reset")).unwrap_err();
        assert!(
            reset.contains("for guest-reset, not a power-off"),
            "{reset}"
        );
        let none = power_off_verdict(None).unwrap_err();
        assert!(none.contains("QMP reported no shutdown"), "{none}");
    }

    /// A reset case's status 0 passes only on a `guest-reset`: a power-off,
    /// which also ends QEMU with status 0 under -no-reboot, is a FAIL, and so
    /// is no event at all.
    #[test]
    fn a_reset_passes_only_on_a_guest_reset() {
        let got = |reason: &str, watchdog| super::shutdown::Shutdown {
            reason: reason.into(),
            watchdog,
        };
        assert_eq!(
            reset_verdict(Some(&got("guest-reset", false)), false),
            Ok(())
        );
        let off = reset_verdict(Some(&got("guest-shutdown", false)), false).unwrap_err();
        assert!(off.contains("for guest-shutdown, not a reset"), "{off}");
        let none = reset_verdict(None, false).unwrap_err();
        assert!(none.contains("QMP reported no reset"), "{none}");
    }

    /// A `watchdog` case passes only on the watchdog's reset, and any other
    /// reset case fails on it.
    #[test]
    fn a_reset_passes_only_from_what_the_case_names() {
        let got = |watchdog| super::shutdown::Shutdown {
            reason: "guest-reset".into(),
            watchdog,
        };
        assert_eq!(reset_verdict(Some(&got(true)), true), Ok(()));
        let own = reset_verdict(Some(&got(false)), true).unwrap_err();
        assert!(own.contains("the hardware watchdog never fired"), "{own}");
        let barked = reset_verdict(Some(&got(true)), false).unwrap_err();
        assert!(
            barked.contains("the hardware watchdog reset the guest"),
            "{barked}"
        );
    }
}
