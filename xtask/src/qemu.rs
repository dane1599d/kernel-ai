//! Building QEMU command lines and running QEMU, interactively or as a test.

use crate::disk::{BASE_MEMORY_MIB, ModelDisk};
use crate::options::Sizing;
use crate::{Accel, Firmware};
use std::net::TcpListener;
use std::path::Path;
use std::process::Command;
use std::thread;

mod boot;
mod console;
mod keys;
mod limits;
pub mod net;
mod retry;
mod run;
mod shutdown;

#[cfg(test)]
pub use boot::boot_from_disk_on;
pub use boot::{
    BootDisk, boot_from_disk, boot_from_image, boot_from_slots, esp_on_virtio, import_disk_args,
    update_disk_args,
};
#[cfg(test)]
use console::ci_warning;
pub use console::{REPLY, from_programs, without_stamp};
#[cfg(test)]
use keys::Typist;
pub use limits::Limit;
#[cfg(test)]
use net::command_word;
use net::{NET_DEVICE, USER_NET};
pub use net::{forward_https, input_args, net_behind_bridge, net_without_vectors, netdev_from_env};
pub use run::{TestRun, run_test};

/// QEMU exit status for `isa-debug-exit` value 0x10: (0x10 << 1) | 1.
pub(crate) const QEMU_PASS: i32 = 33;
/// CPUs in the VM unless `--cpus` says otherwise. Emulation (TCG) gets no more CPUs
/// than the host has cores: on an overcommitted host, virtual CPUs wait for host
/// scheduling, which looks like guest latency the kernel cannot control. KVM
/// tolerates overcommit far better. `--cpus` is taken as given, up to the kernel's 8.
const DEFAULT_CPUS: usize = 4;

pub fn vm_cpus(accel: Accel, sizing: Sizing) -> usize {
    if let Some(cpus) = sizing.cpus {
        return cpus;
    }
    let host = thread::available_parallelism().map_or(1, usize::from);
    match accel {
        Accel::Tcg | Accel::Auto => DEFAULT_CPUS.min(host.max(1)),
        Accel::Kvm | Accel::Whpx => DEFAULT_CPUS,
    }
}

/// The VM `run` boots: [`model_sizing`] on this host with a model disk.
pub fn run_sizing(accel: Accel, sizing: Sizing, model: bool) -> Sizing {
    match model {
        true => {
            let host = thread::available_parallelism().map_or(1, usize::from);
            model_sizing(accel, sizing, host)
        }
        false => sizing,
    }
}

/// `run` with a model disk (L6): unless `--cpus` says otherwise, every host core
/// up to the kernel's 8 under KVM or WHPX, since the engine runs one worker per
/// vCPU; emulation keeps [`vm_cpus`]'s default.
fn model_sizing(accel: Accel, sizing: Sizing, host: usize) -> Sizing {
    match (sizing.cpus, accel) {
        (None, Accel::Kvm | Accel::Whpx) => Sizing {
            cpus: Some(host.clamp(1, crate::options::MAX_VM_CPUS)),
            ..sizing
        },
        _ => sizing,
    }
}

/// Guest memory in MiB: `--mem` when given, but never less than the model disk
/// (or the base 512 MiB without one) needs.
pub fn vm_memory_mib(disk: Option<&ModelDisk>, sizing: Sizing) -> u64 {
    let needed = disk.map_or(BASE_MEMORY_MIB, ModelDisk::memory_mib);
    sizing.mem_mib.map_or(needed, |asked| asked.max(needed))
}

