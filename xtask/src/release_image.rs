//! `cargo xtask release-image [--image-id SEED] [--out PATH]` (ADR 0009 D7, ADR 0008 section 8;
//! measured by spike S09-1 with S08-2): the release-profile slot disk a `v*`
//! tag ships (ESP, `kai-r`, `kai-a`, `kai-b`, an empty `kai-data` and an
//! unwritten `kai-cache`, `image/slots.rs`), with no model and an empty command
//! line, each slot holding release `release/seq`, and its size and SHA-256. It
//! holds only the programs and components the shipped plan can start
//! (`components::shipped`), and the kernel stripped. Two runners that
//! print the same hash have built the same image. `release/seq` is the committed
//! `release_seq` (ADR 0008 §2): it only rises, and `release.yml` refuses a tag
//! whose number is not above the last. `NOTICES.txt` is written beside it,
//! byte-identical to the image's copy, as the release's second asset.
//! `release.yml` runs it.
//!
//! When `release/pkgrepo/` is committed (P4 task 18's interim key files,
//! `release_repo`), the image carries it as `pkgrepo/`, checked first: its
//! `models` role, signed with the founder's `release.key`, names the catalog's
//! models, so they import. Its `1.root.json` is also the image's `kai.root.json`,
//! the root update disks and the online repository are checked against (root
//! ceremony step 6.1): one root for both. With none committed, the image has
//! neither, and imports nothing.
//!
//! `--test-root` builds the same image with one difference: a `pkgrepo/`
//! signed by a fresh test root, whose `packages` role lists this build's
//! packages and whose `models` role names the catalog's models
//! (`pkgrepo::release_test`), in place of the committed one. `kai.root.json`
//! stays the founder's. It exists for the case that boots the release and
//! gives it a model (`release_boot.rs`) while no repository is committed.
//! Each boot module's hash is printed, so `release.yml` can check that the two
//! builds differ only beneath `pkgrepo/`.
//!
//! `--image-id SEED` gives the disk, its partitions and `kai-data`'s volume
//! GUIDs of their own (ADR 0008 §1), so two installs in one PC do not share
//! one. Type GUIDs and every slot's bytes stay as they are. Without it the id
//! is the release's own, from `release/seq` ([`disk_id`]): two releases' disks
//! differ, and two runners still print one hash.

use crate::{components, esp, floatguard, image, options, userbuild};
use image::modules::{Image, TRUST_ANCHOR};
use std::fs;
use std::path::PathBuf;

