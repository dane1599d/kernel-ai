//! HTTP/2 error codes (RFC 9113 7) and what a failure ends: a stream or the
//! connection (5.4).

/// An error code, as carried by RST_STREAM and GOAWAY.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Code {
    NoError,
    ProtocolError,
    InternalError,
    FlowControlError,
    SettingsTimeout,
    StreamClosed,
    FrameSizeError,
    RefusedStream,
    Cancel,
    CompressionError,
    ConnectError,
    EnhanceYourCalm,
    InadequateSecurity,
    Http11Required,
    /// A code this crate does not know; allowed on the wire (7).
    Other(u32),
}

impl Code {
    pub fn from_u32(v: u32) -> Code {
        match v {
            0 => Code::NoError,
            1 => Code::ProtocolError,
            2 => Code::InternalError,
            3 => Code::FlowControlError,
            4 => Code::SettingsTimeout,
            5 => Code::StreamClosed,
            6 => Code::FrameSizeError,
            7 => Code::RefusedStream,
            8 => Code::Cancel,
            9 => Code::CompressionError,
            10 => Code::ConnectError,
            11 => Code::EnhanceYourCalm,
            12 => Code::InadequateSecurity,
            13 => Code::Http11Required,
            n => Code::Other(n),
        }
    }

    pub fn to_u32(self) -> u32 {
        match self {
            Code::NoError => 0,
            Code::ProtocolError => 1,
            Code::InternalError => 2,
            Code::FlowControlError => 3,
            Code::SettingsTimeout => 4,
            Code::StreamClosed => 5,
            Code::FrameSizeError => 6,
            Code::RefusedStream => 7,
            Code::Cancel => 8,
            Code::CompressionError => 9,
            Code::ConnectError => 10,
            Code::EnhanceYourCalm => 11,
            Code::InadequateSecurity => 12,
            Code::Http11Required => 13,
            Code::Other(n) => n,
        }
    }
}

/// What the peer's input did. A connection error: send GOAWAY with the code
/// and close. A stream error: send RST_STREAM with the code and carry on (the
/// connection has already forgotten the stream).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Connection(Code),
    Stream(u32, Code),
}

impl Failure {
    pub fn code(self) -> Code {
        match self {
            Failure::Connection(c) | Failure::Stream(_, c) => c,
        }
    }

    pub fn is_connection(self) -> bool {
        matches!(self, Failure::Connection(_))
    }
}

pub(crate) fn conn<T>(c: Code) -> Result<T, Failure> {
    Err(Failure::Connection(c))
}
