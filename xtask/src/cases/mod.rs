//! The kernel self-test cases. Each boots the kernel once with a command line; the
//! kernel decides pass or fail and reports it through isa-debug-exit. Each lane
//! (ADR 0000 section 4) keeps its cases in a table of its own, joined in [`LANES`].

mod agent;
mod agent_pkg;
mod agentnet;
mod apps;
mod appshow;
mod cc;
mod components;
mod desksends;
mod devices;
mod fourk;
pub(crate) mod https;
mod kernel;
mod memforgets;
mod memvol;
mod modeldl;
mod modelsuse;
mod napbusy;
mod netgrant;
mod netrows;
mod network;
mod online;
mod panestates;
mod pkg;
pub mod release;
mod rotate;
mod search;
pub(crate) mod shards;
mod storage;
mod testcase;
mod throughput;
mod tour;
mod typed;
mod updates;
mod vm;
mod walk;
mod warming;

pub(crate) use testcase::case;
pub use testcase::{Https, SlotB, TestCase, UpdateDisk};
pub(crate) use typed::key;

/// Lines no case expects, from the founder's second walkthrough: a package
/// service that failed, a line the panel or an app terminal dropped, an answer
/// lost on its way to an app, and the supervisor dying; and the kernel's warning
/// that the plan's boot services leave under 16 MiB of the admission budget
/// (`supervise::budget`), which would otherwise surface later as a service
/// refused NoMemory. A case that provokes one on purpose sets its own `forbid`.
pub const FORBID: &[&str] = &[
    "pkg: FAIL",
    "cannot ask yet",
    "dropped a result",
    "did not reach the app",
    "supervision: supervisor died",
    ROOM_WARNING,
];

/// The kernel's warning that a plan nearly fills the admission budget.
pub const ROOM_WARNING: &str = "of the admission budget left for the plan";

/// What the kernel says when a way to reset the machine did not reset it and
/// it tries the next (`power::reboot`, `efi::reset_now`). Every `resets` case
/// forbids these besides its own `forbid`: under `-no-reboot` the next way's
/// reset ends QEMU with status 0 as well, so the reset a case names could
/// break and the case still pass on the one behind it (bug hunt 5 H5-4). No
/// case asks for the triple fault (`reboot=fault`).
pub const RESET_FALLBACKS: &[&str] = &[
    "did not reset the machine",
    "ResetSystem returned; resetting another way",
    "rebooting by a triple fault",
];

/// The kernel line that arms boot `boot`'s power cut (`files_tests::churn`).
/// The kernel logs it only once filecheck has marked `churning-<boot>`, after
/// committing actions on the disk the cut before left, so the cut lands while
/// filecheck is making actions rather than on an idle disk (bug hunt 5 H5-5).
pub fn cut_line(boot: u32) -> String {
    format!("files: boot {boot}: filecheck is making actions")
}

/// Guest memory every case gets at least, in MiB. The admission budget is half
/// the memory free once the boot modules are loaded, so on the 512 MiB base the
/// whole system plan (about 104 MiB of quotas) had about 1 MiB of room, and a
/// slightly bigger image refused the shell (#877). 1024 MiB leaves it hundreds.
pub const CASE_MEMORY_MIB: u64 = 1024;

/// Guest memory for a case that boots a model needing `model_mib`
/// (`kabi::model::guest_mib`): the model's share on [`CASE_MEMORY_MIB`] rather
/// than on the 512 MiB base. llm's quota is sized for the model and the base
/// is left for the other services, so on 512 MiB a whole plan beside a model
/// had about 1 MiB of room (`ui-models-use`, run 43627865986).
pub const fn with_case_room(model_mib: u64) -> u64 {
    model_mib - crate::disk::BASE_MEMORY_MIB + CASE_MEMORY_MIB
}

/// The line `cargo xtask test` prints for `case` when it is not booted
/// under TCG (`kvm_only`), so a run that leaves a case out says so; `None`
/// for a case that boots under any accelerator.
pub(crate) fn tcg_skip(case: &TestCase) -> Option<String> {
    case.kvm_only
        .then(|| format!("xtask: {} skipped under TCG (kvm_only)", case.name))
}

/// Where an `hda` case's audio goes, in QEMU's working directory (`target/`).
pub const HDA_WAV: &str = "hda.wav";

