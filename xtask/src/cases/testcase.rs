//! A self-test case, [`TestCase`], and [`case`], the builder every lane's
//! table starts from.

use super::{FORBID, RESET_FALLBACKS};
use crate::buildsvc::BuildService;
use crate::disk::Fixture;
use std::time::Duration;

/// A check on the host after a case passed.
pub type AfterCheck = fn(&BuildService) -> Result<(), String>;
/// A check of the case's `kai-data` image on the host once the boot passed.
pub type DataCheck = fn(&std::path::Path) -> Result<(), String>;
/// Changes to the build service's repository before the boot.
pub type Prepare = fn(&BuildService) -> Result<(), String>;

pub struct TestCase {
    pub name: &'static str,
    pub cmdline: &'static str,
    /// QEMU `sendkey` names, `!` and a monitor command, or `@` and a QMP command,
    /// in stages: stage N is sent when the kernel logs "ready for keys" for the
    /// Nth time.
    pub keys: &'static [&'static [&'static str]],
    /// When not empty, stage N is sent when a console line, a program's
    /// included, contains entry N, in place of "ready for keys": a boot with no
    /// `test=` mode logs no such line (the release boot, `release_boot.rs`).
    pub keys_on: &'static [&'static str],
    /// The waits it times and the longest each may take.
    pub limits: &'static [crate::qemu::Limit],
    /// Texts that must all appear on the serial console for the case to pass.
    pub expect: &'static [&'static str],
    /// Tell the kernel the accelerator, `accel=kvm` or `accel=tcg`, for a
    /// case that judges timing differently under TCG (an HTTPS case is told
    /// always).
    pub accel: bool,
    /// Lines the console must show whole, after the reader takes off a serial
    /// stamp: a line still carrying its stamp never matches.
    pub exact: &'static [&'static str],
    /// Texts that fail the case wherever they appear, a program's lines
    /// included: [`FORBID`] unless the case sets its own list.
    pub forbid: &'static [&'static str],
    /// The case passes once every expected text is on the console, and QEMU is
    /// then stopped: a boot with no `test=` mode never reaches isa-debug-exit.
    pub stops: bool,
    /// Boot with a build service (`build=` and `build_token=`) on a fresh snapshot
    /// of the working tree.
    pub build: bool,
    /// Checks on the host once the case has passed, given its build service.
    pub after: Option<AfterCheck>,
    /// Refs to prepare before the boot manifest is chosen.
    pub prepare: Option<Prepare>,
    /// The case needs at least this long, whatever --timeout says: the edit case
    /// waits on builds whose own limits nest inside 300 s.
    pub min_timeout: Option<Duration>,
    /// A fixture attached as the `kai-model` disk, with its length and hash on the
    /// command line.
    pub disk: Option<Fixture>,
    /// Boot with the mock LLM server on the command line (`llm=`). Without it, the
    /// case also fails if the mock gets any request while it runs.
    pub server: bool,
    /// The case boots under KVM only: a step it times (an `undo` within a
    /// 5 s hold) would flake under TCG's emulation, or what it measures means
    /// nothing there.
    pub kvm_only: bool,
    /// Boot the directory ESP from q35's emulated SATA disk. Every other case
    /// has it on virtio-blk, which the firmware reads several times faster. The
    /// IOMMU cases keep SATA so the only virtio devices there are those they test.
    pub sata: bool,
    /// Guest memory in MiB when the case needs more than its disk does (`bigmap`
    /// needs RAM above 4 GiB); `--mem` still wins if larger.
    pub memory_mib: Option<u64>,
    /// vCPUs the case boots with, whatever `--cpus` says: `smp-x2apic`'s 12,
    /// above [`crate::options::MAX_VM_CPUS`] (P6 G48).
    pub cpus: Option<usize>,
    /// Boot q35 with `i8042=off`, whatever `--no-8042` says (G56).
    pub no_8042: bool,
    /// Boot q35 with `hpet=off`, whatever `--no-hpet` says (G57).
    pub no_hpet: bool,
    /// VirtualBox's OEM ID in the ACPI tables, so the kernel picks its clock and
    /// tick rate as it does there.
    pub vbox_tables: bool,
    /// Boot with `-device amd-iommu` (ADR 0007 section 5).
    pub iommu: bool,
    /// The virtio devices with `iommu_platform=on`, and the IOMMU with
    /// `dma-remap=on`, so `iommu=on` confines them (ADR 0007, S07-2).
    pub iommu_platform: bool,
    /// Attach the disk as an NVMe controller (`-device nvme`) instead of
    /// virtio-blk.
    pub nvme: bool,
    /// The model disk and the data disk have 4 KiB logical and physical
    /// blocks (G58): `logical_block_size=4096`, the data disk's GPT in 4 KiB
    /// LBAs, and the model file padded to whole blocks.
    pub four_k: bool,
    /// With `slots`: the boot disk on NVMe, not virtio-blk (G58). With
    /// `four_k`, the boot disk too has 4 KiB blocks.
    pub boot_nvme: bool,
    /// With `slots`: `kai-data` is partition 5 of the boot disk (G58 part C),
    /// formatted on the chain's first boot and kept on the later ones.
    pub boot_data: bool,
    /// Boot from the GPT disk image (`image/`) built from the ESP, not from QEMU's
    /// directory ESP.
    pub image: bool,
    /// Point the kernel at the mock DNS server (`dns=`), which answers the
    /// `netcore::fixture` zone.
    pub dns: bool,
    /// Point the kernel at the TCP echo server (`echo=`), for the stream case.
    pub echo: bool,
    /// Boot with a virtio-gpu (`-device virtio-gpu-pci`) and no VGA.
    pub gpu: bool,
    /// Check the screendump the keys take (`screen.rs`) once the case has passed.
    pub screen: Option<crate::screen::Expect>,
    /// USB devices (`usb-kbd`, `usb-tablet`, `usb-mouse`, `usb-hub`) on a
    /// `qemu-xhci` controller, each with any options of its own (`port=1.1`
    /// puts one on port 1 of the hub on root port 1); none and no controller
    /// when empty.
    pub usb: &'static [&'static str],
    /// An Intel HD Audio controller (`intel-hda`, ICH6's 8086:2668) with
    /// QEMU's `hda-duplex` codec, its output recorded to `target/hda.wav`
    /// ([`HDA_WAV`]).
    pub hda: bool,
    /// Put the network card behind a PCIe root port, on bus 1, so the kernel
    /// reaches it only by walking the bridge.
    pub bridge: bool,
    /// Give the network card no MSI-X vectors (`vectors=0`), so the kernel
    /// keeps it polled.
    pub net_polled: bool,
    /// The case passes by resetting the machine: under `-no-reboot` QEMU then
    /// exits with status 0 instead of the isa-debug-exit code. Status 0 passes
    /// only if QMP's SHUTDOWN said `guest-reset` (a power-off exits 0 too), and
    /// the case also forbids [`RESET_FALLBACKS`].
    pub resets: bool,
    /// With `resets`: the reset must be the hardware watchdog's, QMP's
    /// WATCHDOG event with action `reset` before the SHUTDOWN. A reset case
    /// without it fails if the watchdog fired.
    pub watchdog: bool,
    /// The case passes only by the guest turning the machine off: QEMU runs
    /// with `-no-shutdown`, so a shutdown pauses it, and once every expected
    /// line is in the monitor must report `shutdown`. A reset (QEMU exits
    /// under `-no-reboot`) or a hang fails it.
    pub powers_off: bool,
    /// A fresh writable `kai-data` disk (ADR 0004).
    pub data: Option<crate::blklog::Data>,
    /// With `data` on a GPT disk: `kai-data`'s size in MiB, when the case
    /// stores more than the 64 MiB one holds (`net-download`).
    pub data_mib: Option<u64>,
    /// A second boot, once this one has passed, on the same data disk.
    pub then: Option<&'static TestCase>,
    /// The firmware's date this far past the host's (`-rtc base=`), so a
    /// `then` boot comes that much later on its disk's clock.
    pub rtc_ahead: Option<Duration>,
    /// With `data`: a check of the data disk image on the host once the boot
    /// has passed.
    pub data_check: Option<DataCheck>,
    /// With `then`: the rest of the first console line containing this text
    /// must differ between the two boots (ENTROPY's sample).
    pub differs: Option<&'static str>,
    /// With `differs`: the two boots' rests must instead start with numbers
    /// within this many percent of each other (`boot-no-hpet`'s timer rate).
    pub near_pct: Option<u64>,
    /// Attach a virtio-rng (`-device virtio-rng-pci`).
    pub rng: bool,
    /// Boot from the slot disk (`image/slots.rs`, ADR 0008) with a `kai.slot`
    /// in the bundle; a `then` boot keeps the firmware's variable store, so the
    /// boot lever's record and one-shot carry over.
    pub slots: bool,
    /// An update disk (`image/update_disk.rs`) of the next release, attached
    /// read-only as `kai-update`.
    pub update: Option<UpdateDisk>,
    /// A fixture attached read-only as the import disk, `kai-import` (P4 task
    /// 10): a GGUF file the model manager imports, never the boot model.
    pub import: Option<Fixture>,
    /// Power cuts (P2 task 9, plan section 4.2): boot `n` of `cuts` adds
    /// `boot=n` to the command line, waits for [`cut_line`]`(n)` and kills QEMU
    /// a seeded moment later; boot `cuts + 1` adds `last` and must pass.
    pub cuts: u32,
    /// A model put in `kai-data`'s model store before the boot (`xtask fs mkfs`,
    /// then `import --model`), with its length and hash on the command line;
    /// needs `data`.
    pub store: Option<Fixture>,
    /// After the import, the hint's FNV-1a64 is changed (its CRC kept good), so
    /// the kernel must refuse the model `fs` fills.
    pub store_bad_fnv: bool,
    /// One byte of this package's target in the image's repository flipped, the
    /// bundle's digests recomputed, so only its signed metadata can tell (P4
    /// task 1's tamper case).
    pub tampered: Option<&'static str>,
    /// The image's repository also offers the test agents (P4d), signed by the
    /// same keys: only the case that installs one boots with it, so every
    /// other case's catalogue is the apps alone.
    pub offers_agents: bool,
    /// The package mirror the guest reaches at `pkgrepo=` (P4 task 2), signed by
    /// the image's keys, or a tampered one.
    pub mirror: Option<crate::pkgrepo::mirrors::MirrorKind>,
    /// xtask's HTTPS mock for this boot (P5 task 12's harness, [`Https`]).
    pub https: Option<Https>,
    /// With `https`: the package repository the mock also serves as GitHub does
    /// (P5 task 8), the `kind` mirror signed by the image's keys, so `pkg`
    /// installs from it over TLS.
    pub online: Option<crate::pkgrepo::mirrors::MirrorKind>,
    /// The next release, served over TLS by the HTTPS mock as GitHub serves the
    /// update repository (P5 task 10), with `fault`: this build as a slot image,
    /// its metadata signed by the run's test root, the test CA in the image's
    /// repository folder (`dns` is set with it).
    pub online_release: Option<crate::image::update_online::Fault>,
    /// A second boot of a slot case keeps slot B as the boot before left it, so
    /// a download that was stopped can resume from what it had written (P5
    /// task 10); otherwise every boot makes the slots anew from its bundle.
    pub keeps_slot_b: bool,
    /// A `then` boot of a slot case on fresh firmware variables, the last lost.
    pub fresh_vars: bool,
    /// What a slot case's kai-b holds as its `boot/slot`.
    pub slot_b: SlotB,
    /// The POSTs the HTTPS mock must have taken, each `(path, body)`, in order
    /// and no others: empty for a case that checks none.
    pub posts: &'static [(&'static str, &'static str)],
}

