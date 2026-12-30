//! The FADT ("FACP"), for what P1 needs without AML (ADR 0007 section 8): the
//! reset register that reboots the machine, whether it has an 8042 keyboard
//! controller, the ACPI PM timer, the reference clock on a machine with no
//! HPET (P6 G57), and the CMOS RTC's century register and whether there is a
//! CMOS RTC at all (plan 6.6 L-1).

use crate::{Platform, pm1, u32_at, u64_at};

/// Where a register lives: an ACPI Generic Address Structure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gas {
    pub space: Space,
    /// Register width in bits.
    pub width: u8,
    pub address: u64,
}

/// A Generic Address Structure's address space.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Space {
    Memory,
    Io,
    /// PCI configuration space of a function on segment 0 bus 0: the address
    /// holds the device (bits 32-47), function (bits 16-31) and offset (0-15).
    PciConfig,
    Other(u8),
}

/// The FADT's reset register and the value written to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reset {
    pub register: Gas,
    pub value: u8,
}

/// The ACPI PM timer: a free-running counter at 3.579545 MHz in I/O space.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PmTimer {
    pub port: u16,
    /// TMR_VAL_EXT: the counter is 32 bits wide, not 24.
    pub bits32: bool,
}

/// The PM timer's rate, fixed by the ACPI spec.
pub const PM_TIMER_HZ: u64 = 3_579_545;

/// The fixed power button (ACPI 6.5 section 4.8.2.2.1): its PM1 event blocks
/// and the SCI it raises.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FixedButton {
    pub events: pm1::Events,
    /// SCI_INT: an ISA IRQ, routed as the MADT says ([`crate::Platform::sci_route`]).
    pub sci: u16,
    /// SMI_CMD: the port that switches to ACPI mode; 0 where there is no
    /// legacy mode ([`pm1::owner`]).
    pub smi_cmd: u32,
    /// ACPI_ENABLE: what SMI_CMD would take to enter ACPI mode; read, not
    /// written.
    pub acpi_enable: u8,
    /// PM1a/PM1b_CNT_BLK, where SCI_EN is; None when the FADT names no
    /// usable one (PM1_CNT_LEN under 2, outside I/O space, past 0xFFFF).
    pub control: Option<pm1::Control>,
    /// GPE0_BLK and GPE1_BLK, whose enables are zeroed; None for a block that
    /// is absent or unusable (an odd or 0 length, outside I/O space).
    pub gpe: [Option<pm1::Gpe>; 2],
}

/// Why the FADT gives no fixed power button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoButton {
    /// HW_REDUCED_ACPI: no fixed hardware; a button is a GPIO's or AML's.
    HardwareReduced,
    /// PWR_BUTTON set: the button is a control-method device, which needs AML.
    ControlMethod,
    /// Neither PM1a_EVT_BLK nor X_PM1a_EVT_BLK names a block.
    NoEventBlock,
    /// A block outside I/O space, or past port 0xFFFF.
    NotIo,
    /// PM1_EVT_LEN is under 4 or odd: no status and enable register pair.
    BadLength(u8),
    /// SCI_INT is 0, the timer's IRQ: no SCI.
    NoSci,
}

/// The FADT's power button, as read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Button {
    /// No FADT was read, or one that ends before its flags.
    #[default]
    NoFadt,
    Fixed(FixedButton),
    None(NoButton),
}

