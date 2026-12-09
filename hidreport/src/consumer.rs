//! The consumer page's media keys (HID Usage Tables 1.5, chapter 15), for
//! the taskbar's volume and playback control: volume up and down, mute,
//! play/pause, next and previous track. A keyboard's media keys and a
//! headset's buttons send them, as one bit per usage (Variable) or as usage
//! indexes (Array); both are read.

use crate::{Descriptor, Kind, page, usage};

/// A media key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    VolumeUp,
    VolumeDown,
    Mute,
    PlayPause,
    Next,
    Previous,
}

const KEYS: [(u16, Key); 6] = [
    (0xE9, Key::VolumeUp),
    (0xEA, Key::VolumeDown),
    (0xE2, Key::Mute),
    (0xCD, Key::PlayPause),
    (0xB5, Key::Next),
    (0xB6, Key::Previous),
];

/// The media key a full usage names.
pub fn key(full: u32) -> Option<Key> {
    KEYS.iter()
        .find(|(id, _)| full == usage(page::CONSUMER, *id))
        .map(|(_, key)| *key)
}

fn bit(key: Key) -> u8 {
    1 << KEYS.iter().position(|(_, k)| *k == key).unwrap_or(0)
}

/// The media keys held down, to tell presses and releases apart.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Consumer {
    down: u8,
}

impl Consumer {
    pub const fn new() -> Self {
        Self { down: 0 }
    }

    /// Takes one input report and calls `key` with each media key that
    /// changed and whether it is now down: releases first, then presses. A
    /// report with no consumer-page field (another report ID's) changes
    /// nothing.
    pub fn report(
        &mut self,
        descriptor: &Descriptor,
        report: &[u8],
        mut key: impl FnMut(Key, bool),
    ) {
        let Some((id, payload)) = descriptor.split(report) else {
            return;
        };
        let mut now = 0u8;
        let mut ours = false;
        for field in descriptor.report(Kind::Input, id) {
            if !descriptor.on_page(field, page::CONSUMER) {
                continue;
            }
            ours = true;
            for index in 0..field.count {
                let Some(value) = field.value(payload, index) else {
                    break;
                };
                let held = match field.variable {
                    true if value != 0 => descriptor.usage(field, index),
                    true => None,
                    false => descriptor.array_usage(field, value),
                };
                if let Some(k) = held.and_then(self::key) {
                    now |= bit(k);
                }
            }
        }
        if !ours {
            return;
        }
        for (_, k) in KEYS {
            if self.down & bit(k) != 0 && now & bit(k) == 0 {
                key(k, false);
            }
        }
        for (_, k) in KEYS {
            if self.down & bit(k) == 0 && now & bit(k) != 0 {
                key(k, true);
            }
        }
        self.down = now;
    }
}
