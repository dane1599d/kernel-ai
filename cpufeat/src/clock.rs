//! Which counter the kernel's clock reads, and how often its timer ticks. Pure
//! functions of the command line, CPUID and who wrote the ACPI tables, so host
//! tests cover VirtualBox, which CI cannot boot.

/// What the machine says about its TSC.
#[derive(Clone, Copy, Debug, Default)]
pub struct Machine {
    /// The hypervisor's signature ([`crate::hypervisor_signature`]).
    pub signature: Option<[u8; 12]>,
    pub invariant: bool,
    /// The TSC's rate as the hypervisor reports it ([`crate::hypervisor_tsc_khz`]).
    pub reported_khz: Option<u32>,
    /// The ACPI tables say VirtualBox wrote them.
    pub vbox_tables: bool,
}

impl Machine {
    pub fn detect(vbox_tables: bool) -> Self {
        Self {
            signature: crate::hypervisor_signature(),
            invariant: crate::invariant_tsc(),
            reported_khz: crate::hypervisor_tsc_khz(),
            vbox_tables,
        }
    }

    /// Either sign is enough: VirtualBox can show KVM's signature or none, and
    /// its firmware could name another maker in the tables.
    fn virtualbox(&self) -> bool {
        self.vbox_tables || self.signature == Some(*b"VBoxVBoxVBox")
    }
}