/// Byte offsets in the FADT (ACPI 6.5 table 5.9).
const SCI_INT: usize = 46;
const SMI_CMD: usize = 48;
const ACPI_ENABLE: usize = 52;
const PM1A_CNT_BLK: usize = 64;
const PM1B_CNT_BLK: usize = 68;
const GPE0_BLK: usize = 80;
const GPE1_BLK: usize = 84;
const PM1_CNT_LEN: usize = 89;
const GPE0_BLK_LEN: usize = 92;
const GPE1_BLK_LEN: usize = 93;
const X_PM1A_CNT_BLK: usize = 172;
const X_PM1B_CNT_BLK: usize = 184;
const X_GPE0_BLK: usize = 220;
const X_GPE1_BLK: usize = 232;
const PM1A_EVT_BLK: usize = 56;
const PM1B_EVT_BLK: usize = 60;
const PM1_EVT_LEN: usize = 88;
const X_PM1A_EVT_BLK: usize = 148;
const X_PM1B_EVT_BLK: usize = 160;
const PM_TMR_BLK: usize = 76;
const PM_TMR_LEN: usize = 91;
const X_PM_TMR_BLK: usize = 208;
const CENTURY: usize = 108;
const IAPC_BOOT_ARCH: usize = 109;
const FLAGS: usize = 112;
const RESET_REG: usize = 116;
const RESET_VALUE: usize = 128;
/// IAPC_BOOT_ARCH bit 1: the machine has an 8042 (or an equivalent).
const BOOT_ARCH_8042: u16 = 1 << 1;
/// IAPC_BOOT_ARCH bit 5: the machine has no CMOS RTC.
const BOOT_ARCH_NO_CMOS_RTC: u16 = 1 << 5;
/// The CMOS RAM a century register may be in: past the clock's own
/// registers (0x00 to 0x0D), in the standard 128-byte bank.
const CMOS_RAM: core::ops::RangeInclusive<u8> = 0x0E..=0x7F;
/// Flags bit 10: the reset register is supported.
const RESET_REG_SUP: u32 = 1 << 10;
/// Flags bit 8: the PM timer's counter is 32 bits.
const TMR_VAL_EXT: u32 = 1 << 8;
/// Flags bit 4: the power button is a control-method device, not fixed.
const PWR_BUTTON: u32 = 1 << 4;
/// Flags bit 20: a hardware-reduced ACPI machine, whose fixed hardware
/// fields (CENTURY among them) mean nothing.
const HW_REDUCED_ACPI: u32 = 1 << 20;

/// Reads `fadt` (a whole, checked table) into `platform`. IAPC_BOOT_ARCH exists
/// from revision 2 on; an older FADT, like none at all, leaves the 8042 and the
/// CMOS RTC assumed. CENTURY is kept only when it names a byte of CMOS RAM: 0
/// says there is no century register, and a clock register or an index past
/// the bank is no century register either.
pub(crate) fn apply(fadt: &[u8], platform: &mut Platform) {
    let revision = fadt.get(8).copied().unwrap_or(0);
    if revision >= 2 && fadt.len() >= IAPC_BOOT_ARCH + 2 {
        let arch = u16::from_le_bytes([fadt[IAPC_BOOT_ARCH], fadt[IAPC_BOOT_ARCH + 1]]);
        platform.no_8042 = arch & BOOT_ARCH_8042 == 0;
        platform.no_cmos_rtc = arch & BOOT_ARCH_NO_CMOS_RTC != 0;
    }
    let reduced = fadt.len() >= FLAGS + 4 && u32_at(fadt, FLAGS) & HW_REDUCED_ACPI != 0;
    platform.rtc_century = fadt
        .get(CENTURY)
        .copied()
        .filter(|at| CMOS_RAM.contains(at) && !reduced);
    platform.pm_timer = pm_timer(fadt);
    if fadt.len() >= FLAGS + 4 {
        platform.power_button = match power_button(fadt) {
            Ok(button) => Button::Fixed(button),
            Err(why) => Button::None(why),
        };
    }
    if fadt.len() > RESET_VALUE && u32_at(fadt, FLAGS) & RESET_REG_SUP != 0 {
        let register = Gas {
            space: match fadt[RESET_REG] {
                0 => Space::Memory,
                1 => Space::Io,
                2 => Space::PciConfig,
                other => Space::Other(other),
            },
            width: fadt[RESET_REG + 1],
            address: u64_at(fadt, RESET_REG + 4),
        };
        if register.address != 0 {
            platform.reset = Some(Reset {
                register,
                value: fadt[RESET_VALUE],
            });
        }
    }
}

