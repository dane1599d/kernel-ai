//! The public vocabulary of [`super::Connection`]: roles, states, the
//! configuration, and the events a frame produces.

use crate::Code;
use crate::settings::Settings;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Client,
    Server,
}

/// A stream's state (5.1). `Idle` and `Closed` are not stored: an identifier
/// above the highest the initiator has used is idle, a lower one that is not
/// stored is closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Idle,
    ReservedRemote,
    Open,
    HalfClosedLocal,
    HalfClosedRemote,
    Closed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    /// What we tell the peer, applied when it acknowledges. Its
    /// `max_concurrent_streams` bounds the streams the peer may open.
    pub local: Settings,
    /// The most octets of one field block (HEADERS or PUSH_PROMISE and its
    /// CONTINUATIONs) held before it is decoded; past it, ENHANCE_YOUR_CALM.
    pub max_header_block: usize,
    /// The most frames of one field block, empty ones too.
    pub max_header_frames: usize,
    /// The most streams of either kind in the table, whatever the settings say.
    pub max_streams: u32,
}

/// Why a [`Config`] was refused by [`Connection::new`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigError {
    /// `local.max_frame_size` outside 16,384..=16,777,215.
    MaxFrameSize,
    /// `local.initial_window_size` above 2^31-1.
    InitialWindowSize,
}

impl Config {
    /// Check the ranges the protocol gives our settings (6.5.2).
    pub fn validate(&self) -> Result<(), ConfigError> {
        if !(16_384..=16_777_215).contains(&self.local.max_frame_size) {
            return Err(ConfigError::MaxFrameSize);
        }
        if self.local.initial_window_size > (1 << 31) - 1 {
            return Err(ConfigError::InitialWindowSize);
        }
        Ok(())
    }
}

impl Default for Config {
    fn default() -> Self {
        Config {
            // No push by default, for either role: a client then takes no
            // PUSH_PROMISE, and a server that includes the setting may only
            // send 0 (6.5.2).
            local: Settings {
                enable_push: false,
                max_concurrent_streams: Some(100),
                ..Settings::default()
            },
            max_header_block: 64 * 1024,
            max_header_frames: 32,
            max_streams: 1000,
        }
    }
}

/// What to do with a field block that has arrived.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handling {
    /// Decode it and use it.
    Deliver,
    /// Decode it to keep the compression state, then drop it: the stream was
    /// reset by us and the frame was already in flight (5.1, "closed").
    Discard,
    /// Decode it, drop it and send RST_STREAM with REFUSED_STREAM: for a new
    /// stream over the concurrent limit, or for a promised stream that we do
    /// not keep (over the limit, or its associated stream was reset). The
    /// stream to reset is [`Event::refused`]: the promised one for a push.
    Refuse,
}

impl Event {
    /// For a block to refuse, the stream to send RST_STREAM(REFUSED_STREAM)
    /// on: the promised stream of a push, else the stream itself.
    pub fn refused(&self) -> Option<u32> {
        match *self {
            Event::Block {
                stream,
                promised,
                how: Handling::Refuse,
                ..
            } => Some(promised.unwrap_or(stream)),
            _ => None,
        }
    }
}

/// What a frame did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// DATA took `len` octets of the windows (padding counts). Give them back
    /// with [`Connection::grant`] once the application has used them. Octets
    /// that are dropped (`discard`, or a stream error on the frame) are
    /// collected for you by [`Connection::take_unreturned`].
    Data {
        stream: u32,
        len: u32,
        end_stream: bool,
        /// The stream was reset by us; drop the data.
        discard: bool,
    },
    /// Part of a field block was held; more frames follow.
    Continued,
    /// A whole field block is in [`Connection::block`]: hand it to the HPACK
    /// decoder, in the order they arrive.
    Block {
        stream: u32,
        end_stream: bool,
        /// For a PUSH_PROMISE, the stream it promises.
        promised: Option<u32>,
        how: Handling,
    },
    Priority {
        stream: u32,
    },
    /// The peer reset the stream.
    Reset {
        stream: u32,
        code: Code,
    },
    /// The peer's settings, now in [`Connection::peer`]: acknowledge them with
    /// `write_settings_ack` and tell the HPACK encoder
    /// `header_table_size`.
    Settings,
    /// The peer applied our oldest unacknowledged settings, which are now in
    /// [`Connection::local`]: tell the HPACK decoder `header_table_size`.
    SettingsAck(Settings),
    /// Answer with `write_ping(data, true)`.
    Ping {
        data: [u8; 8],
    },
    PingAck {
        data: [u8; 8],
    },
    GoAway {
        last_stream: u32,
        code: Code,
    },
    WindowUpdate {
        stream: u32,
        increment: u32,
    },
    /// A frame of an unknown type, or a WINDOW_UPDATE, PRIORITY or RST_STREAM
    /// for a stream that is gone.
    Ignored,
}