/// What a slot case's kai-b holds as its `boot/slot`, for R's rebuild of a
/// lost record from the slots' own (ADR 0008 §4, bug hunt 7 H7-14).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SlotB {
    /// kai-a's record, as every slot disk's slots do.
    #[default]
    Same,
    /// An empty file, which reads as no record, like an installed disk's
    /// zeroed kai-b (whose volume does not mount, a different read path).
    Cleared,
    /// kai-a's record with this `release_seq`.
    Release(u32),
}

/// What the HTTPS mock serves a case: its hosts are `netcore::fixture`'s
/// `MOCK_*` names (`dns=` is added), all reached on port 443 at
/// `MOCK_ADDRESS` through QEMU's forward, and its test CA is the boot bundle's
/// `netroots/1.der`, which a holder of NET reads with BOOT_READ
/// (`user::tls::roots`). A release bundle has no such file.
#[derive(Clone, Copy)]
pub struct Https {
    /// The files, redirects, release assets, models and repository the mock
    /// serves.
    pub content: fn() -> crate::mock_https::Content,
    /// Faults set before the boot, as `(host, path, fault)`; a certificate
    /// fault applies to the whole host, whatever its path.
    pub faults: &'static [(&'static str, &'static str, crate::mock_https::Fault)],
}

/// What a case's update disk holds.
#[derive(Clone, Copy, Debug)]
pub struct UpdateDisk {
    /// One byte of the image is flipped after it was signed.
    pub tampered: bool,
    /// The test root that signs its metadata.
    pub signer: crate::image::update_disk::Signer,
    /// The image gets one more 512-byte sector of zeros before it is signed,
    /// so it is not whole 4 KiB blocks and `updated` pads its last write (G58).
    pub uneven: bool,
}

