//! The VM's network card and its variants (no vectors, behind a bridge, a
//! TAP netdev), the HTTPS mock's forward, the USB input devices, the HD
//! Audio controller and the QMP socket, and `iommu_platform`'s rewrite of
//! every virtio device and the IOMMU for `iommu=on` ([`confinable`]).

use super::free_port;
use crate::cases::TestCase;
use std::path::Path;

/// The network card's `-device` value.
pub(super) const NET_DEVICE: &str = "virtio-net-pci,netdev=net0";
/// The user-mode network every VM gets.
pub(super) const USER_NET: &str = "user,id=net0";

/// Moves the network card behind a PCIe root port of its own (bus 1).
/// Forwards the guest's connections to `netcore::fixture::MOCK_ADDRESS` on
/// port 443 to the HTTPS mock on the host's `port` (P5 task 12's harness):
/// QEMU's user network starts `relay`, xtask's own `relay` subcommand, for each
/// connection, so every mock host a case names is reached on 443, as the
/// guest's TLS clients and `kai:net` require.
pub fn forward_https(args: &mut [String], relay: &Path, port: u16) {
    let [a, b, c, d] = netcore::fixture::MOCK_ADDRESS;
    if let Some(netdev) = args.iter_mut().find(|arg| arg.as_str() == USER_NET) {
        *netdev = format!(
            "{USER_NET},guestfwd=tcp:{a}.{b}.{c}.{d}:443-cmd:{} relay 127.0.0.1:{port}",
            command_word(&relay.display().to_string())
        );
    }
}

/// `XTASK_NETDEV`, when set, in place of the user network: the throughput
/// workflow's TAP device (`net-throughput`), since slirp's TCP to the guest
/// does not scale its window (spike P5-S2).
pub fn netdev_from_env(args: &mut [String]) {
    let Ok(netdev) = std::env::var("XTASK_NETDEV") else {
        return;
    };
    if let Some(arg) = args.iter_mut().find(|arg| arg.as_str() == USER_NET) {
        *arg = netdev;
    }
}

/// `word` as one word of a `cmd:` QEMU's user network splits as a shell
/// does, in single quotes, and with each comma doubled, as QEMU's option
/// parser reads a comma in a value (K's review of #753).
pub(super) fn command_word(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''")).replace(',', ",,")
}

/// `iommu=on`'s virtio devices, the card and any disk, rng or GPU: modern
/// only, their DMA through the IOMMU once ACCESS_PLATFORM is negotiated (the
/// kernel refuses one that does not offer it). QEMU's amd-iommu translates
/// nothing without dma-remap (off by default, and absent before 10.2): every
/// device stays on its pass-through alias whatever its DTE says. With it, the
/// kernel's INVALIDATE_DEVTAB_ENTRY moves each onto the virtio domain's table.
/// An error when there is no amd-iommu device to give dma-remap: both
/// `iommu-on` cases would pass with nothing translated.
pub fn confinable(args: &mut [String]) -> Result<(), String> {
    for at in 1..args.len() {
        let driver = args[at].split(',').next().unwrap_or_default();
        if args[at - 1] == "-device" && driver.starts_with("virtio-") && driver.ends_with("-pci") {
            args[at].push_str(",disable-legacy=on,iommu_platform=on");
        }
    }
    let iommu = (1..args.len())
        .find(|&at| args[at - 1] == "-device" && args[at].split(',').next() == Some("amd-iommu"))
        .ok_or("xtask: an iommu_platform case without -device amd-iommu")?;
    args[iommu].push_str(",dma-remap=on");
    Ok(())
}

/// Gives the network card no MSI-X vectors, so the kernel polls it.
pub fn net_without_vectors(args: &mut [String]) {
    if let Some(at) = args.iter().position(|arg| arg.starts_with(NET_DEVICE)) {
        args[at].push_str(",vectors=0");
    }
}

pub fn net_behind_bridge(args: &mut Vec<String>) {
    if let Some(at) = args.iter().position(|arg| arg.starts_with(NET_DEVICE)) {
        args[at] = format!("{},bus=kai-rp0", args[at]);
        let port = [
            "pcie-root-port,id=kai-rp0,chassis=1".into(),
            "-device".into(),
        ];
        args.splice(at..at, port);
    }
}

