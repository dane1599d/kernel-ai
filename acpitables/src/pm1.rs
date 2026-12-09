//! The PM1 event registers (ACPI 6.5 section 4.8.3.1) and what one SCI's read
//! of them means, for the fixed power button. Each event block holds a status
//! register and, `PM1_EVT_LEN / 2` bytes on, an enable register; a machine
//! may split them into two blocks (PM1a and PM1b), which are read as one by
//! OR-ing them and written by writing both. A status bit is cleared by writing
//! 1 to it; a 0 leaves it as it was. An SCI is raised while any status bit is
//! set with its enable bit set.
//!
//! [`Sci`] is the kernel's handler logic without the ports: it claims a press
//! only when PWRBTN_EN was set, always clears PWRBTN_STS, and turns a status
//! storm (an SCI that keeps coming with nothing it can clear) into one
//! request to mask the interrupt.

/// PM1 status bits (ACPI 6.5 table 4.11).
pub const TMR_STS: u16 = 1 << 0;
pub const BM_STS: u16 = 1 << 4;
pub const GBL_STS: u16 = 1 << 5;
pub const PWRBTN_STS: u16 = 1 << 8;
pub const SLPBTN_STS: u16 = 1 << 9;
pub const RTC_STS: u16 = 1 << 10;
pub const PCIEXP_WAKE_STS: u16 = 1 << 14;
pub const WAK_STS: u16 = 1 << 15;

/// PM1 enable bits (ACPI 6.5 table 4.12).
pub const TMR_EN: u16 = 1 << 0;
pub const GBL_EN: u16 = 1 << 5;
pub const PWRBTN_EN: u16 = 1 << 8;
pub const SLPBTN_EN: u16 = 1 << 9;
pub const RTC_EN: u16 = 1 << 10;
/// Set, it stops a PCI Express wake; it raises no SCI either way, and is kept.
pub const PCIEXP_WAKE_DIS: u16 = 1 << 14;

/// The PM1 event blocks: I/O ports, each block `len` bytes, status first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Events {
    pub a: u16,
    pub b: Option<u16>,
    /// PM1_EVT_LEN: even and at least 4, and each block fits below 0x10000
    /// ([`crate::fadt`] checks both).
    pub len: u8,
}

impl Events {
    /// The blocks: PM1a, then PM1b if there is one.
    pub fn blocks(&self) -> impl Iterator<Item = u16> {
        [Some(self.a), self.b].into_iter().flatten()
    }

    /// The status register of `block`: its first byte.
    pub fn status(block: u16) -> u16 {
        block
    }

    /// The enable register of `block`: half the block's length on.
    pub fn enable(&self, block: u16) -> u16 {
        block + u16::from(self.len / 2)
    }
}

/// PM1 control bit 0: the PM1 events raise an SCI (ACPI mode); clear, the
/// firmware's SMI handler has them (legacy mode).
pub const SCI_EN: u16 = 1 << 0;

/// The PM1 control blocks, where SCI_EN is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Control {
    pub a: u16,
    pub b: Option<u16>,
}

impl Control {
    /// The blocks: PM1a, then PM1b if there is one.
    pub fn blocks(&self) -> impl Iterator<Item = u16> {
        [Some(self.a), self.b].into_iter().flatten()
    }
}

/// Who has the PM1 events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    /// ACPI mode: a press raises the SCI.
    Os,
    /// Legacy mode: a press raises an SMI, whose handler may cut the power
    /// at once. PM1 is left alone; entering ACPI mode (ACPI_ENABLE written to
    /// SMI_CMD) is not done here.
    Firmware,
}

/// Who has the events, from the FADT's SMI_CMD and PM1_CNT as read (the
/// blocks OR-ed; None when the FADT names no usable control block). SMI_CMD
/// 0 is a machine with no legacy mode, always in ACPI mode; otherwise it is
/// in ACPI mode only with SCI_EN set.
pub fn owner(smi_cmd: u32, control: Option<u16>) -> Owner {
    match (smi_cmd, control) {
        (0, _) => Owner::Os,
        (_, Some(control)) if control & SCI_EN != 0 => Owner::Os,
        _ => Owner::Firmware,
    }
}

/// A general-purpose event block (ACPI 6.5 section 4.8.4.1): `len` bytes at
/// `block`, the status bytes first, the enable bytes in its second half.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gpe {
    pub block: u16,
    /// GPEx_BLK_LEN: even and not 0, and the block below 0x10000.
    pub len: u8,
}

impl Gpe {
    /// The enable bytes' ports, which start zeroed: a GPE the firmware left
    /// enabled with its status set would keep the shared SCI asserted.
    pub fn enables(&self) -> impl Iterator<Item = u16> {
        let half = u32::from(self.len / 2);
        let start = u32::from(self.block) + half;
        // The block ends at or below 0x10000, so each port fits.
        (start..start + half).map(|port| port as u16)
    }
}

/// What to write to the enable registers at start: PWRBTN_EN and nothing else
/// that raises an SCI (a timer, global lock or RTC event nobody serves would
/// keep the interrupt asserted), PCIEXP_WAKE_DIS as it was.
pub fn button_only(enable: u16) -> u16 {
    (enable & PCIEXP_WAKE_DIS) | PWRBTN_EN
}

/// How many SCIs in [`STORM_WINDOW_NS`] that claim no press make a storm.
pub const STORM_LIMIT: u32 = 64;
/// The window a storm is counted in.
pub const STORM_WINDOW_NS: u64 = 1_000_000_000;

/// One SCI's work, from its status and enable reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Step {
    /// Status bits to write back (write-1-to-clear), to every block.
    pub clear: u16,
    /// The first press of the button: start the power-off.
    pub press: bool,
    /// A storm: mask the interrupt and say so; true once at most.
    pub mask: bool,
}

/// The fixed power button's SCI handler state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Sci {
    window: u64,
    count: u32,
    pressed: bool,
    masked: bool,
}

impl Sci {
    pub const fn new() -> Self {
        Sci {
            window: 0,
            count: 0,
            pressed: false,
            masked: false,
        }
    }

    /// One SCI at `now_ns`, with `status` and `enable` as read (both blocks
    /// OR-ed). PWRBTN_STS is cleared whenever it is set; it is a press only
    /// with PWRBTN_EN set, and only the first press counts. Every other SCI
    /// (another source's, a press while one is under way, a status bit that
    /// does not clear) counts toward a storm.
    pub fn on_sci(&mut self, status: u16, enable: u16, now_ns: u64) -> Step {
        let set = status & PWRBTN_STS != 0;
        let clear = if set { PWRBTN_STS } else { 0 };
        if set && enable & PWRBTN_EN != 0 && !self.pressed {
            self.pressed = true;
            return Step {
                clear,
                press: true,
                mask: false,
            };
        }
        if now_ns.saturating_sub(self.window) >= STORM_WINDOW_NS || now_ns < self.window {
            self.window = now_ns;
            self.count = 0;
        }
        self.count = self.count.saturating_add(1);
        let mask = self.count >= STORM_LIMIT && !self.masked;
        self.masked |= mask;
        Step {
            clear,
            press: false,
            mask,
        }
    }

    /// Whether a press was claimed.
    pub fn pressed(&self) -> bool {
        self.pressed
    }

    /// Whether a storm asked for the interrupt to be masked.
    pub fn masked(&self) -> bool {
        self.masked
    }
}