impl UpdateDisk {
    /// Signed by the run's test root, v1, which every slot trusts.
    pub const ROOT1: Self = Self {
        tampered: false,
        signer: crate::image::update_disk::Signer::Root1,
        uneven: false,
    };
    /// [`Self::ROOT1`], one sector past whole 4 KiB blocks.
    pub const UNEVEN: Self = Self {
        uneven: true,
        ..Self::ROOT1
    };
    /// [`Self::ROOT1`] with one byte of the image flipped after signing.
    pub const TAMPERED: Self = Self {
        tampered: true,
        ..Self::ROOT1
    };
    /// Signed under the rotated root, v2, with the rotation `2.root.json`.
    pub const ROOT2: Self = Self {
        signer: crate::image::update_disk::Signer::Root2,
        ..Self::ROOT1
    };
    /// [`Self::ROOT2`] with a rotation only v2's root key signed.
    pub const ROOT2_ONE_KEY: Self = Self {
        signer: crate::image::update_disk::Signer::Root2OneKey,
        ..Self::ROOT1
    };
}

impl TestCase {
    /// Every text that fails this case wherever it appears: its `forbid`, and
    /// [`RESET_FALLBACKS`] for a `resets` case.
    pub fn forbidden(&self) -> Vec<&'static str> {
        let fallbacks: &[&str] = if self.resets { RESET_FALLBACKS } else { &[] };
        self.forbid.iter().chain(fallbacks).copied().collect()
    }
}