/// The PM timer's port: X_PM_TMR_BLK when it is an I/O address, else
/// PM_TMR_BLK with its length of 4. A timer only in memory space is not read
/// here, and none at all is a hardware-reduced machine's.
fn pm_timer(fadt: &[u8]) -> Option<PmTimer> {
    if fadt.len() < FLAGS + 4 {
        return None;
    }
    let extended = (fadt.len() >= X_PM_TMR_BLK + 12)
        .then(|| (fadt[X_PM_TMR_BLK], u64_at(fadt, X_PM_TMR_BLK + 4)))
        .filter(|&(_, address)| address != 0);
    let address = match extended {
        Some((1, address)) => address,
        _ if fadt[PM_TMR_LEN] == 4 => u64::from(u32_at(fadt, PM_TMR_BLK)),
        _ => return None,
    };
    let port = u16::try_from(address).ok().filter(|&port| port != 0)?;
    Some(PmTimer {
        port,
        bits32: u32_at(fadt, FLAGS) & TMR_VAL_EXT != 0,
    })
}

/// The fixed power button: not on a hardware-reduced machine nor where
/// PWR_BUTTON makes it a control-method device; else SCI_INT, PM1_EVT_LEN
/// (even, at least 4) and PM1a's block, with PM1b's if it has one. `fadt`
/// reaches its flags.
fn power_button(fadt: &[u8]) -> Result<FixedButton, NoButton> {
    let flags = u32_at(fadt, FLAGS);
    if flags & HW_REDUCED_ACPI != 0 {
        return Err(NoButton::HardwareReduced);
    }
    if flags & PWR_BUTTON != 0 {
        return Err(NoButton::ControlMethod);
    }
    let sci = u16::from_le_bytes([fadt[SCI_INT], fadt[SCI_INT + 1]]);
    if sci == 0 {
        return Err(NoButton::NoSci);
    }
    let len = fadt[PM1_EVT_LEN];
    if len < 4 || !len.is_multiple_of(2) {
        return Err(NoButton::BadLength(len));
    }
    let a = event_block(fadt, X_PM1A_EVT_BLK, PM1A_EVT_BLK, len)?;
    let b = event_block(fadt, X_PM1B_EVT_BLK, PM1B_EVT_BLK, len)?;
    let a = a.ok_or(NoButton::NoEventBlock)?;
    Ok(FixedButton {
        events: pm1::Events { a, b, len },
        sci,
        smi_cmd: u32_at(fadt, SMI_CMD),
        acpi_enable: fadt[ACPI_ENABLE],
        control: control(fadt),
        gpe: [
            gpe(fadt, X_GPE0_BLK, GPE0_BLK, GPE0_BLK_LEN),
            gpe(fadt, X_GPE1_BLK, GPE1_BLK, GPE1_BLK_LEN),
        ],
    })
}

/// The PM1 control blocks: PM1_CNT_LEN at least 2, and PM1a's block, with
/// PM1b's if it is usable.
fn control(fadt: &[u8]) -> Option<pm1::Control> {
    let len = fadt[PM1_CNT_LEN];
    if len < 2 {
        return None;
    }
    let a = event_block(fadt, X_PM1A_CNT_BLK, PM1A_CNT_BLK, len).ok()??;
    let b = event_block(fadt, X_PM1B_CNT_BLK, PM1B_CNT_BLK, len)
        .ok()
        .flatten();
    Some(pm1::Control { a, b })
}

/// A GPE block, when its length is even and not 0 and the block is usable.
fn gpe(fadt: &[u8], extended: usize, legacy: usize, length: usize) -> Option<pm1::Gpe> {
    let len = fadt[length];
    if len == 0 || !len.is_multiple_of(2) {
        return None;
    }
    let block = event_block(fadt, extended, legacy, len).ok()??;
    Some(pm1::Gpe { block, len })
}