/// The kernel's clock, with the reason for the boot log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clock {
    /// The TSC at exactly 1 GHz, as QEMU's icount runs it.
    Icount,
    /// Try the TSC. It must settle against the reference counter and pass the
    /// drift check, or that counter stays the clock. If a re-check misses after
    /// boot, a `kept` TSC only warns; any other gives way to the counter.
    Tsc { why: &'static str, kept: bool },
    /// The reference counter: the HPET, or the PM timer standing in for it.
    Reference(&'static str),
}

/// The clock for a boot with `cmdline` on machine `on`: an explicit `clock=`
/// word wins. Without one the TSC is tried under KVM and VirtualBox, where each
/// HPET read is a trip to the host.
pub fn choose(cmdline: &str, on: Machine) -> Clock {
    let said = |word: &str| cmdline.split_whitespace().any(|w| w == word);
    let tried = |why| Clock::Tsc { why, kept: false };
    let kept = |why| Clock::Tsc { why, kept: true };
    if said("clock=icount") {
        return Clock::Icount;
    }
    if said("clock=hpet") {
        return Clock::Reference("clock=hpet");
    }
    if said("clock=tsc") {
        return kept("clock=tsc");
    }
    if on.virtualbox() {
        // Its TSC runs slow, and steadily so, for a while after power-on. Only
        // the rate its Minimal paravirtualization interface reports tells that
        // from the real one. Kept, as with `clock=tsc`, the setting the owner's
        // VirtualBox machine has run on since October 2026. An HPET read costs
        // about 10 us there, and at 1 kHz they livelocked 8 vCPUs; the HPET at
        // 250 Hz was never tried.
        return match on.reported_khz {
            Some(_) => kept("VirtualBox, which reports the TSC's rate"),
            None => Clock::Reference(
                "VirtualBox reports no TSC rate: set its paravirtualization interface to Minimal",
            ),
        };
    }
    match on.signature {
        None => Clock::Reference("no hypervisor"),
        Some(sig) if &sig == b"KVMKVMKVM\0\0\0" => match (on.invariant, on.reported_khz) {
            (true, _) => tried("KVM, invariant TSC"),
            (false, Some(_)) => tried("KVM, the hypervisor reports the TSC's rate"),
            // QEMU's CPU models often hide the invariant bit, and KVM reports
            // no rate (P6 G67: GitHub's Xeon 6975P-C runners). The settle and
            // drift checks stand in for them: such a TSC took a download from
            // 24.2 to 65.5 MB/s there.
            (false, None) => {
                tried("KVM, with no invariant bit or reported rate: kept only on the drift check")
            }
        },
        Some(sig) if &sig == b"TCGTCGTCGTCG" => Clock::Reference("TCG, which emulates the TSC"),
        Some(_) => Clock::Reference("a hypervisor other than KVM; clock=tsc tries the TSC"),
    }
}

/// The default tick rate, and the lowest `hz=` may pick; the default is the highest.
pub const HZ: u64 = 1000;
const MIN_HZ: u64 = 100;
/// Under VirtualBox on Hyper-V each tick costs two exits, and 8 vCPUs ticking at
/// 1 kHz leave the guest a few percent of its CPU time, on the TSC too.
const VIRTUALBOX_HZ: u64 = 250;

/// The timer's ticks per second: `hz=` in `cmdline`, or the machine's default.
pub fn tick_hz(cmdline: &str, on: Machine) -> u64 {
    let asked = cmdline
        .split_whitespace()
        .find_map(|word| word.strip_prefix("hz=")?.parse::<u64>().ok());
    match asked {
        Some(hz) => hz.clamp(MIN_HZ, HZ),
        None if on.virtualbox() => VIRTUALBOX_HZ,
        None => HZ,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KVM: Option<[u8; 12]> = Some(*b"KVMKVMKVM\0\0\0");
    const VBOX: Machine = Machine {
        signature: Some(*b"VBoxVBoxVBox"),
        invariant: true,
        reported_khz: Some(4_500_000),
        vbox_tables: true,
    };

    fn machine(signature: Option<[u8; 12]>, invariant: bool, khz: Option<u32>) -> Machine {
        Machine {
            signature,
            invariant,
            reported_khz: khz,
            vbox_tables: false,
        }
    }

    /// The release image has no command line.
    #[test]
    fn a_plain_boot_in_virtualbox_takes_the_tsc_and_250_hz() {
        let tables_alone = Machine {
            signature: KVM,
            ..VBOX
        };
        let signature_alone = Machine {
            vbox_tables: false,
            ..VBOX
        };
        for on in [VBOX, tables_alone, signature_alone] {
            assert!(matches!(choose("", on), Clock::Tsc { kept: true, .. }));
            assert_eq!(tick_hz("", on), 250);
        }
    }

    /// With no reported rate a slow start looks settled, so the HPET stays,
    /// under the KVM interface too, whose signature alone would take the TSC.
    #[test]
    fn virtualbox_without_a_reported_rate_keeps_the_hpet() {
        for signature in [KVM, Some(*b"Microsoft Hv"), None] {
            let on = Machine {
                signature,
                reported_khz: None,
                ..VBOX
            };
            assert!(matches!(choose("", on), Clock::Reference(why) if why.contains("Minimal")));
        }
    }

    #[test]
    fn plain_kvm_tries_the_tsc_and_gives_it_up_on_a_miss() {
        for (invariant, khz) in [(true, None), (false, Some(2_400_000)), (false, None)] {
            let clock = choose("quiet", machine(KVM, invariant, khz));
            assert!(matches!(clock, Clock::Tsc { kept: false, .. }), "{clock:?}");
        }
        assert_eq!(tick_hz("", machine(KVM, true, None)), 1000);
    }

    #[test]
    fn tcg_bare_metal_and_other_hypervisors_keep_the_hpet() {
        let others = [b"TCGTCGTCGTCG", b"Microsoft Hv", b"VMwareVMware"];
        for signature in others.map(|s| Some(*s)).into_iter().chain([None]) {
            let clock = choose("", machine(signature, true, Some(1)));
            assert!(matches!(clock, Clock::Reference(_)), "{clock:?}");
        }
    }

    #[test]
    fn an_explicit_setting_wins_everywhere() {
        let slow = Machine {
            reported_khz: None,
            ..VBOX
        };
        for on in [VBOX, slow, machine(KVM, true, None), Machine::default()] {
            assert_eq!(choose("a clock=hpet", on), Clock::Reference("clock=hpet"));
            assert_eq!(choose("clock=icount", on), Clock::Icount);
            let asked = choose("clock=tsc hz=250", on);
            assert!(matches!(asked, Clock::Tsc { kept: true, .. }));
            assert_eq!(tick_hz("hz=500", on), 500);
            assert_eq!(tick_hz("hz=5", on), 100);
            assert_eq!(tick_hz("x hz=9999", on), 1000);
        }
        assert_eq!(tick_hz("hz=fast", VBOX), 250);
    }
}
