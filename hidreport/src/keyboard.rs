//! A keyboard that is not in boot protocol (HID Usage Tables 1.5, chapter
//! 10): keys as a bitmap with a bit per usage (NKRO, so any number of keys
//! held), as arrays of usages (six-key rollover), or both, modifiers
//! included. An array holding ErrorRollOver, POSTFail or ErrorUndefined (1 to
//! 3) means too many keys are down: the report is passed over.

use crate::{Descriptor, Kind, page};

/// Usages 1 to 3 in an array: the keyboard cannot say which keys are down.
const PHANTOM: core::ops::RangeInclusive<u32> = 1..=3;

/// The keys held down: a bit per keyboard-page usage 0 to 255.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Keyboard {
    down: [u8; 32],
}

impl Keyboard {
    pub const fn new() -> Self {
        Self { down: [0; 32] }
    }

    /// Whether usage `id` is held.
    pub fn held(&self, id: u8) -> bool {
        self.down[usize::from(id / 8)] & (1 << (id % 8)) != 0
    }

    /// Takes one input report and calls `key` with each keyboard usage that
    /// changed and whether it is now down: releases first, then presses,
    /// each in usage order. A report with no keyboard-page field, or with a
    /// phantom state, changes nothing.
    pub fn report(
        &mut self,
        descriptor: &Descriptor,
        report: &[u8],
        mut key: impl FnMut(u8, bool),
    ) {
        let Some((id, payload)) = descriptor.split(report) else {
            return;
        };
        let mut now = [0u8; 32];
        let mut ours = false;
        let set = |usage: u32, now: &mut [u8; 32]| {
            if usage >> 16 == u32::from(page::KEYBOARD) && usage & 0xFFFF <= 0xFF {
                let id = (usage & 0xFF) as usize;
                now[id / 8] |= 1 << (id % 8);
            }
        };
        for field in descriptor.report(Kind::Input, id) {
            if !descriptor.on_page(field, page::KEYBOARD) {
                continue;
            }
            ours = true;
            for index in 0..field.count {
                let Some(value) = field.value(payload, index) else {
                    break;
                };
                if field.variable {
                    if value != 0
                        && let Some(usage) = descriptor.usage(field, index)
                    {
                        set(usage, &mut now);
                    }
                    continue;
                }
                let Some(usage) = descriptor.array_usage(field, value) else {
                    continue;
                };
                if PHANTOM.contains(&(usage & 0xFFFF)) {
                    return;
                }
                set(usage, &mut now);
            }
        }
        // Usage 0 is no key, whatever a bitmap's bit 0 says.
        now[0] &= !1;
        if !ours {
            return;
        }
        for down in [false, true] {
            for id in 0..=255u8 {
                let is = now[usize::from(id / 8)] & (1 << (id % 8)) != 0;
                if self.held(id) != is && is == down {
                    key(id, down);
                }
            }
        }
        self.down = now;
    }
}