/// A PM1 or GPE block's port: the X_ form when it names one, which must be in
/// I/O space, else the 32-bit form; None when neither does. The whole block,
/// `len` bytes, is below port 0x10000.
fn event_block(
    fadt: &[u8],
    extended: usize,
    legacy: usize,
    len: u8,
) -> Result<Option<u16>, NoButton> {
    let x = (fadt.len() >= extended + 12)
        .then(|| (fadt[extended], u64_at(fadt, extended + 4)))
        .filter(|&(_, address)| address != 0);
    let address = match x {
        Some((1, address)) => address,
        Some(_) => return Err(NoButton::NotIo),
        None => u64::from(u32_at(fadt, legacy)),
    };
    if address == 0 {
        return Ok(None);
    }
    if address.saturating_add(u64::from(len)) > 0x1_0000 {
        return Err(NoButton::NotIo);
    }
    Ok(Some(address as u16))
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    use alloc::vec::Vec;

    /// A FADT of `revision` with `arch`, `flags` and the reset register at
    /// `address` in `space`.
    fn fadt(revision: u8, arch: u16, flags: u32, space: u8, address: u64) -> Vec<u8> {
        let mut t = vec![0u8; 276];
        t[..4].copy_from_slice(b"FACP");
        t[8] = revision;
        t[IAPC_BOOT_ARCH..IAPC_BOOT_ARCH + 2].copy_from_slice(&arch.to_le_bytes());
        t[FLAGS..FLAGS + 4].copy_from_slice(&flags.to_le_bytes());
        t[RESET_REG] = space;
        t[RESET_REG + 1] = 8;
        t[RESET_REG + 4..RESET_REG + 12].copy_from_slice(&address.to_le_bytes());
        t[RESET_VALUE] = 0x0F;
        t
    }

    #[test]
    fn q35s_reset_register_and_8042_are_read() {
        // QEMU q35: reset by writing 0xF to port 0xCF9; an 8042 is present.
        let mut platform = Platform::default();
        apply(
            &fadt(5, BOOT_ARCH_8042, RESET_REG_SUP, 1, 0xCF9),
            &mut platform,
        );
        let reset = platform.reset.unwrap();
        assert_eq!(reset.register.space, Space::Io);
        assert_eq!(reset.register.address, 0xCF9);
        assert_eq!(reset.register.width, 8);
        assert_eq!(reset.value, 0x0F);
        assert!(!platform.no_8042);
    }

    #[test]
    fn no_8042_is_read_only_from_revision_2() {
        let mut platform = Platform::default();
        apply(&fadt(5, 0, 0, 1, 0xCF9), &mut platform);
        assert!(platform.no_8042);
        assert_eq!(platform.reset, None, "the reset register is not supported");
        let mut platform = Platform::default();
        apply(&fadt(1, 0, 0, 1, 0xCF9), &mut platform);
        assert!(!platform.no_8042, "ACPI 1.0 has no IAPC_BOOT_ARCH");
    }

    #[test]
    fn no_cmos_rtc_is_read_from_revision_2() {
        let mut platform = Platform::default();
        apply(&fadt(5, BOOT_ARCH_NO_CMOS_RTC, 0, 1, 0), &mut platform);
        assert!(platform.no_cmos_rtc);
        let mut platform = Platform::default();
        apply(&fadt(5, BOOT_ARCH_8042, 0, 1, 0), &mut platform);
        assert!(!platform.no_cmos_rtc, "q35 has one");
        let mut platform = Platform::default();
        apply(&fadt(1, BOOT_ARCH_NO_CMOS_RTC, 0, 1, 0), &mut platform);
        assert!(!platform.no_cmos_rtc, "ACPI 1.0 has no IAPC_BOOT_ARCH");
    }

    #[test]
    fn the_century_register_is_kept_only_when_it_names_cmos_ram() {
        // QEMU q35 names 0x32.
        let at = |index: u8| {
            let mut t = fadt(5, BOOT_ARCH_8042, 0, 1, 0);
            t[CENTURY] = index;
            let mut platform = Platform::default();
            apply(&t, &mut platform);
            platform.rtc_century
        };
        assert_eq!(at(0x32), Some(0x32));
        assert_eq!(at(0x0E), Some(0x0E));
        assert_eq!(at(0x7F), Some(0x7F));
        assert_eq!(at(0), None, "0: no century register");
        for clock in [0x00, 0x07, 0x09, 0x0B, 0x0D] {
            assert_eq!(at(clock), None, "{clock:#x} is the clock's own");
        }
        assert_eq!(at(0x80), None, "past the standard bank");
        assert_eq!(at(0xFF), None);
        let mut platform = Platform::default();
        let mut short = fadt(5, 0, 0, 1, 0);
        short[CENTURY] = 0x32;
        apply(&short[..CENTURY], &mut platform);
        assert_eq!(platform.rtc_century, None, "a FADT too short for CENTURY");
        // CENTURY is in ACPI 1.0's FADT too, unlike IAPC_BOOT_ARCH.
        let mut first = fadt(1, 0, 0, 1, 0);
        first[CENTURY] = 0x32;
        let mut platform = Platform::default();
        apply(&first, &mut platform);
        assert_eq!(platform.rtc_century, Some(0x32));
    }

    #[test]
    fn a_hardware_reduced_machine_has_no_century_register() {
        let mut t = fadt(6, 0, HW_REDUCED_ACPI, 1, 0);
        t[CENTURY] = 0x32;
        let mut platform = Platform::default();
        apply(&t, &mut platform);
        assert_eq!(platform.rtc_century, None);
        t[FLAGS..FLAGS + 4].copy_from_slice(&0u32.to_le_bytes());
        apply(&t, &mut platform);
        assert_eq!(platform.rtc_century, Some(0x32));
    }

    #[test]
    fn the_pm_timer_is_read_from_x_pm_tmr_blk_or_pm_tmr_blk() {
        // QEMU q35: port 0x608, 24 bits.
        let mut t = fadt(5, BOOT_ARCH_8042, RESET_REG_SUP, 1, 0xCF9);
        t[PM_TMR_BLK..PM_TMR_BLK + 4].copy_from_slice(&0x608u32.to_le_bytes());
        t[PM_TMR_LEN] = 4;
        let mut platform = Platform::default();
        apply(&t, &mut platform);
        let legacy = PmTimer {
            port: 0x608,
            bits32: false,
        };
        assert_eq!(platform.pm_timer, Some(legacy));
        // X_PM_TMR_BLK in I/O space wins, and TMR_VAL_EXT makes it 32 bits.
        t[X_PM_TMR_BLK] = 1;
        t[X_PM_TMR_BLK + 4..X_PM_TMR_BLK + 12].copy_from_slice(&0x1808u64.to_le_bytes());
        t[FLAGS..FLAGS + 4].copy_from_slice(&(RESET_REG_SUP | TMR_VAL_EXT).to_le_bytes());
        apply(&t, &mut platform);
        let extended = PmTimer {
            port: 0x1808,
            bits32: true,
        };
        assert_eq!(platform.pm_timer, Some(extended));
        // In memory space it is not read; PM_TMR_BLK stands in.
        t[X_PM_TMR_BLK] = 0;
        apply(&t, &mut platform);
        assert_eq!(platform.pm_timer.map(|pm| pm.port), Some(0x608));
        // A wrong length, a port past 16 bits, and none at all.
        t[PM_TMR_LEN] = 2;
        apply(&t, &mut platform);
        assert_eq!(platform.pm_timer, None);
        t[X_PM_TMR_BLK] = 1;
        t[X_PM_TMR_BLK + 4..X_PM_TMR_BLK + 12].copy_from_slice(&0x1_0000u64.to_le_bytes());
        apply(&t, &mut platform);
        assert_eq!(platform.pm_timer, None);
        apply(&fadt(5, 0, 0, 1, 0xCF9), &mut platform);
        assert_eq!(platform.pm_timer, None);
    }

    #[test]
    fn other_spaces_and_short_tables_are_handled() {
        let mut platform = Platform::default();
        apply(&fadt(5, 0, RESET_REG_SUP, 0, 0xFED0_0000), &mut platform);
        assert_eq!(platform.reset.unwrap().register.space, Space::Memory);
        apply(&fadt(5, 0, RESET_REG_SUP, 9, 0x10), &mut platform);
        assert_eq!(platform.reset.unwrap().register.space, Space::Other(9));
        let mut platform = Platform::default();
        apply(&fadt(5, 0, RESET_REG_SUP, 1, 0), &mut platform);
        assert_eq!(platform.reset, None, "address 0 is no register");
        let mut platform = Platform::default();
        apply(&fadt(5, 0, RESET_REG_SUP, 1, 0xCF9)[..100], &mut platform);
        assert_eq!(
            platform,
            Platform::default(),
            "a short FADT changes nothing"
        );
    }

    /// q35's FADT with its power button: PM1a at port 0x600, 4 bytes, SCI 9.
    fn q35() -> Vec<u8> {
        let mut t = fadt(5, BOOT_ARCH_8042, RESET_REG_SUP, 1, 0xCF9);
        t[SCI_INT..SCI_INT + 2].copy_from_slice(&9u16.to_le_bytes());
        t[PM1A_EVT_BLK..PM1A_EVT_BLK + 4].copy_from_slice(&0x600u32.to_le_bytes());
        t[PM1_EVT_LEN] = 4;
        // SMI_CMD 0xB2 taking 2, PM1a_CNT at 0x604, GPE0 at 0x620 (16 bytes).
        t[SMI_CMD..SMI_CMD + 4].copy_from_slice(&0xB2u32.to_le_bytes());
        t[ACPI_ENABLE] = 2;
        t[PM1A_CNT_BLK..PM1A_CNT_BLK + 4].copy_from_slice(&0x604u32.to_le_bytes());
        t[PM1_CNT_LEN] = 2;
        t[GPE0_BLK..GPE0_BLK + 4].copy_from_slice(&0x620u32.to_le_bytes());
        t[GPE0_BLK_LEN] = 16;
        t
    }

    fn fixed(t: &[u8]) -> FixedButton {
        match button(t) {
            Button::Fixed(button) => button,
            other => panic!("no fixed button: {other:?}"),
        }
    }

    fn button(t: &[u8]) -> Button {
        let mut platform = Platform::default();
        apply(t, &mut platform);
        platform.power_button
    }

    fn x_block(t: &mut [u8], at: usize, space: u8, address: u64) {
        t[at] = space;
        t[at + 1] = 32;
        t[at + 4..at + 12].copy_from_slice(&address.to_le_bytes());
    }

    #[test]
    fn q35s_fixed_power_button_is_read() {
        let fixed = FixedButton {
            events: pm1::Events {
                a: 0x600,
                b: None,
                len: 4,
            },
            sci: 9,
            smi_cmd: 0xB2,
            acpi_enable: 2,
            control: Some(pm1::Control { a: 0x604, b: None }),
            gpe: [
                Some(pm1::Gpe {
                    block: 0x620,
                    len: 16,
                }),
                None,
            ],
        };
        assert_eq!(button(&q35()), Button::Fixed(fixed));
        assert_eq!(fixed.events.enable(0x600), 0x602);
        assert_eq!(pm1::Events::status(0x600), 0x600);
        // The X_ form in I/O space wins over the 32-bit one.
        let mut t = q35();
        x_block(&mut t, X_PM1A_EVT_BLK, 1, 0x1600);
        x_block(&mut t, X_PM1B_EVT_BLK, 1, 0x1700);
        let Button::Fixed(found) = button(&t) else {
            panic!("no button")
        };
        assert_eq!((found.events.a, found.events.b), (0x1600, Some(0x1700)));
        assert_eq!(found.events.blocks().collect::<Vec<_>>(), [0x1600, 0x1700]);
        // A 32-bit PM1b alone.
        let mut t = q35();
        t[PM1B_EVT_BLK..PM1B_EVT_BLK + 4].copy_from_slice(&0x680u32.to_le_bytes());
        let Button::Fixed(found) = button(&t) else {
            panic!("no button")
        };
        assert_eq!(found.events.b, Some(0x680));
    }

    #[test]
    fn no_pm1b_is_one_block() {
        let Button::Fixed(found) = button(&q35()) else {
            panic!("no button")
        };
        assert_eq!(found.events.b, None);
        assert_eq!(found.events.blocks().collect::<Vec<_>>(), [0x600]);
    }

    #[test]
    fn no_fixed_button_where_the_flags_say_so() {
        let mut t = q35();
        let flags = |t: &mut Vec<u8>, f: u32| t[FLAGS..FLAGS + 4].copy_from_slice(&f.to_le_bytes());
        flags(&mut t, HW_REDUCED_ACPI);
        assert_eq!(button(&t), Button::None(NoButton::HardwareReduced));
        flags(&mut t, PWR_BUTTON);
        assert_eq!(button(&t), Button::None(NoButton::ControlMethod));
        flags(&mut t, PWR_BUTTON | HW_REDUCED_ACPI);
        assert_eq!(button(&t), Button::None(NoButton::HardwareReduced));
        assert_eq!(
            button(&q35()[..FLAGS + 3]),
            Button::NoFadt,
            "too short for its flags"
        );
    }

    #[test]
    fn an_event_block_length_of_0_odd_or_under_4_is_refused() {
        for len in [0u8, 1, 2, 3, 5, 7, 255] {
            let mut t = q35();
            t[PM1_EVT_LEN] = len;
            assert_eq!(button(&t), Button::None(NoButton::BadLength(len)), "{len}");
        }
        for len in [4u8, 6, 8, 254] {
            let mut t = q35();
            t[PM1_EVT_LEN] = len;
            assert!(matches!(button(&t), Button::Fixed(_)), "{len}");
        }
    }

    #[test]
    fn an_sci_int_of_0_is_no_sci() {
        let mut t = q35();
        t[SCI_INT..SCI_INT + 2].copy_from_slice(&0u16.to_le_bytes());
        assert_eq!(button(&t), Button::None(NoButton::NoSci));
        // A large one is read; whether an I/O APIC has the pin is the kernel's.
        t[SCI_INT..SCI_INT + 2].copy_from_slice(&0xFFFFu16.to_le_bytes());
        assert!(matches!(button(&t), Button::Fixed(f) if f.sci == 0xFFFF));
    }

    #[test]
    fn blocks_outside_io_space_or_past_its_end_are_refused() {
        let mut t = q35();
        t[PM1A_EVT_BLK..PM1A_EVT_BLK + 4].copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(button(&t), Button::None(NoButton::NoEventBlock));
        // PM1b alone is no PM1a.
        t[PM1B_EVT_BLK..PM1B_EVT_BLK + 4].copy_from_slice(&0x680u32.to_le_bytes());
        assert_eq!(button(&t), Button::None(NoButton::NoEventBlock));
        let mut t = q35();
        x_block(&mut t, X_PM1A_EVT_BLK, 0, 0xFED0_0000);
        assert_eq!(button(&t), Button::None(NoButton::NotIo), "memory space");
        let mut t = q35();
        x_block(&mut t, X_PM1B_EVT_BLK, 2, 0x10);
        assert_eq!(button(&t), Button::None(NoButton::NotIo), "PCI space");
        for (address, fits) in [(0xFFFC, true), (0xFFFD, false), (u64::MAX, false)] {
            let mut t = q35();
            x_block(&mut t, X_PM1A_EVT_BLK, 1, address);
            assert_eq!(matches!(button(&t), Button::Fixed(_)), fits, "{address:#x}");
        }
        let mut t = q35();
        t[PM1A_EVT_BLK..PM1A_EVT_BLK + 4].copy_from_slice(&0x1_0000u32.to_le_bytes());
        assert_eq!(button(&t), Button::None(NoButton::NotIo));
        // A FADT that ends before the X_ blocks uses the 32-bit ones.
        assert!(matches!(
            button(&q35()[..X_PM1A_EVT_BLK + 11]),
            Button::Fixed(_)
        ));
    }

    #[test]
    fn the_control_blocks_are_read_from_their_x_or_32_bit_forms() {
        let mut t = q35();
        x_block(&mut t, X_PM1A_CNT_BLK, 1, 0x1604);
        x_block(&mut t, X_PM1B_CNT_BLK, 1, 0x1704);
        let control = fixed(&t).control.unwrap();
        assert_eq!((control.a, control.b), (0x1604, Some(0x1704)));
        assert_eq!(control.blocks().collect::<Vec<_>>(), [0x1604, 0x1704]);
        let mut t = q35();
        t[PM1B_CNT_BLK..PM1B_CNT_BLK + 4].copy_from_slice(&0x684u32.to_le_bytes());
        assert_eq!(fixed(&t).control.unwrap().b, Some(0x684));
    }

    #[test]
    fn an_unusable_control_block_is_none_and_keeps_the_button() {
        // Then SMI_CMD alone decides (pm1::owner).
        for len in [0u8, 1] {
            let mut t = q35();
            t[PM1_CNT_LEN] = len;
            assert_eq!(fixed(&t).control, None, "{len}");
        }
        let mut t = q35();
        t[PM1A_CNT_BLK..PM1A_CNT_BLK + 4].copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(fixed(&t).control, None, "no PM1a_CNT");
        let mut t = q35();
        x_block(&mut t, X_PM1A_CNT_BLK, 0, 0xFED0_0000);
        assert_eq!(fixed(&t).control, None, "memory space");
        let mut t = q35();
        t[PM1A_CNT_BLK..PM1A_CNT_BLK + 4].copy_from_slice(&0xFFFFu32.to_le_bytes());
        assert_eq!(fixed(&t).control, None, "past 0xFFFF");
        // A bad PM1b is left out; PM1a stays.
        let mut t = q35();
        x_block(&mut t, X_PM1B_CNT_BLK, 2, 0x10);
        assert_eq!(fixed(&t).control, Some(pm1::Control { a: 0x604, b: None }));
        // No SMI_CMD: a machine with no legacy mode.
        let mut t = q35();
        t[SMI_CMD..SMI_CMD + 4].copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(fixed(&t).smi_cmd, 0);
    }

    #[test]
    fn gpe_blocks_need_an_even_length_and_io_space() {
        let gpe = |t: &[u8]| fixed(t).gpe;
        let mut t = q35();
        t[GPE1_BLK..GPE1_BLK + 4].copy_from_slice(&0x630u32.to_le_bytes());
        t[GPE1_BLK_LEN] = 4;
        assert_eq!(
            gpe(&t),
            [
                Some(pm1::Gpe {
                    block: 0x620,
                    len: 16
                }),
                Some(pm1::Gpe {
                    block: 0x630,
                    len: 4
                })
            ]
        );
        let ports: Vec<u16> = gpe(&t)[0].unwrap().enables().collect();
        assert_eq!(
            ports,
            (0x628..0x630).collect::<Vec<u16>>(),
            "the second half"
        );
        x_block(&mut t, X_GPE0_BLK, 1, 0x1620);
        x_block(&mut t, X_GPE1_BLK, 0, 0xFED0_0000);
        assert_eq!(gpe(&t)[0].unwrap().block, 0x1620, "the X_ form wins");
        assert_eq!(gpe(&t)[1], None, "memory space");
        for len in [0u8, 1, 3, 255] {
            let mut t = q35();
            t[GPE0_BLK_LEN] = len;
            assert_eq!(gpe(&t)[0], None, "{len}");
        }
        // A block that ends at 0x10000 fits, and its last port is 0xFFFF.
        let mut t = q35();
        t[GPE0_BLK..GPE0_BLK + 4].copy_from_slice(&0xFFF0u32.to_le_bytes());
        let last = gpe(&t)[0].unwrap().enables().last();
        assert_eq!(last, Some(0xFFFF));
        t[GPE0_BLK..GPE0_BLK + 4].copy_from_slice(&0xFFF2u32.to_le_bytes());
        assert_eq!(gpe(&t)[0], None, "past 0xFFFF");
    }
}