/// QEMU runs with `target/` as its working directory, so drive paths stay relative
/// and free of drive-letter colons, which QEMU's option parser would misread. A
/// model disk is the exception, attached by an absolute path in a JSON
/// `-blockdev` (see `disk.rs`), with guest memory sized for it.
/// Every VM gets a virtio network card on QEMU's user-mode network: the guest is
/// 10.0.2.15, and 10.0.2.2 reaches the host's 127.0.0.1.
pub fn args(
    firmware: &Firmware,
    accel: Accel,
    headless: bool,
    disk: Option<&ModelDisk>,
    sizing: Sizing,
) -> Vec<String> {
    let memory = format!("{}M", vm_memory_mib(disk, sizing));
    // G56: `--no-8042` takes the 8042 away, and QEMU's FADT then says so;
    // G57: `--no-hpet` the HPET, and its ACPI table with it.
    let machine = match (sizing.no_8042, sizing.no_hpet) {
        (false, false) => "q35",
        (true, false) => "q35,i8042=off",
        (false, true) => "q35,hpet=off",
        (true, true) => "q35,i8042=off,hpet=off",
    };
    // The IOMMU before every PCI device, so it takes the first free slot
    // (00:02.0, as acpitables' IVRS fixtures were captured).
    let iommu: &[&str] = if sizing.iommu {
        &["-device", "amd-iommu"]
    } else {
        &[]
    };
    let mut args: Vec<String> = [
        "-machine",
        machine,
        "-m",
        memory.as_str(),
        "-no-reboot",
        "-serial",
        "stdio",
        "-device",
        "isa-debug-exit,iobase=0xf4,iosize=0x04",
        // The hardware watchdog (ADR 0008 §5): the kernel arms it from the PCI
        // bind on a boot of slot A or B whose lever runs, keeps it armed only
        // for a trial, and its reset is QEMU's default action. At slot 0x1e,
        // which q35 leaves free, so no other device's address moves.
        "-device",
        "i6300esb,addr=0x1e",
        "-netdev",
        USER_NET,
        "-device",
        NET_DEVICE,
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    for (at, word) in iommu.iter().enumerate() {
        args.insert(2 + at, word.to_string());
    }
    args.push("-smp".into());
    args.push(vm_cpus(accel, sizing).to_string());
    args.push("-drive".into());
    args.push(format!(
        "if=pflash,format=raw,readonly=on,file={}",
        firmware.code.display()
    ));
    args.push("-drive".into());
    args.push("if=pflash,format=raw,file=ovmf-vars.fd".into());
    debug_assert!(firmware.vars.ends_with("ovmf-vars.fd"));
    args.push("-drive".into());
    args.push(ESP_DRIVE.into());
    if let Some(disk) = disk {
        args.extend(disk.qemu_args());
    }
    let accel_name = match accel {
        Accel::Kvm => "kvm",
        Accel::Whpx => "whpx",
        Accel::Tcg | Accel::Auto => "tcg",
    };
    // -cpu max exposes SMEP, SMAP and UMIP wherever the accelerator can;
    // `--cpu-model` names a real core's set instead (G56).
    let cpu = sizing.cpu_model.unwrap_or("max");
    args.extend([
        "-accel".into(),
        accel_name.into(),
        "-cpu".into(),
        cpu.into(),
    ]);
    if headless {
        args.extend(["-display".into(), "none".into()]);
    }
    args
}

/// The directory ESP, as QEMU's virtual FAT drive.
const ESP_DRIVE: &str = "format=raw,file=fat:rw:esp";

/// Asks the OS for a free local port. QEMU binds it right after, so a clash is unlikely.
pub fn free_port() -> Result<u16, String> {
    TcpListener::bind(("127.0.0.1", 0))
        .and_then(|listener| listener.local_addr())
        .map(|addr| addr.port())
        .map_err(|e| format!("cannot find a free port for the QEMU monitor: {e}"))
}

pub fn run_interactive(qemu: &Path, args: &[String], target_dir: &Path) -> Result<(), String> {
    let status = Command::new(qemu)
        .current_dir(target_dir)
        .args(args)
        .status()
        .map_err(|e| format!("cannot start QEMU: {e}"))?;
    println!("xtask: QEMU exited with {status}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        Typist, ci_warning, command_word, forward_https, from_programs, input_args, model_sizing,
        without_stamp,
    };
    use crate::Firmware;
    use crate::cases::{TestCase, case};
    use std::path::PathBuf;

    /// A power-off or reset case gets a QMP socket for its verdict, and may not
    /// share it with `@` lines.
    #[test]
    fn a_power_off_or_reset_case_gets_qmp_and_sends_no_at_lines() {
        for (powers_off, resets) in [(true, false), (false, true)] {
            let judged = TestCase {
                powers_off,
                resets,
                ..case("judged", "test=power-off")
            };
            let (args, port) = input_args(&judged, false).unwrap();
            assert!(port.is_some());
            assert!(args.iter().any(|arg| arg == "-qmp"));
            let typed = TestCase {
                powers_off,
                resets,
                keys: &[&["@{\"execute\":\"stop\"}"]],
                ..case("typed", "test=power-off")
            };
            let refused = input_args(&typed, false).unwrap_err();
            assert!(refused.contains("cannot send @ lines"), "{refused}");
        }
        assert_eq!(input_args(&case("plain", "test=x"), false).unwrap().1, None);
    }

    /// G56: with no 8042, a case that types keys gets a USB keyboard; one that
    /// types none, or brings its own, gets no other.
    #[test]
    fn with_no_8042_a_case_that_types_gets_a_usb_keyboard() {
        let keyboards = |case: &TestCase, no_8042| {
            let (args, _) = input_args(case, no_8042).unwrap();
            args.iter()
                .filter(|arg| arg.starts_with("usb-kbd,"))
                .count()
        };
        let typed = TestCase {
            keys: &[&["k", "a", "i", "ret"]],
            ..case("typed", "test=sched")
        };
        assert_eq!(keyboards(&typed, true), 1);
        assert_eq!(keyboards(&typed, false), 0);
        assert_eq!(keyboards(&case("plain", "test=x"), true), 0);
        // Its own keyboard, options and all, is the only one.
        for usb in [&["usb-kbd", "usb-tablet"][..], &["usb-kbd,id=kbd1,port=1"]] {
            assert_eq!(keyboards(&TestCase { usb, ..typed }, true), 1, "{usb:?}");
        }
    }

    /// An `hda` case gets ICH6's HD Audio controller, QEMU's duplex codec on
    /// its link, and a WAV backend for the codec's output.
    #[test]
    fn an_hda_case_gets_the_controller_codec_and_a_wav() {
        let hda = TestCase {
            hda: true,
            ..case("hda", "test=hda")
        };
        let (args, port) = input_args(&hda, false).unwrap();
        assert_eq!(port, None);
        assert_eq!(
            args,
            [
                "-audiodev",
                "wav,id=kai-audio,path=hda.wav",
                "-device",
                "intel-hda,id=kai-hda",
                "-device",
                "hda-duplex,bus=kai-hda.0,audiodev=kai-audio",
            ]
        );
        let (plain, _) = input_args(&case("plain", "test=x"), false).unwrap();
        assert!(plain.is_empty());
    }

    /// A stamped line matches as the same line without its stamp; a program's
    /// `[name] ` and anything stamp-like but not a stamp stay.
    #[test]
    fn a_stamp_comes_off_and_nothing_else_does() {
        assert_eq!(without_stamp("[12.345 h12.340] boot-ok"), "boot-ok");
        assert_eq!(
            without_stamp("[0.004 h0.004] [shell] script 1 ran"),
            "[shell] script 1 ran"
        );
        assert!(from_programs(without_stamp("[1.000 h1.000] [fs] fs: up")));
        assert!(!from_programs(without_stamp("[1.000 h1.000] fs: up")));
        for kept in [
            "[shell] script 1 ran",
            "[12.345] boot-ok",
            "[12.34 h12.340] x",
            "[a.345 h1.000] x",
            "[1.000 h1.000]boot-ok",
            "",
        ] {
            assert_eq!(without_stamp(kept), kept);
        }
    }
    use crate::Accel;
    use crate::options::Sizing;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::thread;

    /// The relay's path is one shell word in the `cmd:`, and its commas are
    /// doubled for QEMU's option parser (K's review of #753).
    #[test]
    fn the_relay_path_survives_quotes_and_commas() {
        assert_eq!(command_word("/a b/x"), "'/a b/x'");
        assert_eq!(command_word("/it's,here"), "'/it'\\''s,,here'");
        let mut args = vec!["-netdev".to_string(), "user,id=net0".to_string()];
        forward_https(&mut args, std::path::Path::new("/t/xtask"), 4321);
        assert_eq!(
            args[1],
            "user,id=net0,guestfwd=tcp:10.0.2.100:443-cmd:'/t/xtask' relay 127.0.0.1:4321"
        );
    }

    /// A monitor that serves one client at a time, as QEMU's does: stages sent
    /// together arrive in order, and the second does not even connect while the
    /// first is typing.
    #[test]
    fn stages_sent_together_are_typed_in_order_and_one_at_a_time() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let monitor = thread::spawn(move || {
            let (mut seen, mut early, mut waiting) = (Vec::new(), false, None);
            for _ in 0..2 {
                let client = match waiting.take() {
                    Some(client) => client,
                    None => listener.accept().unwrap().0,
                };
                let mut lines = BufReader::new(client).lines().map_while(Result::ok);
                seen.extend(lines.next());
                // The first key is in: nobody else may be waiting to be served.
                listener.set_nonblocking(true).unwrap();
                if let Ok((other, _)) = listener.accept() {
                    other.set_nonblocking(false).unwrap();
                    (early, waiting) = (true, Some(other));
                }
                listener.set_nonblocking(false).unwrap();
                seen.extend(lines);
            }
            (seen, early)
        });
        let mut typist = Typist::new(port, None);
        typist.send(&["a", "b"]);
        typist.send(&["c"]);
        let (seen, early) = monitor.join().unwrap();
        assert_eq!(seen, ["sendkey a", "sendkey b", "sendkey c"]);
        assert!(!early, "the second stage connected during the first");
    }

    #[test]
    fn program_output_is_told_apart_from_kernel_lines() {
        assert!(from_programs("[llm] up (restart 0)"));
        assert!(from_programs("kai> [shell] terminal: ready for keys"));
        assert!(from_programs("= boot-ok"));
        assert!(from_programs("kai> ! stopped: time limit"));
        assert!(!from_programs("terminal: ready for keys"));
        assert!(!from_programs("kai> terminal: ready for keys"));
        assert!(!from_programs("boot-ok"));
        assert!(from_programs(
            "? It changes set_policy (no undo). Go ahead? y/n, or show"
        ));
        assert!(from_programs("run script 12? y/n> = boot-ok"));
        assert!(!from_programs(
            "run script 1? y/n> terminal: ready for keys"
        ));
        assert!(from_programs(
            "start trial 2? yes/no> [shell] tune 2: trial 1 started"
        ));
        assert!(!from_programs(
            "start trial 2? yes/no> tune-demo: ready for keys"
        ));
    }

    #[test]
    fn only_a_kernel_line_becomes_a_ci_warning() {
        assert_eq!(
            ci_warning("ci-warning: desk-perf ungated (runner 2.8x slow)\r"),
            Some("desk-perf ungated (runner 2.8x slow)")
        );
        assert_eq!(ci_warning("[desktop] ci-warning: anything"), None);
        assert_eq!(ci_warning("kai> = ci-warning: anything"), None);
        assert_eq!(ci_warning("desk-perf: ci-warning: not at the start"), None);
        assert_eq!(ci_warning("ci-warning: "), None);
    }

    #[test]
    fn screen_rows_never_count_as_kernel_lines() {
        assert!(from_programs("screen: 4|terminal: ready for keys"));
        assert!(from_programs("screen: cursor 4 8"));
        assert!(!from_programs("terminal: ready for keys"));
    }

    #[test]
    fn edit_and_apply_prompts_are_stripped_too() {
        assert!(from_programs("edit notes> = ok built e1 from 2"));
        assert!(from_programs(
            "apply e1 to notes? yes/no> = ok probation e1 (3 calls)"
        ));
        assert!(!from_programs("edit notes> boot-ok"));
        assert!(!from_programs("apply e1 to notes? yes/no> boot-ok"));
        assert!(!from_programs("edit Notes> = x"));
    }

    #[test]
    fn a_model_gets_every_host_core_up_to_eight_under_acceleration() {
        let none = Sizing::default();
        let cpus = |accel, host| model_sizing(accel, none, host).cpus;
        assert_eq!(cpus(Accel::Kvm, 16), Some(8));
        assert_eq!(cpus(Accel::Whpx, 6), Some(6));
        assert_eq!(cpus(Accel::Tcg, 16), None);
        let asked = Sizing {
            cpus: Some(2),
            ..none
        };
        assert_eq!(model_sizing(Accel::Kvm, asked, 16).cpus, Some(2));
    }

    #[test]
    fn qemu_args_use_relative_drives_and_debug_exit() {
        let firmware = Firmware {
            code: PathBuf::from("code.fd"),
            vars: PathBuf::from("target/ovmf-vars.fd"),
        };
        let list = super::args(&firmware, Accel::Tcg, true, None, Default::default());
        assert!(list.contains(&"format=raw,file=fat:rw:esp".to_string()));
        // On virtio-blk the drive is the same directory, booted first, at an
        // address no other device has.
        let mut virtio = list.clone();
        super::esp_on_virtio(&mut virtio).unwrap();
        assert!(virtio.windows(4).any(|w| {
            w == [
                "-drive",
                "if=none,id=esp,format=raw,file=fat:rw:esp",
                "-device",
                "virtio-blk-pci,drive=esp,serial=kai-esp,addr=0x1d,bootindex=0",
            ]
        }));
        assert_eq!(virtio.len(), list.len() + 2);
        assert!(list.windows(2).any(|w| w[0] == "-m" && w[1] == "512M"));
        let sized = Sizing {
            cpus: Some(8),
            mem_mib: Some(6144),
            ..Sizing::default()
        };
        let big = super::args(&firmware, Accel::Kvm, true, None, sized);
        assert!(big.windows(2).any(|w| w[0] == "-m" && w[1] == "6144M"));
        assert!(big.windows(2).any(|w| w[0] == "-smp" && w[1] == "8"));
        let small = Sizing {
            mem_mib: Some(256),
            ..Sizing::default()
        };
        // Never below what the base system (or a model disk) needs.
        let floor = super::args(&firmware, Accel::Kvm, true, None, small);
        assert!(floor.windows(2).any(|w| w[0] == "-m" && w[1] == "512M"));
        assert!(!list.iter().any(|arg| arg == "-blockdev"));
        assert!(list.contains(&"isa-debug-exit,iobase=0xf4,iosize=0x04".to_string()));
        assert!(list.windows(2).any(|w| w[0] == "-accel" && w[1] == "tcg"));
        assert!(
            list.windows(2)
                .any(|w| w[0] == "-display" && w[1] == "none")
        );
        assert!(list.windows(2).any(|w| w[0] == "-machine" && w[1] == "q35"));
        assert!(list.windows(2).any(|w| w[0] == "-cpu" && w[1] == "max"));
    }

    #[test]
    fn a_board_shape_names_the_cpu_model_and_drops_the_8042() {
        let firmware = Firmware {
            code: PathBuf::from("code.fd"),
            vars: PathBuf::from("target/ovmf-vars.fd"),
        };
        let shaped = Sizing {
            cpu_model: Some("EPYC-Genoa"),
            no_8042: true,
            no_hpet: true,
            ..Sizing::default()
        };
        let list = super::args(&firmware, Accel::Kvm, true, None, shaped);
        assert!(
            list.windows(2)
                .any(|w| w[0] == "-cpu" && w[1] == "EPYC-Genoa")
        );
        assert!(
            list.windows(2)
                .any(|w| w[0] == "-machine" && w[1] == "q35,i8042=off,hpet=off")
        );
    }

    /// The IOMMU comes right after the machine, ahead of every device, and
    /// only for a case that asks.
    #[test]
    fn an_iommu_case_gets_amd_iommu_ahead_of_the_devices() {
        let firmware = Firmware {
            code: PathBuf::from("code.fd"),
            vars: PathBuf::from("target/ovmf-vars.fd"),
        };
        let sizing = Sizing {
            iommu: true,
            ..Sizing::default()
        };
        let list = super::args(&firmware, Accel::Kvm, true, None, sizing);
        assert_eq!(list[..4], ["-machine", "q35", "-device", "amd-iommu"]);
        let plain = super::args(&firmware, Accel::Kvm, true, None, Sizing::default());
        assert!(!plain.iter().any(|w| w == "amd-iommu"));
    }
}