/// Whether the HTTPS mock served exactly `posts`, each `(path, body)`, as its
/// POSTs, in order: a case with no `posts` checks nothing.
pub fn check_posts(
    posts: &[(&str, &str)],
    served: &[crate::mock_https::Served],
) -> Result<(), String> {
    if posts.is_empty() {
        return Ok(());
    }
    let got: Vec<(String, String)> = served
        .iter()
        .filter(|s| s.method == "POST")
        .map(|s| {
            let body = s
                .body
                .as_deref()
                .map(String::from_utf8_lossy)
                .unwrap_or_default();
            (s.path.clone(), body.into_owned())
        })
        .collect();
    let want: Vec<(String, String)> = posts
        .iter()
        .map(|(path, body)| (String::from(*path), String::from(*body)))
        .collect();
    match got == want {
        true => Ok(()),
        false => Err(format!(
            "FAIL: the HTTPS mock took POSTs {got:?}, not {want:?}"
        )),
    }
}

/// "kai" and Enter.
pub(super) const KAI: &[&str] = &["k", "a", "i", "ret"];

/// Every lane's cases, in lane order: `cargo xtask test` runs them all, and
/// `--shard K/N` deals them out in this order. A lane edits only its own table.
const LANES: &[&[TestCase]] = &[
    kernel::basics::CASES,
    kernel::display::CASES,
    kernel::apps::CASES,
    kernel::desk::CASES,
    kernel::memory::CASES,
    devices::CASES,
    agent::CASES,
    agent_pkg::CASES,
    agentnet::CASES,
    apps::CASES,
    cc::CASES,
    components::CASES,
    network::CASES,
    https::CASES,
    storage::CASES,
    fourk::CASES,
    updates::CASES,
    rotate::CASES,
    pkg::CASES,
    netrows::CASES,
    online::CASES,
    netgrant::CASES,
    appshow::CASES,
    napbusy::CASES,
    modeldl::CASES,
    modelsuse::CASES,
    walk::CASES,
    panestates::CASES,
    warming::CASES,
    desksends::CASES,
    search::CASES,
    memvol::CASES,
    memforgets::CASES,
];

/// The cases `cargo xtask test` boots.
/// `near_pct`'s check: `previous` and `got`, the rests of two boots' `text`
/// lines, start with numbers within `pct` percent of the first.
pub fn near(text: &str, previous: &str, got: &str, pct: u64) -> Result<(), String> {
    let number = |rest: &str| -> Option<u64> {
        let digits = rest.trim_start();
        let end = digits
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(digits.len());
        digits[..end].parse().ok()
    };
    let (Some(first), Some(then)) = (number(previous), number(got)) else {
        return Err(format!(
            "FAIL: {text:?} gave no number to compare: {previous:?} then {got:?}"
        ));
    };
    if first.abs_diff(then) * 100 > first * pct {
        return Err(format!(
            "FAIL: {text:?} gave {first} then {then}, more than {pct}% apart"
        ));
    }
    println!("xtask: {text:?} gave {first} then {then}, within {pct}%");
    Ok(())
}

pub fn test_cases() -> Vec<&'static TestCase> {
    LANES.iter().flat_map(|lane| lane.iter()).collect()
}

/// The written exit tests too long for every merge, run weekly: M3's 60 s of
/// timer ticks within 2%, and M5's 10-minute spawn, exit and sleep storm.
pub const SOAK_CASES: &[TestCase] = &[
    case("timer-60s", "test=timer-60"),
    case("storm-10min", "test=storm-600"),
];

