//! `cargo xtask release-boot --image PATH --model PATH [--accel kvm|tcg]
//! [--timeout SECS]`: boots a release image as it is (the release itself
//! once `release/pkgrepo` is committed, else a `release-image --test-root`
//! one), its one disk on virtio-blk, with the model file attached read-only as the
//! import disk (`kai-import`), and passes once a person's first steps are done,
//! none slower than its limit ([`crate::cases::release::RELEASE_BOOT`]): the
//! model imported, chosen and asked, and a file saved and found after a restart.
//! With no `test=` mode the kernel never exits by itself, so QEMU is stopped
//! then. `release.yml` runs it.
//!
//! A fresh image's first boot is the recovery install: R finds no boot record,
//! installs the release in `kai-a` and `kai-b` as trials, arms `kai-a` and
//! resets. So this boot, unlike the cases', runs without `-no-reboot`: the
//! same QEMU, disk and firmware variables go on into `kai-a`, as a person's
//! VM does, and the desk and the keys come on that boot. The keys wait for
//! `slots: up in kai-a`, which R's boot never prints: R's desktop may print
//! `desktop: claimed` just before its reset, and keys sent then are lost.

use crate::cases::release::{RELEASE_BOOT, RELEASE_DOWNLOAD};
use crate::options::{Accel, Sizing};
use crate::pkgrepo::models;
use crate::qemu::{self, TestRun};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

const USAGE: &str =
    "usage: cargo xtask release-boot --image PATH --model PATH [--accel kvm|tcg] [--timeout SECS]";
/// Three starts, an import, an answer and the typing: about a minute under KVM.
const DEFAULT_TIMEOUT_S: u64 = 300;
/// `--model download`: no import disk, and the same steps with the model
/// downloaded from Hugging Face inside the system ([`RELEASE_DOWNLOAD`]). It
/// needs the internet, so only `release-boot-weekly.yml` runs it.
const DOWNLOAD: &str = "download";

struct Args {
    image: PathBuf,
    model: PathBuf,
    accel: Accel,
    timeout: Duration,
}

fn parse(args: &[String]) -> Result<Args, String> {
    let (mut image, mut model) = (None, None);
    let (mut accel, mut timeout) = (Accel::Auto, Duration::from_secs(DEFAULT_TIMEOUT_S));
    let mut words = args.iter();
    while let Some(flag) = words.next() {
        let value = words.next().ok_or(USAGE)?;
        match flag.as_str() {
            "--image" => image = Some(PathBuf::from(value)),
            "--model" => model = Some(PathBuf::from(value)),
            "--accel" => {
                accel = match value.as_str() {
                    "kvm" => Accel::Kvm,
                    "tcg" => Accel::Tcg,
                    _ => return Err(USAGE.into()),
                }
            }
            "--timeout" => {
                let secs = value
                    .parse()
                    .map_err(|_| format!("{value} is not seconds"))?;
                timeout = Duration::from_secs(secs);
            }
            _ => return Err(USAGE.into()),
        }
    }
    Ok(Args {
        image: image.ok_or(USAGE)?,
        model: model.ok_or(USAGE)?,
        accel,
        timeout,
    })
}