/// `-rtc base=` the host's UTC time plus `ahead`, for a boot whose firmware
/// date must be later than the boot before it on the same disk (`memvol`'s
/// second boot); none without one, and QEMU's clock is the host's.
pub fn rtc_args(ahead: Option<std::time::Duration>) -> Vec<String> {
    let Some(ahead) = ahead else {
        return Vec::new();
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    vec![
        "-rtc".into(),
        format!("base={}", utc((now + ahead).as_secs())),
    ]
}

/// `secs` since 1970 as QEMU's `YYYY-MM-DDTHH:MM:SS`, UTC (Howard Hinnant's
/// days-to-civil).
fn utc(secs: u64) -> String {
    let (days, rest) = ((secs / 86_400) as i64, secs % 86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let (h, m, s) = (rest / 3600, rest / 60 % 60, rest % 60);
    format!("{year:04}-{month:02}-{day:02}T{h:02}:{m:02}:{s:02}")
}

#[cfg(test)]
mod rtc_tests {
    #[test]
    fn utc_writes_qemus_date() {
        assert_eq!(super::utc(0), "1970-01-01T00:00:00");
        assert_eq!(super::utc(951_782_400 + 3_661), "2000-02-29T01:01:01");
        assert_eq!(super::utc(1_798_761_599), "2026-12-31T23:59:59");
        assert!(super::rtc_args(None).is_empty());
    }
}
