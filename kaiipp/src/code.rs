//! Operation ids, status codes and the enums a client reads (RFC 8011).

/// An operation id (RFC 8011 5.2.15).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Operation(pub u16);

impl Operation {
    pub const PRINT_JOB: Operation = Operation(0x0002);
    pub const VALIDATE_JOB: Operation = Operation(0x0004);
    pub const CANCEL_JOB: Operation = Operation(0x0008);
    pub const GET_JOB_ATTRIBUTES: Operation = Operation(0x0009);
    pub const GET_JOBS: Operation = Operation(0x000A);
    pub const GET_PRINTER_ATTRIBUTES: Operation = Operation(0x000B);
}

/// A status code (RFC 8011 5.4.15 and on).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status(pub u16);

impl Status {
    pub const OK: Status = Status(0x0000);
    pub const OK_IGNORED_OR_SUBSTITUTED: Status = Status(0x0001);
    pub const OK_CONFLICTING: Status = Status(0x0002);
    pub const BAD_REQUEST: Status = Status(0x0400);
    pub const FORBIDDEN: Status = Status(0x0401);
    pub const NOT_AUTHENTICATED: Status = Status(0x0402);
    pub const NOT_AUTHORIZED: Status = Status(0x0403);
    pub const NOT_POSSIBLE: Status = Status(0x0404);
    pub const NOT_FOUND: Status = Status(0x0406);
    pub const DOCUMENT_FORMAT_NOT_SUPPORTED: Status = Status(0x040A);
    pub const ATTRIBUTES_OR_VALUES_NOT_SUPPORTED: Status = Status(0x040B);
    pub const DOCUMENT_FORMAT_ERROR: Status = Status(0x0411);
    pub const INTERNAL_ERROR: Status = Status(0x0500);
    pub const OPERATION_NOT_SUPPORTED: Status = Status(0x0501);
    pub const SERVICE_UNAVAILABLE: Status = Status(0x0502);
    pub const VERSION_NOT_SUPPORTED: Status = Status(0x0503);
    pub const DEVICE_ERROR: Status = Status(0x0504);
    pub const TEMPORARY_ERROR: Status = Status(0x0505);
    pub const NOT_ACCEPTING_JOBS: Status = Status(0x0506);
    pub const BUSY: Status = Status(0x0507);
    pub const JOB_CANCELED: Status = Status(0x0508);

    /// Successful-ok and its two variants (the 0x00xx class).
    pub fn is_success(self) -> bool {
        self.0 < 0x0100
    }
    pub fn is_client_error(self) -> bool {
        (0x0400..0x0500).contains(&self.0)
    }
    pub fn is_server_error(self) -> bool {
        (0x0500..0x0600).contains(&self.0)
    }
}

/// The `printer-state` enum.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrinterState {
    Idle,
    Processing,
    Stopped,
    Other(i32),
}

impl PrinterState {
    pub fn from_i32(n: i32) -> Self {
        match n {
            3 => PrinterState::Idle,
            4 => PrinterState::Processing,
            5 => PrinterState::Stopped,
            n => PrinterState::Other(n),
        }
    }
}

/// The `job-state` enum.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobState {
    Pending,
    PendingHeld,
    Processing,
    ProcessingStopped,
    Canceled,
    Aborted,
    Completed,
    Other(i32),
}

impl JobState {
    pub fn from_i32(n: i32) -> Self {
        match n {
            3 => JobState::Pending,
            4 => JobState::PendingHeld,
            5 => JobState::Processing,
            6 => JobState::ProcessingStopped,
            7 => JobState::Canceled,
            8 => JobState::Aborted,
            9 => JobState::Completed,
            n => JobState::Other(n),
        }
    }

    /// The job will change no more: canceled, aborted or completed.
    pub fn is_final(self) -> bool {
        matches!(
            self,
            JobState::Canceled | JobState::Aborted | JobState::Completed
        )
    }
}