pub fn main(args: &[String]) -> Result<(), String> {
    let args = parse(args)?;
    let signed = models::release_test()?.remove(0);
    let download = args.model == Path::new(DOWNLOAD);
    let length = match download {
        true => signed.length,
        false => fs::metadata(&args.model)
            .map_err(|e| format!("cannot read {}: {e}", args.model.display()))?
            .len(),
    };
    if length != signed.length {
        return Err(format!(
            "{} is {length} bytes; {} is {}",
            args.model.display(),
            signed.id,
            signed.length
        ));
    }
    let absolute = |path: &PathBuf| {
        fs::canonicalize(path).map_err(|e| format!("cannot find {}: {e}", path.display()))
    };
    let image = absolute(&args.image)?;
    let (case, model, got, from) = match download {
        true => (&RELEASE_DOWNLOAD, None, "downloaded", "from Hugging Face"),
        false => {
            let model = Some(absolute(&args.model)?);
            (&RELEASE_BOOT, model, "imported", "as the import disk")
        }
    };
    let target_dir = crate::workspace_root().join("target");
    fs::create_dir_all(&target_dir).map_err(|e| format!("cannot make target/: {e}"))?;
    let qemu = crate::find_qemu()?;
    let firmware = crate::find_firmware(&qemu, &target_dir)?;
    let accel = crate::resolve_accel(args.accel);
    let mut qemu_args = qemu_args(
        &firmware,
        accel,
        &image.to_string_lossy(),
        model.as_ref().map(|path| path.to_string_lossy()).as_deref(),
        signed.length,
    )?;
    let monitor = qemu::free_port()?;
    qemu_args.push("-monitor".into());
    qemu_args.push(format!("tcp:127.0.0.1:{monitor},server=on,wait=off"));
    println!(
        "xtask: release boot of {} with {} {from}",
        image.display(),
        signed.id
    );
    let run = TestRun {
        case,
        accel,
        timeout: args.timeout,
        monitor,
        qmp: None,
        exact: Vec::new(),
        contains: vec![
            format!(
                "updated: {got} {} ({}), {} bytes",
                signed.id,
                &signed.sha256[..12],
                signed.length
            ),
            String::from(PACKAGES_KEPT),
        ],
        cut: None,
        capture: None,
    };
    qemu::run_test(&qemu, &qemu_args, &target_dir, &run)
}

/// The release boot's QEMU arguments, short of the monitor: `image` as the
/// boot disk, `model` (`model_len` bytes) as the import disk, if any, no `-no-reboot`,
/// and the guest memory a person importing that model would get.
fn qemu_args(
    firmware: &crate::Firmware,
    accel: Accel,
    image: &str,
    model: Option<&str>,
    model_len: u64,
) -> Result<Vec<String>, String> {
    // Not the 512 MiB default: the full system plan, with the index service
    // (#1960), does not fit it, and Models sizes a person's VM by
    // `kabi::model::guest_mib`, so this boot gets what theirs would.
    let sizing = Sizing {
        mem_mib: Some(crate::disk::memory_mib_for(model_len)),
        ..Sizing::default()
    };
    let mut args = qemu::args(firmware, accel, true, None, sizing);
    // The first boot's reset, after the recovery install, restarts the VM.
    args.retain(|arg| arg != "-no-reboot");
    qemu::boot_from_disk(&mut args, image)?;
    if let Some(model) = model {
        args.extend(qemu::import_disk_args(model));
    }
    Ok(args)
}

