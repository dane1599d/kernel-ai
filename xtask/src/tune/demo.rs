//! `cargo xtask tune demo --local ID [--store DIR] [--accel kvm] [--cpus N]
//! [--timeout SECS]`: the founder's first view of the model tuning Kernel AI
//! itself. Boots `test=tune-demo` with mix A and the catalog model on the
//! `kai-model` disk, types `tune editor` at the terminal, `yes` once the
//! proposal card waits for it (only then), and has QEMU save a screendump
//! (`target/tune-demo.ppm`) after the verdict. Pipe the output to a file, then
//! `cargo xtask tune check --log FILE --local ID` requires every answer the guest
//! gave to be the host engine's. `tune-model.yml` runs both on a KVM runner.

use super::boot::{Booter, split};
use crate::cases::{TestCase, case};
use crate::disk::ModelDisk;
use std::time::Duration;

#[rustfmt::skip]
const TYPE_TUNE: &[&str] = &[
    "t", "u", "n", "e", "spc", "e", "d", "i", "t", "o", "r", "ret",
];
const YES: &[&str] = &["y", "e", "s", "ret"];
const SHOT: &[&str] = &["!screendump tune-demo.ppm"];

const DEMO: TestCase = TestCase {
    keys: &[TYPE_TUNE, YES, SHOT],
    expect: &["tune-demo: done"],
    server: false,
    ..case("tune-demo", "test=tune-demo workload=A seed=1")
};

/// The model must prefill and answer under the shell's limits; the boot has
/// room for that, the observe window and the trial.
const LEAST: Duration = Duration::from_secs(1_200);

const USAGE: &str = "usage: cargo xtask tune demo --local ID [--store DIR] [--accel kvm] \
                     [--cpus N] [--timeout SECS]";

/// Guest memory for the demo VM: `--mem` when given, never under the case floor
/// every boot with a model disk gets (`cases::with_case_room`). `guest_mib` alone
/// is the 512 MiB base under the model, too little for the boot beside it (as
/// #1842 found for `latency`).
fn demo_memory_mib(model_mib: u64, asked: Option<u64>) -> Option<u64> {
    asked.max(Some(crate::cases::with_case_room(model_mib)))
}

pub fn main(args: &[String]) -> Result<(), String> {
    let (own, rest) = split(args, &["--local", "--store"]);
    let value = |name: &str| own.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
    let id = value("--local").ok_or(USAGE)?;
    let path = crate::models::stored(&id, value("--store").as_deref())?;
    let disk = ModelDisk::open(&path)?.with_sha256(crate::models::sha256(&id)?);
    println!("xtask: {}", disk.describe());
    let booter = Booter::build(&rest)?;
    let cmdline = format!("{} {}", DEMO.cmdline, disk.cmdline());
    let firmware = booter.prepare(&cmdline)?;
    let monitor = crate::qemu::free_port()?;
    let mut sizing = crate::qemu::run_sizing(booter.accel, booter.options.sizing, true);
    sizing.mem_mib = demo_memory_mib(disk.memory_mib(), sizing.mem_mib);
    let mut qemu_args = crate::qemu::args(&firmware, booter.accel, true, Some(&disk), sizing);
    qemu_args.push("-monitor".into());
    qemu_args.push(format!("tcp:127.0.0.1:{monitor},server=on,wait=off"));
    println!(
        "xtask: tune demo: {} {}",
        booter.qemu.display(),
        qemu_args.join(" ")
    );
    let run = crate::qemu::TestRun {
        case: &DEMO,
        accel: booter.accel,
        timeout: booter.options.timeout.max(LEAST),
        monitor,
        qmp: None,
        exact: Vec::new(),
        contains: Vec::new(),
        cut: None,
        capture: None,
    };
    crate::qemu::run_test(&booter.qemu, &qemu_args, booter.target(), &run)?;
    println!(
        "xtask: the demo ran; screendump at {}; check the answers with: \
         cargo xtask tune check --log <this output> --local {id}",
        booter.target().join("tune-demo.ppm").display()
    );
    Ok(())
}

#[cfg(test)]
mod floor_tests {
    use super::demo_memory_mib;

    #[test]
    fn the_demo_vm_gets_the_case_floor_and_a_larger_mem_stands() {
        let model = crate::disk::memory_mib_for(2_497_281_120);
        let floor = crate::cases::with_case_room(model);
        assert!(floor > model, "the floor is over guest_mib alone");
        assert_eq!(demo_memory_mib(model, None), Some(floor));
        assert_eq!(demo_memory_mib(model, Some(1024)), Some(floor));
        assert_eq!(
            demo_memory_mib(model, Some(floor + 4096)),
            Some(floor + 4096)
        );
    }
}