/// The committed `release_seq`, `release/seq`: one positive number.
pub(crate) fn release_seq(root: &std::path::Path) -> Result<u32, String> {
    let path = root.join("release").join("seq");
    let text =
        fs::read_to_string(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    text.trim()
        .parse()
        .ok()
        .filter(|seq| *seq > 0)
        .ok_or_else(|| {
            format!(
                "{} holds {:?}, not a positive number",
                path.display(),
                text.trim()
            )
        })
}

/// The image's id: `seed` if one was given, else this release's own, so the
/// kernel can tell two releases' disks apart in one computer.
fn disk_id(seed: Option<String>, release_seq: u32) -> String {
    seed.unwrap_or_else(|| format!("{}-{release_seq}", image::slots::DISK_NAME))
}

pub fn main(args: &[String]) -> Result<(), String> {
    let root = crate::workspace_root();
    let Args {
        test_root,
        image_id,
        out,
    } = parse(args)?;
    let name = match test_root {
        true => "kernel-ai-test-root.img",
        false => "kernel-ai.img",
    };
    let out = out.unwrap_or_else(|| root.join("target").join(name));
    let release_seq = release_seq(&root)?;
    let image_id = disk_id(image_id, release_seq);
    let options = options::parse_args(&["build".into(), "--release".into()])?;
    let kernel = crate::build_kernel(&root, &options)?;
    floatguard::check(&kernel)?;
    let programs = userbuild::build_shipped(&root, &options)?;
    let target_dir = root.join("target");
    let mut modules = esp::boot_modules(&kernel, &programs, &root)?;
    let versions = components::build(&root)?;
    // The built-in apps as packages, packed from this build's own components:
    // the committed repository must sign exactly these entries, bytes and
    // index.
    let targets = crate::release_repo::packages::pack(&root, &versions)?;
    let packages = crate::release_repo::packages::built(&targets);
    modules.extend(versions);
    // Nothing the shipped plan cannot start ships.
    components::check_no_test_only(&modules)?;
    let record = image::slots::slot_record(&root, release_seq)?;
    // R's install and the commit read the slot's own `kai-slot 1` (`kernel/src/slots.rs`).
    modules.push(esp::Module {
        path: "kai.slot".into(),
        bytes: record.clone().into_bytes(),
    });
    let test = match test_root {
        true => Some(crate::pkgrepo::release_test(&targets)?),
        false => None,
    };
    let signed = crate::release_repo::committed(&root, Some(&targets))?;
    let committed = signed.is_some();
    let repository = repository(signed, test, &packages)?;
    let modules = image::modules::image_modules(Image::Release { committed }, modules, repository)?;
    // Again on the image as made: the repository's targets are in it now, so
    // a test agent's offer among them is refused too (r252).
    components::check_no_test_only(&modules)?;
    // No extra TLS root ships: a file in `netroots/` would be trusted for
    // every host by fetch and the model download, which have TLS alone
    // (K's review of #753).
    check_no_netroots(&modules)?;
    print_modules(&modules);
    let efi = crate::ensure_limine(&target_dir)?;
    let esp_dir = target_dir.join(match test_root {
        true => "release-esp-test-root",
        false => "release-esp",
    });
    esp::make_esp(&esp_dir, &kernel, &modules, &efi, "")?;
    let data_mib = image::slots::RELEASE_DATA_MIB;
    let bytes = image::slots::build_release(&esp_dir, &out, &record, data_mib, &image_id)?;
    println!("xtask: release_seq {release_seq}");
    println!("xtask: image id {image_id}");
    println!("xtask: kai-data {data_mib} MiB, partition 5");
    println!("xtask: kai-cache {} MiB, partition 6", installer::CACHE_MIB);
    let notices = out.with_file_name(crate::notices::FILE);
    esp::copy(&esp_dir.join(crate::notices::FILE), &notices)?;
    println!("xtask: release image {}", out.display());
    println!("xtask: size {bytes} bytes ({} MiB)", bytes >> 20);
    println!("xtask: sha256 {}", sha256_file(&out)?);
    // Each part's hash, so a mismatch between runners names the part that moved.
    for part in [
        "boot/kernel",
        "boot/kai.bundle",
        "NOTICES.txt",
        "EFI/BOOT/BOOTX64.EFI",
    ] {
        let path = esp_dir.join(part);
        let bytes = fs::read(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        println!(
            "xtask: part {part} {} {}",
            bytes.len(),
            crate::sha256_hex(&bytes)
        );
    }
    Ok(())
}

const USAGE: &str = "usage: cargo xtask release-image [--test-root] [--image-id SEED] [--out PATH]";

/// `release-image`'s options.
#[derive(Debug, Default, PartialEq, Eq)]
struct Args {
    test_root: bool,
    image_id: Option<String>,
    out: Option<PathBuf>,
}

/// The options in any order, each at most once.
fn parse(args: &[String]) -> Result<Args, String> {
    let mut parsed = Args::default();
    let mut rest = args.iter();
    while let Some(flag) = rest.next() {
        match flag.as_str() {
            "--test-root" if !parsed.test_root => parsed.test_root = true,
            "--image-id" if parsed.image_id.is_none() => {
                let seed = rest.next().ok_or(USAGE)?;
                image::image_id(seed)?;
                parsed.image_id = Some(seed.clone());
            }
            "--out" if parsed.out.is_none() => {
                parsed.out = Some(PathBuf::from(rest.next().ok_or(USAGE)?));
            }
            _ => return Err(USAGE.into()),
        }
    }
    Ok(parsed)
}

/// The modules for the image's repository: `signed`, the committed
/// `release/pkgrepo`, beneath `pkgrepo/` with `packages`' bytes, which it
/// signs, at their target paths, and the catalog's chunk lists, which it signs
/// too, and its root as [`TRUST_ANCHOR`]. `test`, `--test-root`'s repository,
/// replaces it beneath `pkgrepo/` only: [`TRUST_ANCHOR`] stays the founder's.
pub(crate) fn repository(
    signed: Option<crate::release_repo::RepoFiles>,
    test: Option<Vec<esp::Module>>,
    packages: &[(String, Vec<u8>)],
) -> Result<Vec<esp::Module>, String> {
    let mut modules = Vec::new();
    if let Some(files) = &signed {
        let (_, root) = files
            .iter()
            .find(|(path, _)| path == kaipkg::image::ROOT)
            .ok_or("the committed repository has no root")?;
        modules.push(esp::Module {
            path: TRUST_ANCHOR.into(),
            bytes: root.clone(),
        });
    }
    match (test, signed) {
        (Some(test), _) => modules.extend(test),
        (None, Some(mut files)) => {
            let targets = packages
                .iter()
                .map(|(path, bytes)| (format!("targets/{path}"), bytes.clone()));
            files.extend(targets);
            files.extend(crate::pkgrepo::models::image_lists()?);
            modules.extend(crate::pkgrepo::as_modules(crate::pkgrepo::Repository {
                files,
            })?)
        }
        (None, None) => println!(
            "xtask: no {} is committed: no models role",
            crate::release_repo::REPO
        ),
    }
    Ok(modules)
}

/// Fails an image with a module under `netroots/`: the extra TLS roots only
/// a boot case's bundle may carry (`cases::Https`, the HTTPS mock's CA).
fn check_no_netroots(modules: &[esp::Module]) -> Result<(), String> {
    match modules
        .iter()
        .find(|m| m.path.starts_with(kabi::net::NETROOTS))
    {
        Some(module) => Err(format!(
            "{} is an extra TLS root, which only a boot case's bundle may carry",
            module.path
        )),
        None => Ok(()),
    }
}

/// Each boot module's path, length and SHA-256, in path order: two builds
/// that differ only beneath `pkgrepo/` print the same lines but those.
fn print_modules(modules: &[esp::Module]) {
    let mut lines: Vec<String> = modules
        .iter()
        .map(|m| {
            let sha = crate::sha256_hex(&m.bytes);
            format!("xtask: module {} {} {sha}", m.path, m.bytes.len())
        })
        .collect();
    lines.sort();
    for line in lines {
        println!("{line}");
    }
}

/// The SHA-256 of the file at `path`, read a piece at a time: the image is
/// gigabytes, most of them `kai-data`'s free space.
fn sha256_file(path: &std::path::Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let shown = path.display();
    let mut file = fs::File::open(path).map_err(|e| format!("cannot read {shown}: {e}"))?;
    let mut hash = Sha256::new();
    let mut piece = vec![0u8; 1 << 20];
    loop {
        let n = file
            .read(&mut piece)
            .map_err(|e| format!("cannot read {shown}: {e}"))?;
        if n == 0 {
            break;
        }
        hash.update(&piece[..n]);
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn module(path: &str) -> esp::Module {
        esp::Module {
            path: path.into(),
            bytes: b"x".to_vec(),
        }
    }

    #[test]
    fn a_release_refuses_an_extra_tls_root() {
        let clean = [module("user/fetch.elf"), module("pkgrepo/root.json")];
        assert_eq!(check_no_netroots(&clean), Ok(()));
        let with_root = [module("user/fetch.elf"), module("netroots/1.der")];
        let refused = check_no_netroots(&with_root).unwrap_err();
        assert!(refused.contains("netroots/1.der"), "{refused}");
    }

    /// The committed repository's root is `kai.root.json` too, byte for byte,
    /// the packages it signs go beside it at their target paths, then the
    /// catalog's chunk lists, and `--test-root` swaps the repository alone.
    #[test]
    fn the_founders_root_is_the_trust_anchor_and_stays_under_a_test_root() {
        let signed = vec![
            (kaipkg::image::ROOT.to_string(), b"founder".to_vec()),
            ("metadata/timestamp.json".to_string(), b"ts".to_vec()),
        ];
        let packages = [("notes-1.0.0.kpkg".to_string(), b"kpkg".to_vec())];
        let real = repository(Some(signed.clone()), None, &packages).unwrap();
        let paths: Vec<&str> = real.iter().map(|m| m.path.as_str()).collect();
        assert_eq!(
            paths[..4],
            [
                TRUST_ANCHOR,
                "pkgrepo/metadata/1.root.json",
                "pkgrepo/metadata/timestamp.json",
                "pkgrepo/targets/notes-1.0.0.kpkg"
            ]
        );
        assert!(paths.len() > 4 && paths[4..].iter().all(|p| p.ends_with(".chunks")));
        assert_eq!(real[0].bytes, real[1].bytes);
        assert_eq!(real[3].bytes, b"kpkg");
        let test = vec![module("pkgrepo/metadata/1.root.json")];
        let tested = repository(Some(signed), Some(test), &packages).unwrap();
        assert_eq!(tested.len(), 2);
        assert_eq!(
            (tested[0].path.as_str(), &tested[0].bytes[..]),
            (TRUST_ANCHOR, &b"founder"[..])
        );
        assert_eq!(tested[1].bytes, b"x");
        assert!(repository(None, None, &packages).unwrap().is_empty());
    }

    #[test]
    fn its_options_come_in_any_order_once_each() {
        let args = |words: &[&str]| words.iter().map(|w| w.to_string()).collect::<Vec<_>>();
        assert_eq!(parse(&[]).unwrap(), Args::default());
        let all = parse(&args(&[
            "--out",
            "x.img",
            "--image-id",
            "pc-1",
            "--test-root",
        ]))
        .unwrap();
        assert_eq!(
            all,
            Args {
                test_root: true,
                image_id: Some("pc-1".into()),
                out: Some(PathBuf::from("x.img")),
            }
        );
        for bad in [
            &["--image-id"][..],
            &["--image-id", "a", "--image-id", "b"],
            &["--image-id", "--test-root"],
            &["--image-id", "--out", "x.img"],
            &["--out"],
            &["--test-root", "--test-root"],
            &["extra"],
        ] {
            assert!(parse(&args(bad)).is_err(), "{bad:?}");
        }
        assert!(image::image_id("pc-1").is_ok());
        // With none given, each release has its own, which is a valid seed.
        assert_eq!(disk_id(Some("pc-1".into()), 2), "pc-1");
        assert_ne!(disk_id(None, 1), disk_id(None, 2));
        assert!(image::image_id(&disk_id(None, u32::MAX)).is_ok());
        for seed in ["", "a b", "é", &"x".repeat(65), "-x", "--test-root"] {
            assert!(image::image_id(seed).is_err(), "{seed:?}");
        }
    }
}