/// The `qemu-xhci` controller with the case's USB devices, the HD Audio
/// controller and codec for an `hda` case, and a QMP socket when the case
/// sends `@` lines, powers off or resets (its SHUTDOWN reason); the port goes
/// to the test run.
///
/// With `no_8042` (G56's board shape), a case that types keys and has no USB
/// keyboard of its own gets one, as a board with no 8042 has: QEMU's monitor
/// keys then reach the guest over xHCI, which the kernel turns into the same
/// scancodes, so `sched` measures the USB interrupt's wake-up instead of
/// failing with nowhere for its keys to go.
pub fn input_args(case: &TestCase, no_8042: bool) -> Result<(Vec<String>, Option<u16>), String> {
    let mut args = Vec::new();
    if case.vbox_tables {
        // Merged with the first `-machine`. The ID is six bytes, so two spaces.
        args.extend(["-machine".into(), "x-oem-id=VBOX  ".into()]);
    }
    if case.hda {
        // The WAV backend takes the samples at the sample rate, so the
        // stream's position moves as on hardware, and keeps them to listen to.
        args.extend([
            "-audiodev".into(),
            format!("wav,id=kai-audio,path={}", crate::cases::HDA_WAV),
            "-device".into(),
            "intel-hda,id=kai-hda".into(),
            "-device".into(),
            "hda-duplex,bus=kai-hda.0,audiodev=kai-audio".into(),
        ]);
    }
    // A case's own keyboard may carry options (`usb-kbd,id=kbd1,port=1`): the
    // device is the name before the first comma.
    let has_keyboard = case
        .usb
        .iter()
        .any(|device| device.split(',').next() == Some("usb-kbd"));
    let wants_keyboard = no_8042 && !case.keys.is_empty() && !has_keyboard;
    let keyboard: &[&str] = match wants_keyboard {
        true => &["usb-kbd"],
        false => &[],
    };
    if !case.usb.is_empty() || !keyboard.is_empty() {
        args.extend(["-device".into(), "qemu-xhci,id=xhci".into()]);
        for device in case.usb.iter().chain(keyboard) {
            args.extend(["-device".into(), format!("{device},bus=xhci.0")]);
        }
    }
    let sends_qmp = case
        .keys
        .iter()
        .flat_map(|stage| stage.iter())
        .any(|key| key.starts_with('@'));
    let judged = case.powers_off || case.resets;
    if sends_qmp && judged {
        // QMP takes one client, and the power-off or reset verdict holds it.
        return Err(format!(
            "{}: a power-off or reset case cannot send @ lines",
            case.name
        ));
    }
    if !(sends_qmp || judged) {
        return Ok((args, None));
    }
    let port = free_port()?;
    args.extend([
        "-qmp".into(),
        format!("tcp:127.0.0.1:{port},server=on,wait=off"),
    ]);
    Ok((args, Some(port)))
}

#[cfg(test)]
mod tests {
    use super::{NET_DEVICE, confinable};

    fn words(list: &[&str]) -> Vec<String> {
        list.iter().map(|w| w.to_string()).collect()
    }

    /// `iommu=on`'s card is modern only with iommu_platform, and the IOMMU
    /// gets dma-remap, without which QEMU's amd-iommu passes all DMA through.
    #[test]
    fn a_confinable_case_gets_iommu_platform_and_dma_remap() {
        let mut args = words(&["-device", "amd-iommu", "-device", NET_DEVICE]);
        confinable(&mut args).unwrap();
        assert_eq!(
            args,
            [
                "-device",
                "amd-iommu,dma-remap=on",
                "-device",
                &format!("{NET_DEVICE},disable-legacy=on,iommu_platform=on"),
            ]
        );
    }

    /// A card behind the bridge keeps what confinable added.
    #[test]
    fn the_bridge_keeps_a_confinable_cards_options() {
        let mut args = words(&["-device", "amd-iommu", "-device", NET_DEVICE]);
        confinable(&mut args).unwrap();
        super::net_behind_bridge(&mut args);
        let card = format!("{NET_DEVICE},disable-legacy=on,iommu_platform=on,bus=kai-rp0");
        assert!(args.contains(&card), "{args:?}");
    }

    /// Every virtio device is confinable, the data disk and the rng too, and
    /// nothing else is touched: the kernel refuses a virtio device under
    /// `iommu=on` that does not offer ACCESS_PLATFORM.
    #[test]
    fn every_virtio_device_gets_iommu_platform() {
        let disk = "virtio-blk-pci,drive=kai-data,serial=kai-data";
        let mut args = words(&[
            "-device",
            NET_DEVICE,
            "-device",
            disk,
            "-device",
            "virtio-rng-pci",
            "-device",
            "nvme,drive=x",
            "-blockdev",
            "virtio-blk-pci",
            "-device",
            "amd-iommu",
        ]);
        confinable(&mut args).unwrap();
        let platform = ",disable-legacy=on,iommu_platform=on";
        assert_eq!(args[1], format!("{NET_DEVICE}{platform}"));
        assert_eq!(args[3], format!("{disk}{platform}"));
        assert_eq!(args[5], format!("virtio-rng-pci{platform}"));
        assert_eq!(args[7], "nvme,drive=x");
        assert_eq!(args[9], "virtio-blk-pci");
    }

    /// The IOMMU word qemu::args gives an iommu case gets dma-remap=on, by
    /// its driver name, whatever options follow it; with no amd-iommu at all
    /// confinable is an error, never a case that translates nothing.
    #[test]
    fn qemus_iommu_word_gets_dma_remap_and_its_absence_is_an_error() {
        use crate::options::Sizing;
        use crate::{Accel, Firmware};
        let firmware = Firmware {
            code: std::path::PathBuf::from("code.fd"),
            vars: std::path::PathBuf::from("target/ovmf-vars.fd"),
        };
        let sizing = Sizing {
            iommu: true,
            ..Sizing::default()
        };
        let mut args = crate::qemu::args(&firmware, Accel::Kvm, true, None, sizing);
        confinable(&mut args).unwrap();
        assert!(
            args.iter().any(|w| w == "amd-iommu,dma-remap=on"),
            "{args:?}"
        );
        let mut more = words(&["-device", "amd-iommu,intremap=on"]);
        confinable(&mut more).unwrap();
        assert_eq!(more[1], "amd-iommu,intremap=on,dma-remap=on");
        let mut plain = crate::qemu::args(&firmware, Accel::Kvm, true, None, Sizing::default());
        assert!(confinable(&mut plain).is_err());
    }
}
