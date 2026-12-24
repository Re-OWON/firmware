//! SCPI error numbers (SCPI-99 21.8) and the error queue.

use crate::{ESR_CME, ESR_DDE, ESR_EXE, ESR_QYE};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Error(i16, &'static str);

impl Error {
    pub const NONE: Error = Error(0, "No error");
    /// Not an error: a query handler that needs data the fw produces over main-loop passes (for example a screen
    /// read-out waiting for READY) returns it BEFORE writing anything; the engine stops at that unit
    /// (`Run::Suspended`) and `Scpi::resume` runs the same unit again. Never queued.
    pub const SUSPEND: Error = Error(i16::MIN, "Suspended");
    pub const SYNTAX: Error = Error(-102, "Syntax error");
    pub const DATA_TYPE: Error = Error(-104, "Data type error");
    pub const PARAMETER_NOT_ALLOWED: Error = Error(-108, "Parameter not allowed");
    pub const MISSING_PARAMETER: Error = Error(-109, "Missing parameter");
    pub const COMMAND_HEADER: Error = Error(-110, "Command header error");
    pub const UNDEFINED_HEADER: Error = Error(-113, "Undefined header");
    pub const NUMERIC_DATA: Error = Error(-120, "Numeric data error");
    pub const STRING_DATA: Error = Error(-150, "String data error");
    pub const INVALID_BLOCK_DATA: Error = Error(-161, "Invalid block data");
    pub const EXECUTION: Error = Error(-200, "Execution error");
    pub const SETTINGS_CONFLICT: Error = Error(-221, "Settings conflict");
    pub const DATA_OUT_OF_RANGE: Error = Error(-222, "Data out of range");
    pub const ILLEGAL_PARAMETER_VALUE: Error = Error(-224, "Illegal parameter value");
    pub const DATA_STALE: Error = Error(-230, "Data corrupt or stale");
    pub const HARDWARE_MISSING: Error = Error(-241, "Hardware missing");
    pub const QUEUE_OVERFLOW: Error = Error(-350, "Queue overflow");
    pub const TOO_MUCH_DATA: Error = Error(-223, "Too much data");
    pub const INPUT_BUFFER_OVERRUN: Error = Error(-363, "Input buffer overrun");
    pub const QUERY: Error = Error(-400, "Query error");
    pub const QUERY_INTERRUPTED: Error = Error(-410, "Query INTERRUPTED");
    pub const QUERY_UNTERMINATED: Error = Error(-420, "Query UNTERMINATED");

    pub const fn code(&self) -> i16 {
        self.0
    }

    pub const fn message(&self) -> &'static str {
        self.1
    }

    /// A command error (-199..=-100): IEEE 488.2 6.1.6.1.3 skips the rest of the message after one.
    pub const fn is_command_error(&self) -> bool {
        self.0 >= -199 && self.0 <= -100
    }

    /// ESR bit of the error class (0 for 'No error' and device-specific positive codes).
    pub const fn esr_bit(&self) -> u8 {
        match self.0 {
            -199..=-100 => ESR_CME,
            -299..=-200 => ESR_EXE,
            -399..=-300 => ESR_DDE,
            -499..=-400 => ESR_QYE,
            _ => 0,
        }
    }
}

const CAPACITY: usize = 16;

/// FIFO of errors; when full, the newest entry is replaced by -350 (SCPI-99 21.8.1).
pub struct ErrorQueue {
    entries: [Error; CAPACITY],
    head: usize,
    len: usize,
}

impl ErrorQueue {
    pub const fn new() -> Self {
        ErrorQueue { entries: [Error::NONE; CAPACITY], head: 0, len: 0 }
    }

    pub fn push(&mut self, e: Error) {
        if self.len == CAPACITY {
            let newest = (self.head + CAPACITY - 1) % CAPACITY;
            self.entries[newest] = Error::QUEUE_OVERFLOW;
            return;
        }
        self.entries[(self.head + self.len) % CAPACITY] = e;
        self.len += 1;
    }

    /// Oldest error, or 'No error'.
    pub fn pop(&mut self) -> Error {
        if self.len == 0 {
            return Error::NONE;
        }
        let e = self.entries[self.head];
        self.head = (self.head + 1) % CAPACITY;
        self.len -= 1;
        e
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn clear(&mut self) {
        self.len = 0;
    }
}

impl Default for ErrorQueue {
    fn default() -> Self {
        Self::new()
    }
}

/// A failed response write inside a query handler; the engine reports the overflow itself.
impl From<core::fmt::Error> for Error {
    fn from(_: core::fmt::Error) -> Self {
        Error::QUERY
    }
}