/// What `pkg` prints when the image's repository does not check out, which
/// the release boot never shows (founder test 2, test 5): the image it boots
/// always carries a repository, the founder's once it is committed and a test
/// root's (`--test-root`) before. [`RELEASE_BOOT`]'s own `forbid` list holds
/// it (`crate::cases::FORBID`).
#[cfg(test)]
const PKG_FAIL: &str = "pkg: FAIL";
/// What `pkg` prints once the image's packages are checked and installed:
/// every package the release signs is kept, none refused, so the built-in
/// apps' rows are known before any app runs.
const PACKAGES_KEPT: &str = " kept and 0 refused; generation 1 is its packages: ";

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> Vec<String> {
        line.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn the_image_and_the_model_are_both_needed() {
        let both = parse(&words(
            "--image a.img --model m.gguf --accel kvm --timeout 60",
        ))
        .unwrap();
        assert_eq!(both.accel, Accel::Kvm);
        assert_eq!(both.timeout, Duration::from_secs(60));
        assert!(parse(&words("--image a.img")).is_err());
        assert!(parse(&words("--model m.gguf")).is_err());
        assert!(parse(&words("--image a.img --model m.gguf --accel whpx")).is_err());
        assert!(parse(&words("--image a.img --model")).is_err());
    }

    #[test]
    fn the_case_waits_on_named_lines_and_stops_on_its_lines() {
        for case in [&RELEASE_BOOT, &RELEASE_DOWNLOAD] {
            assert!(case.stops);
            assert_eq!(case.keys.len(), case.keys_on.len());
            assert!(case.expect.iter().all(|text| !text.is_empty()));
            assert_eq!(case.keys_on[0], crate::cases::release::KAI_A_UP);
            assert!(case.keys_on[0].contains("kai-a"));
            assert!(case.expect.contains(&crate::cases::release::KAI_A_UP));
            assert!(case.data.is_none() && case.import.is_none());
        }
    }

    /// The two stages the download boot changes, by number, are the import's.
    #[test]
    fn the_download_boot_changes_only_how_the_model_comes() {
        let (import, download) = (&RELEASE_BOOT, &RELEASE_DOWNLOAD);
        assert!(import.keys[1].ends_with(&["i", "m", "p", "o", "r", "t", "ret"]));
        assert_eq!(import.keys_on[3], "updated: imported ");
        for n in 0..import.keys.len() {
            assert_eq!(import.keys[n] == download.keys[n], n != 1, "stage {n}");
            assert_eq!(
                import.keys_on[n] == download.keys_on[n],
                n != 3,
                "stage {n}"
            );
        }
    }

    /// The model the case waits for and times is the one it imports.
    #[test]
    fn the_case_names_the_model_the_catalog_pins() {
        use crate::cases::release::{MODEL_BYTES, MODEL_KEPT};
        let signed = models::release_test().unwrap().remove(0);
        assert_eq!(MODEL_BYTES, signed.length);
        let kept = format!("updated: model {} kept", &signed.sha256[..12]);
        assert_eq!(MODEL_KEPT, kept);
    }

    /// The release boot's VM has the memory a person importing qwen3-0.6b
    /// would get (`kabi::model::guest_mib`), more than the 512 MiB default
    /// the full system plan outgrew with the index service (#1960).
    #[test]
    fn the_release_boot_gets_the_memory_a_person_importing_the_model_would() {
        let firmware = crate::Firmware {
            code: PathBuf::from("code.fd"),
            vars: PathBuf::from("target/ovmf-vars.fd"),
        };
        let signed = models::release_test().unwrap().remove(0);
        let args = |model| qemu_args(&firmware, Accel::Kvm, "r.img", model, signed.length).unwrap();
        let list = args(Some("m.gguf"));
        let mib = crate::disk::memory_mib_for(signed.length);
        assert!(mib > crate::disk::BASE_MEMORY_MIB);
        let memory: Vec<_> = list.windows(2).filter(|w| w[0] == "-m").collect();
        assert_eq!(memory.len(), 1);
        assert_eq!(memory[0][1], format!("{mib}M"));
        assert!(!list.iter().any(|arg| arg == "-no-reboot"));
        // The download boot is the same VM with no import disk.
        let bare = args(None);
        assert!(!bare.iter().any(|arg| arg.contains("import")));
        assert_eq!(bare, list[..bare.len()]);
    }

    /// `pkg: FAIL`, every case's other forbidden lines and an image with no
    /// packages are in the release boot's own `forbid` list, so no expected
    /// line may carry one.
    #[test]
    fn the_release_boot_forbids_pkg_fail() {
        assert!(RELEASE_BOOT.forbid.contains(&PKG_FAIL));
        assert!(
            crate::cases::FORBID
                .iter()
                .all(|text| RELEASE_BOOT.forbid.contains(text))
        );
        assert!(
            RELEASE_BOOT
                .forbid
                .contains(&crate::cases::release::NO_PACKAGES)
        );
        assert!(
            RELEASE_BOOT
                .expect
                .iter()
                .all(|line| !line.contains(PKG_FAIL))
        );
    }
}