/// Cases booted only when `XTASK_CASE` names one: the screenshot tour, and
/// the throughput workflow's `net-throughput`.
pub fn named_only() -> Vec<&'static TestCase> {
    tour::CASES
        .iter()
        .chain(core::iter::once(&throughput::NET_THROUGHPUT))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn near_compares_the_numbers_two_boots_start_with() {
        let text = "timer: APIC ";
        assert!(
            near(
                text,
                "62500 counts/ms, HPET",
                "62188 counts/ms, PM timer",
                1
            )
            .is_ok()
        );
        assert!(near(text, "62500 counts/ms", "61800 counts/ms", 1).is_err());
        assert!(near(text, "counts", "62500", 1).is_err());
    }

    /// `iommu_platform` rewrites the command line around `-device
    /// amd-iommu` (`qemu::net::confinable`), which only `iommu` adds: a case
    /// with `iommu_platform` and not `iommu` would fail at boot.
    #[test]
    fn iommu_platform_implies_iommu() {
        let cases = every_case();
        let confined: Vec<&str> = cases
            .iter()
            .filter(|case| case.iommu_platform)
            .map(|case| case.name)
            .collect();
        assert!(confined.len() >= 3, "{confined:?}");
        for case in cases {
            assert!(!case.iommu_platform || case.iommu, "{}", case.name);
        }
    }

    #[test]
    fn a_kvm_only_case_says_it_is_skipped_under_tcg() {
        let cases = test_cases();
        let sends = cases.iter().find(|case| case.name == "desk-sends").unwrap();
        assert_eq!(
            tcg_skip(sends).as_deref(),
            Some("xtask: desk-sends skipped under TCG (kvm_only)")
        );
        let any = cases.iter().find(|case| !case.kvm_only).unwrap();
        assert_eq!(tcg_skip(any), None);
    }

    /// Every case off the TCG shards is here by decision: one that times a
    /// step TCG cannot keep to, one whose figures mean nothing there, or
    /// `net-grant` (#972). One added to pass CI fails here.
    #[test]
    fn only_these_cases_leave_tcg() {
        let mut kvm_only: Vec<&str> = test_cases()
            .iter()
            .filter(|case| case.kvm_only)
            .map(|case| case.name)
            .collect();
        kvm_only.sort_unstable();
        let want = [
            "agent-lease",
            "appbench",
            "clock-switch",
            "desk-perf",
            "desk-perf-1440",
            "desk-sends",
            "net-grant",
            "net-hold",
        ];
        assert_eq!(kvm_only, want);
    }

    /// The firmware's own path to a SATA disk stays booted: the plain boot,
    /// the default desktop, and the disk image.
    #[test]
    fn some_cases_still_boot_from_sata() {
        for name in ["boot", "desk-default"] {
            let cases = test_cases();
            let case = cases.iter().find(|case| case.name == name).unwrap();
            assert!(case.sata && !case.slots, "{name}");
        }
        assert!(test_cases().iter().any(|case| case.image));
    }

    #[test]
    fn every_case_has_one_name_and_one_lane() {
        let cases = test_cases();
        let names: HashSet<&str> = cases.iter().map(|case| case.name).collect();
        assert_eq!(names.len(), cases.len());
        // Every lane's table is in LANES: counted from the tables themselves, so a
        // PR that adds a case need not change a shared number here.
        let tables = [
            kernel::basics::CASES,
            kernel::display::CASES,
            kernel::apps::CASES,
            kernel::desk::CASES,
            kernel::memory::CASES,
            devices::CASES,
            agent::CASES,
            agent_pkg::CASES,
            agentnet::CASES,
            apps::CASES,
            cc::CASES,
            components::CASES,
            network::CASES,
            https::CASES,
            storage::CASES,
            fourk::CASES,
            updates::CASES,
            rotate::CASES,
            pkg::CASES,
            netrows::CASES,
            online::CASES,
            netgrant::CASES,
            appshow::CASES,
            napbusy::CASES,
            modeldl::CASES,
            modelsuse::CASES,
            walk::CASES,
            panestates::CASES,
            warming::CASES,
            desksends::CASES,
            search::CASES,
            memvol::CASES,
            memforgets::CASES,
        ];
        assert_eq!(
            cases.len(),
            tables.iter().map(|lane| lane.len()).sum::<usize>()
        );
        assert!(tables.iter().all(|lane| !lane.is_empty()));
    }

    /// Every case the tree boots: the lanes, the tour, the soak and the
    /// release boot, and each second boot their `then` chains hold.
    fn every_case() -> Vec<&'static TestCase> {
        let mut todo: Vec<&'static TestCase> = test_cases();
        todo.extend(named_only());
        todo.extend(SOAK_CASES.iter());
        todo.extend([&release::RELEASE_BOOT, &release::RELEASE_DOWNLOAD]);
        let mut all = Vec::new();
        while let Some(case) = todo.pop() {
            todo.extend(case.then);
            all.push(case);
        }
        all
    }

    /// A window's "opened at x,y" line names a cascade spot of deskgeom's
    /// layout, so a layout change fails here before it fails a boot.
    #[test]
    fn every_opened_at_line_is_a_deskgeom_cascade_spot() {
        let layout = deskgeom::points(1280, 800).layout;
        let spots: Vec<String> = (0..deskgeom::CASCADE_SPOTS)
            .map(|n| layout.cascade(n))
            .map(|at| format!("opened at {},{} ", at.x, at.y))
            .collect();
        let mut seen = 0;
        for case in every_case() {
            for text in case.expect {
                let Some(at) = text.find("opened at ") else {
                    continue;
                };
                let rest = &text[at..];
                if rest == "opened at " {
                    continue;
                }
                seen += 1;
                assert!(
                    spots.iter().any(|spot| rest.starts_with(spot.as_str())),
                    "{}: {text}",
                    case.name
                );
            }
        }
        assert!(seen > 0);
    }

    /// A case that expects a forbidden text could never pass: it sets its
    /// own `forbid` instead.
    #[test]
    fn no_case_expects_a_text_it_forbids() {
        for case in every_case() {
            let forbidden = case.forbidden();
            for text in case.expect {
                assert!(
                    !forbidden.iter().any(|bad| text.contains(bad)),
                    "{}: expects {text:?}, which it forbids",
                    case.name
                );
            }
        }
    }

    /// Every case forbids the whole base list, the supervisor's death
    /// included: a case with its own `forbid` copies [`FORBID`] and adds to
    /// it. `many-processes` once left the death out, so a supervisor killed
    /// mid-start and restarted still passed it (bug hunt 5 H5-6).
    #[test]
    fn every_case_forbids_the_base_list() {
        for case in every_case() {
            let forbidden = case.forbidden();
            for text in FORBID {
                assert!(
                    forbidden.contains(text),
                    "{}: does not forbid {text:?}",
                    case.name
                );
            }
        }
    }

    /// Each way the kernel says a reset did not take, as it logs it, fails
    /// every `resets` case, and each such case gets QMP for the reason QEMU
    /// stopped: the next way's reset, or a power-off, would otherwise end QEMU
    /// with status 0 and pass it (bug hunt 5 H5-4).
    #[test]
    fn every_reset_case_fails_when_the_reset_it_names_does_not_take() {
        let kernel = [
            include_str!("../../../kernel/src/power.rs"),
            include_str!("../../../kernel/src/efi.rs"),
        ]
        .concat();
        let fell_through = [
            "power: the reset register did not reset the machine",
            "power: the 8042 did not reset the machine",
            "power: rebooting by a triple fault",
            "efi: ResetSystem returned; resetting another way",
        ];
        for line in fell_through {
            assert!(
                kernel.contains(&format!("log!(\"{line}\")")),
                "the kernel no longer logs {line:?}"
            );
        }
        let mut resets = 0;
        for case in every_case().into_iter().filter(|case| case.resets) {
            resets += 1;
            let forbidden = case.forbidden();
            for line in fell_through {
                assert!(
                    forbidden.iter().any(|text| line.contains(text)),
                    "{}: passes on {line:?}",
                    case.name
                );
            }
            let (_, qmp) = crate::qemu::input_args(case, false).unwrap();
            assert!(qmp.is_some(), "{}: no QMP for its reset verdict", case.name);
        }
        // reboot, reboot-8042, panic-reset, fail-reset, efi-reset,
        // power-reboot, power-fs and the slot boots.
        assert!(resets > 7, "only {resets} reset cases checked");
        // A case that does not reset is not judged on them.
        let plain = case("plain", "test=x");
        assert!(!plain.forbidden().contains(&RESET_FALLBACKS[0]));
    }

    /// The body of the kernel function whose line starts `signature`, to its
    /// closing brace at the start of a line.
    fn body_of<'a>(source: &'a str, signature: &str) -> &'a str {
        let start = source
            .find(&format!("\n{signature}"))
            .unwrap_or_else(|| panic!("no {signature:?} in the kernel"));
        let body = &source[start + 1..];
        &body[..body.find("\n}\n").expect("the function ends")]
    }

    /// `body`'s lines of code, trimmed, after its signature: blank lines and
    /// comments left out, so a call commented out is no call.
    fn code_lines(body: &str) -> Vec<&str> {
        let lines = body.lines().skip(1).map(str::trim);
        lines
            .filter(|l| !l.is_empty() && !l.starts_with("//"))
            .collect()
    }

    /// Whether each orderly way down in `efi` (the source of efi.rs) stops
    /// HD Audio, on every path, before it turns interrupts off: the call a
    /// whole line of its own, and only plain statements before it, none of
    /// them a way out (no block, no reset). Neither the fault path nor the
    /// reset it ends in stops it.
    fn orderly_resets_stop_hd_audio(efi: &str) -> Result<(), String> {
        for name in ["reset", "reset_after_calls", "power_off_after_calls"] {
            let lines = code_lines(body_of(efi, &format!("pub fn {name}() -> ! {{")));
            let stopped = lines.iter().position(|&l| l == "crate::hda::shutdown();");
            let off = lines.iter().position(|&l| l == "interrupts::disable();");
            let Some(stopped) = stopped.filter(|&s| off.is_some_and(|o| s < o)) else {
                return Err(format!(
                    "efi::{name} does not stop HD Audio before interrupts go off"
                ));
            };
            let out = lines[..stopped]
                .iter()
                .find(|l| !l.ends_with(';') || l.contains("reset_now"));
            if let Some(line) = out {
                return Err(format!(
                    "efi::{name} may go down before it stops HD Audio: {line:?}"
                ));
            }
        }
        let fault = code_lines(body_of(efi, "pub fn reset_after_fault() -> ! {"));
        if !fault.contains(&"interrupts::disable();") {
            return Err("efi::reset_after_fault leaves interrupts on".into());
        }
        for name in ["pub fn reset_after_fault", "fn reset_now"] {
            let body = code_lines(body_of(efi, &format!("{name}() -> ! {{")));
            if body.iter().any(|l| l.contains("hda::shutdown")) {
                return Err(format!("efi::reset_after_fault stops HD Audio ({name})"));
            }
        }
        Ok(())
    }

    /// Whether `hda::shutdown` in `hda` (the source of the kernel's hda.rs)
    /// turns a controller's unsolicited responses off, a whole line of its
    /// own, with only plain statements between it and the stop.
    fn hd_audio_shutdown_turns_unsolicited_off(hda: &str) -> Result<(), String> {
        let lines = code_lines(body_of(hda, "pub fn shutdown() {"));
        let off = lines
            .iter()
            .position(|&l| l == "r.controller.disable_unsolicited();");
        let stop = lines.iter().position(|l| l.contains("r.controller.stop()"));
        match (off, stop) {
            (Some(o), Some(s)) if o < s && lines[o + 1..s].iter().all(|l| l.ends_with(';')) => {
                Ok(())
            }
            _ => Err("hda::shutdown stops a controller with unsolicited responses on".into()),
        }
    }

    /// Each orderly way down stops the HD Audio controllers before it turns
    /// interrupts off, so no stream or RIRB DMA outlives the kernel, and the
    /// fault path, which risks nothing more on its way out, does not. Only
    /// `efi::reset` has a boot case (`hda-shutdown`); PR 2130's review
    /// (rc283) found the other two unpinned.
    #[test]
    fn every_orderly_reset_stops_hd_audio_before_interrupts_go_off() {
        let efi = include_str!("../../../kernel/src/efi.rs");
        orderly_resets_stop_hd_audio(efi).unwrap_or_else(|why| panic!("{why}"));
    }

    /// `hda::shutdown` turns each controller's unsolicited responses off
    /// before it stops it: the controller is let go, and one that ignores RUN
    /// would otherwise still write a plug's response after ResetSystem (PR
    /// 2130's review, rc283).
    #[test]
    fn hd_audio_shutdown_turns_unsolicited_responses_off_before_each_stop() {
        let hda = include_str!("../../../kernel/src/hda.rs");
        hd_audio_shutdown_turns_unsolicited_off(hda).unwrap_or_else(|why| panic!("{why}"));
    }

    /// The two checks above over edited copies of the kernel's source: each
    /// way PR 2148's review (r431) found to pass them with HD Audio left
    /// running (the call commented out, behind `if false`, after an early
    /// reset, and the unsolicited responses' turning off commented out)
    /// fails them now, as does a stop of HD Audio in the fault path's reset.
    #[test]
    fn the_hd_audio_shutdown_checks_fail_on_each_way_around_them() {
        let efi = include_str!("../../../kernel/src/efi.rs");
        let call = "    crate::hda::shutdown();\n    crate::nvme::shutdown();\n";
        let in_reset = |with: &str| {
            efi.replacen(
                call,
                &call.replacen("    crate::hda::shutdown();", with, 1),
                1,
            )
        };
        let early =
            "pub fn reset() -> ! {\n    if crate::test_boot() {\n        reset_now()\n    }\n";
        let efis = [
            ("commented out", in_reset("    // crate::hda::shutdown();")),
            (
                "behind if false",
                in_reset("    if false { crate::hda::shutdown(); }"),
            ),
            (
                "in a block",
                in_reset("    if false {\n        crate::hda::shutdown();\n    }"),
            ),
            (
                "an early reset",
                efi.replacen("pub fn reset() -> ! {\n", early, 1),
            ),
            (
                "stopped in the fault path's reset",
                efi.replacen(
                    "fn reset_now() -> ! {\n",
                    "fn reset_now() -> ! {\n    crate::hda::shutdown();\n",
                    1,
                ),
            ),
        ];
        assert_eq!(orderly_resets_stop_hd_audio(efi), Ok(()));
        for (how, edited) in &efis {
            assert_ne!(edited, efi, "{how}: the edit does not apply");
            assert!(
                orderly_resets_stop_hd_audio(edited).is_err(),
                "{how}: passes"
            );
        }
        let hda = include_str!("../../../kernel/src/hda.rs");
        let off = "        r.controller.disable_unsolicited();\n";
        let hdas = [
            (
                "commented out",
                "        // r.controller.disable_unsolicited();\n",
            ),
            (
                "in a block",
                "        if false {\n            r.controller.disable_unsolicited();\n        }\n",
            ),
        ];
        assert_eq!(hd_audio_shutdown_turns_unsolicited_off(hda), Ok(()));
        for (how, with) in hdas {
            let edited = hda.replacen(off, with, 1);
            assert_ne!(edited, hda, "{how}: the edit does not apply");
            let checked = hd_audio_shutdown_turns_unsolicited_off(&edited);
            assert!(checked.is_err(), "{how}: passes");
        }
    }

    /// The kernel tells a controller's jack service whether a tone plays from
    /// the controller's own tone, in one place: two literals once could be
    /// swapped and pass every test, leaving a controller kept for its jacks
    /// alone running past shutdown, or the tone stopped (PR 2148's review,
    /// r431).
    #[test]
    fn the_jack_service_knows_the_tone_from_the_controllers_own() {
        let hda = include_str!("../../../kernel/src/hda.rs");
        let lines = code_lines(hda);
        let made: Vec<&&str> = lines
            .iter()
            .filter(|l| l.contains("JackService::new("))
            .collect();
        assert_eq!(made.len(), 1, "JackService made in {} places", made.len());
        assert!(
            made[0].contains("JackService::new(jacks, tone.is_some())"),
            "{:?}",
            made[0]
        );
    }

    /// `fs-powercut` fails a boot whose churn stopped on an error before the
    /// cut, and its cut is armed only by the line the kernel logs once
    /// filecheck has committed actions after the cut before, so no cut lands
    /// on an idle disk (bug hunt 5 H5-5).
    #[test]
    fn every_powercut_lands_while_filecheck_makes_actions() {
        let cases = test_cases();
        let cut = cases
            .iter()
            .find(|case| case.name == "fs-powercut")
            .unwrap();
        assert!(cut.cuts > 0);
        let forbidden = cut.forbidden();
        let failed = "[filecheck] filecheck: FAIL commit of action 2000005: Error(NoSpace)";
        assert!(forbidden.iter().any(|text| failed.contains(text)));
        // The kernel logs the cut's line only after `churning-<boot>`, which
        // filecheck leaves after its first actions.
        let kernel = include_str!("../../../kernel/src/files_tests.rs");
        let churn = kernel.split("pub fn churn(").nth(1).unwrap();
        let line = cut_line(u32::MAX).replace(&u32::MAX.to_string(), "{boot}");
        let waited = churn.find("wait_for(&format!(\"churning-{boot}\"))");
        let logged = churn.find(&format!("log!(\"{line}\")"));
        assert!(
            matches!((waited, logged), (Some(w), Some(l)) if w < l),
            "the kernel's churn does not log {line:?} after churning-<boot>"
        );
        let filecheck = include_str!("../../../user/src/bin/filecheck/cut.rs");
        assert!(filecheck.contains("mark(home, &format!(\"churning-{boot}\"))"));
        // The last boot, which must pass, shows the line too.
        let last = cut_line(cut.cuts + 1);
        assert!(cut.expect.iter().any(|text| text.contains(last.as_str())));
    }

    /// The kernel drops an `updated.<key>=` word whose key is not in its
    /// `UPDATED_TEST_WORDS`, so a case that passes one the list lacks boots
    /// without it: `update-online-resume`'s `retries=0` was dropped that way and
    /// `updated` tried the cut again.
    #[test]
    fn every_updated_word_a_case_passes_is_one_the_kernel_hands_on() {
        let kernel = include_str!("../../../kernel/src/selftest/updated.rs");
        let list = kernel
            .split("const UPDATED_TEST_WORDS")
            .nth(1)
            .and_then(|rest| rest.split_once("= [")?.1.split_once("];"))
            .map(|(list, _)| list)
            .expect("the kernel lists the updated.<key>= words it hands on");
        let allowed: Vec<&str> = list.split('"').skip(1).step_by(2).collect();
        let mut passed = 0;
        for case in test_cases() {
            let mut link = Some(case);
            while let Some(boot) = link {
                let keys = boot
                    .cmdline
                    .split_whitespace()
                    .filter_map(|word| word.strip_prefix("updated."))
                    .filter_map(|word| word.split_once('=').map(|(key, _)| key));
                for key in keys {
                    passed += 1;
                    assert!(
                        allowed.contains(&key),
                        "{}: updated.{key}= is dropped by the kernel",
                        boot.name
                    );
                }
                link = boot.then;
            }
        }
        // `update-window` passes three and `update-online-resume` one: the walk
        // reaches both, so a rename of the prefix cannot leave it checking nothing.
        assert!(passed >= 4, "only {passed} updated.<key>= words checked");
    }

    /// A model case keeps the model's share and gets the case floor, not the
    /// 512 MiB base, beneath it: 512 MiB more than the model formula.
    #[test]
    fn a_model_case_gets_the_case_floor_under_its_model() {
        let model = crate::disk::memory_mib_for(crate::disk::GGUF_LEN as u64);
        assert_eq!(
            with_case_room(model),
            model + CASE_MEMORY_MIB - crate::disk::BASE_MEMORY_MIB
        );
        assert!(with_case_room(model) >= model + 512);
    }

    /// Agents' close (X2 in `docs/plans/agents-os.md`): each boot case its
    /// rows name is one `cargo xtask test` boots, under KVM and TCG, so
    /// `ci.yml`'s shards deal it out.
    #[test]
    fn every_agents_row_case_is_in_the_shards() {
        let booted: HashSet<&str> = test_cases().iter().map(|case| case.name).collect();
        let kvm_only: HashSet<&str> = test_cases()
            .iter()
            .filter(|case| case.kvm_only)
            .map(|case| case.name)
            .collect();
        let named: HashSet<&str> = named_only().iter().map(|case| case.name).collect();
        for case in [
            "act-undo",
            "agent-badge",
            "agent-preempt",
            "agent-spill",
            "agent-quota",
            "mem-volume",
            "mem-volume-all",
            "mem-remember",
            "mem-forgets",
            "mem-settings",
            "search-index",
            "search-files",
            "search-inject",
            "goal-run",
            "goal-set",
            "goal-checkin",
            "goal-answer",
            "agent-pkg-run",
            "agent-pkg-install",
            "agent-net-budget",
            "maint-propose",
        ] {
            assert!(booted.contains(case), "{case} is in no lane");
            assert!(!named.contains(case), "{case} is booted only when named");
            assert!(!kvm_only.contains(case), "{case} skips the TCG shards");
        }
    }
}