pub(crate) const fn case(name: &'static str, cmdline: &'static str) -> TestCase {
    TestCase {
        name,
        cmdline,
        forbid: FORBID,
        keys: &[],
        keys_on: &[],
        limits: &[],
        expect: &[],
        accel: false,
        exact: &[],
        stops: false,
        build: false,
        after: None,
        prepare: None,
        min_timeout: None,
        disk: None,
        server: true,
        memory_mib: None,
        cpus: None,
        no_8042: false,
        no_hpet: false,
        vbox_tables: false,
        iommu: false,
        iommu_platform: false,
        kvm_only: false,
        sata: false,
        nvme: false,
        four_k: false,
        boot_nvme: false,
        boot_data: false,
        image: false,
        dns: false,
        echo: false,
        gpu: false,
        screen: None,
        usb: &[],
        hda: false,
        bridge: false,
        net_polled: false,
        resets: false,
        watchdog: false,
        powers_off: false,
        data: None,
        data_mib: None,
        then: None,
        rtc_ahead: None,
        data_check: None,
        differs: None,
        near_pct: None,
        rng: false,
        slots: false,
        update: None,
        import: None,
        cuts: 0,
        store: None,
        store_bad_fnv: false,
        tampered: None,
        offers_agents: false,
        mirror: None,
        https: None,
        online: None,
        online_release: None,
        keeps_slot_b: false,
        fresh_vars: false,
        slot_b: SlotB::Same,
        posts: &[],
    }
}
