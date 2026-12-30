//! The boot drive: the ESP with Limine, the kernel and its modules, and `NOTICES.txt`.

use crate::{lines, notices, strip};
use std::fs;
use std::path::{Path, PathBuf};

/// A file Limine loads next to the kernel, at `boot/<path>` on the ESP.
pub struct Module {
    pub path: String,
    pub bytes: Vec<u8>,
}

/// The kernel's line table, then each user program and its line table.
pub fn boot_modules(
    kernel: &Path,
    programs: &[(&'static str, PathBuf)],
    root: &Path,
) -> Result<Vec<Module>, String> {
    let mut modules = vec![Module {
        path: "kernel.lines".into(),
        bytes: lines::build(kernel, root, lines::Scope::All)?,
    }];
    for (name, elf) in programs {
        let full = fs::read(elf).map_err(|e| format!("cannot read {}: {e}", elf.display()))?;
        let bytes = strip::for_boot(&full, strip::PROGRAM).map_err(|e| format!("{name}: {e}"))?;
        println!(
            "xtask: {name} {} KiB on the boot drive ({} KiB with debug info)",
            bytes.len() / 1024,
            full.len() / 1024
        );
        modules.push(Module {
            path: format!("user/{name}.elf"),
            bytes,
        });
        modules.push(Module {
            path: format!("user/{name}.lines"),
            bytes: lines::build(elf, root, lines::Scope::Workspace)?,
        });
    }
    Ok(modules)
}

/// The largest kernel a boot drive takes, stripped: a debug build is 12 MiB and
/// the release 4, where their debug info is over 70. Limine reads all of it at
/// every boot, and each slot holds a copy.
const KERNEL_MAX: usize = 16 << 20;

/// The one module Limine loads besides the kernel, under `boot/`.
pub const BUNDLE: &str = "kai.bundle";

pub fn limine_conf(cmdline: &str, module_paths: &[&str]) -> String {
    let mut conf = format!(
        "timeout: 0\n\n/{}\n    protocol: limine\n    path: boot():/boot/kernel\n    cmdline: {cmdline}\n",
        kabi::PRODUCT_NAME
    );
    for path in module_paths {
        conf.push_str(&format!("    module_path: boot():/boot/{path}\n"));
    }
    conf
}

/// Lays out the EFI system partition that QEMU exposes as a virtual FAT drive.
/// `kernel` is the full ELF cargo built; the drive gets it stripped (ADR 0008 §2).
pub fn make_esp<M: core::borrow::Borrow<Module>>(
    esp: &Path,
    kernel: &Path,
    modules: &[M],
    efi: &Path,
    cmdline: &str,
) -> Result<(), String> {
    if esp.exists() {
        fs::remove_dir_all(esp).map_err(|e| format!("cannot clear {}: {e}", esp.display()))?;
    }
    let boot_efi = esp.join("EFI").join("BOOT");
    let limine_dir = esp.join("boot").join("limine");
    let user_dir = esp.join("boot").join("user");
    for dir in [&boot_efi, &limine_dir, &user_dir] {
        fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    copy(efi, &boot_efi.join("BOOTX64.EFI"))?;
    let full = fs::read(kernel).map_err(|e| format!("cannot read {}: {e}", kernel.display()))?;
    let stripped = strip::for_boot(&full, strip::KERNEL).map_err(|e| format!("kernel: {e}"))?;
    if stripped.len() > KERNEL_MAX {
        return Err(format!(
            "the stripped kernel is {} bytes, more than the {KERNEL_MAX} a boot drive takes",
            stripped.len()
        ));
    }
    fs::write(esp.join("boot").join("kernel"), stripped)
        .map_err(|e| format!("cannot write the kernel: {e}"))?;
    // Every module goes into one `kai-bundle 1` (ADR 0008), so adding a program
    // never changes limine.conf.
    let files: Vec<(&str, &[u8])> = modules
        .iter()
        .map(M::borrow)
        .map(|m| (m.path.as_str(), m.bytes.as_slice()))
        .collect();
    let bundle = kaibundle::build(&files).map_err(|e| format!("kai.bundle: {e:?}"))?;
    fs::write(esp.join("boot").join(BUNDLE), &bundle)
        .map_err(|e| format!("cannot write {BUNDLE}: {e}"))?;
    fs::write(
        limine_dir.join("limine.conf"),
        limine_conf(cmdline, &[BUNDLE]),
    )
    .map_err(|e| format!("cannot write limine.conf: {e}"))?;
    // The notices the image owes (ADR 0009 D6), under a line naming this build.
    let root = crate::workspace_root();
    let text = fs::read_to_string(root.join(notices::FILE))
        .map_err(|e| format!("cannot read {}: {e}", notices::FILE))?;
    fs::write(
        esp.join(notices::FILE),
        notices::image_line(&root) + text.replace("\r\n", "\n").as_str(),
    )
    .map_err(|e| format!("cannot write {}: {e}", notices::FILE))
}

/// The commit the kernel is built from, for its banner: the short hash, and
/// `-dirty` with uncommitted changes. Without git (a source tarball), the hash in
/// its `COMMIT` file, else "unknown".
pub fn commit_id(root: &Path) -> String {
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .current_dir(root)
            .args(args)
            .output()
            .ok()
            .filter(|out| out.status.success())
            .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
    };
    match (
        git(&["rev-parse", "--short=12", "HEAD"]),
        git(&["status", "--porcelain"]),
    ) {
        (Some(hash), Some(changes)) if !changes.is_empty() => format!("{hash}-dirty"),
        (Some(hash), _) => hash,
        (None, _) => fs::read_to_string(root.join("COMMIT"))
            .map(|hash| hash.trim().to_string())
            .unwrap_or_else(|_| "unknown".into()),
    }
}

pub fn copy(from: &Path, to: &Path) -> Result<(), String> {
    fs::copy(from, to)
        .map(|_| ())
        .map_err(|e| format!("cannot copy {} to {}: {e}", from.display(), to.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A kernel ELF of `code` bytes at the kernel's base, then `debug`, where its
    /// section headers point.
    fn kernel_elf(code: usize, debug: &[u8]) -> Vec<u8> {
        let base = strip::KERNEL.start;
        let mut elf = vec![0u8; 0x1000];
        let mut put = |at: usize, bytes: &[u8]| elf[at..at + bytes.len()].copy_from_slice(bytes);
        put(0, &[0x7F, b'E', b'L', b'F', 2, 1, 1]);
        put(16, &2u16.to_le_bytes()); // ET_EXEC
        put(18, &62u16.to_le_bytes()); // x86-64
        put(24, &base.to_le_bytes()); // the entry
        put(32, &64u64.to_le_bytes()); // the program headers
        put(40, &(0x1000 + code as u64).to_le_bytes()); // the section headers
        put(54, &56u16.to_le_bytes());
        put(56, &1u16.to_le_bytes());
        put(60, &1u16.to_le_bytes());
        // One PT_LOAD, read and execute: its offset, addresses, sizes, alignment.
        put(64, &1u32.to_le_bytes());
        put(68, &5u32.to_le_bytes());
        let code_len = code as u64;
        for (i, value) in [0x1000, base, base, code_len, code_len, 0x1000]
            .into_iter()
            .enumerate()
        {
            put(72 + 8 * i, &value.to_le_bytes());
        }
        elf.resize(0x1000 + code, 0xF4);
        elf.extend_from_slice(debug);
        elf
    }

    /// The kernel file on a drive made from `elf`; the built file must not change.
    fn drives_kernel(name: &str, elf: &[u8]) -> Result<Vec<u8>, String> {
        let dir = std::env::temp_dir().join(format!("kai-esp-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (kernel, efi) = (dir.join("kernel"), dir.join("BOOTX64.EFI"));
        fs::write(&kernel, elf).unwrap();
        fs::write(&efi, b"efi").unwrap();
        let module = Module {
            path: "kernel.lines".into(),
            bytes: b"lines".to_vec(),
        };
        let made = make_esp(&dir.join("esp"), &kernel, &[module], &efi, "")
            .map(|()| fs::read(dir.join("esp/boot/kernel")).unwrap());
        assert!(fs::read(&kernel).unwrap() == elf);
        fs::remove_dir_all(&dir).unwrap();
        made
    }

    #[test]
    fn the_drives_kernel_is_what_loads_without_its_debug_info() {
        let elf = kernel_elf(0x1000, &[0xDB; 5000]);
        let drive = drives_kernel("strip", &elf).unwrap();
        assert_eq!(drive.len(), 0x2000);
        assert_eq!(drive[0x1000..], elf[0x1000..0x2000]);
    }

    #[test]
    fn a_kernel_over_the_limit_makes_no_drive() {
        let why = drives_kernel("limit", &kernel_elf(KERNEL_MAX, &[])).unwrap_err();
        assert!(why.contains("the stripped kernel is"), "{why}");
    }
}
