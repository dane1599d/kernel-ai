//! SETTINGS (RFC 9113 6.5): the six defined parameters and their ranges.

use crate::Code;
use crate::fail::{Failure, conn};

pub const HEADER_TABLE_SIZE: u16 = 1;
pub const ENABLE_PUSH: u16 = 2;
pub const MAX_CONCURRENT_STREAMS: u16 = 3;
pub const INITIAL_WINDOW_SIZE: u16 = 4;
pub const MAX_FRAME_SIZE: u16 = 5;
pub const MAX_HEADER_LIST_SIZE: u16 = 6;

/// The values of one endpoint's settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub header_table_size: u32,
    pub enable_push: bool,
    /// `None` is unlimited, the protocol's start.
    pub max_concurrent_streams: Option<u32>,
    pub initial_window_size: u32,
    pub max_frame_size: u32,
    /// `None` is unlimited.
    pub max_header_list_size: Option<u32>,
}

impl Default for Settings {
    /// The protocol's initial values.
    fn default() -> Self {
        Settings {
            header_table_size: 4096,
            enable_push: true,
            max_concurrent_streams: None,
            initial_window_size: 65_535,
            max_frame_size: 16_384,
            max_header_list_size: None,
        }
    }
}

/// Check one value against its range (6.5.2) without applying it.
pub fn check(id: u16, value: u32) -> Result<(), Failure> {
    match id {
        ENABLE_PUSH if value > 1 => conn(Code::ProtocolError),
        INITIAL_WINDOW_SIZE if value > (1 << 31) - 1 => conn(Code::FlowControlError),
        MAX_FRAME_SIZE if !(16_384..=16_777_215).contains(&value) => conn(Code::ProtocolError),
        _ => Ok(()),
    }
}

impl Settings {
    /// Apply one entry, checked. An unknown id is ignored (6.5.2).
    pub fn apply(&mut self, id: u16, value: u32) -> Result<(), Failure> {
        check(id, value)?;
        match id {
            HEADER_TABLE_SIZE => self.header_table_size = value,
            ENABLE_PUSH => self.enable_push = value == 1,
            MAX_CONCURRENT_STREAMS => self.max_concurrent_streams = Some(value),
            INITIAL_WINDOW_SIZE => self.initial_window_size = value,
            MAX_FRAME_SIZE => self.max_frame_size = value,
            MAX_HEADER_LIST_SIZE => self.max_header_list_size = Some(value),
            _ => {}
        }
        Ok(())
    }

    /// The entries that differ from the protocol's initial values, in id
    /// order: what a SETTINGS frame for these settings carries.
    pub fn entries(&self) -> alloc::vec::Vec<(u16, u32)> {
        let d = Settings::default();
        let mut v = alloc::vec::Vec::new();
        if self.header_table_size != d.header_table_size {
            v.push((HEADER_TABLE_SIZE, self.header_table_size));
        }
        if self.enable_push != d.enable_push {
            v.push((ENABLE_PUSH, self.enable_push as u32));
        }
        if let Some(n) = self.max_concurrent_streams {
            v.push((MAX_CONCURRENT_STREAMS, n));
        }
        if self.initial_window_size != d.initial_window_size {
            v.push((INITIAL_WINDOW_SIZE, self.initial_window_size));
        }
        if self.max_frame_size != d.max_frame_size {
            v.push((MAX_FRAME_SIZE, self.max_frame_size));
        }
        if let Some(n) = self.max_header_list_size {
            v.push((MAX_HEADER_LIST_SIZE, n));
        }
        v
    }
}
