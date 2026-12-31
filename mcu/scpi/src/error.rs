//! SCPI error numbers (SCPI 1999 21.8) and the error queue.

use crate::{ESR_CME, ESR_DDE, ESR_EXE, ESR_QYE};

/// An error by its number; the text is looked up where a program reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Error(i16);

/// The errors of the engine and its handlers: name, number and text in one place.
macro_rules! errors {
    ($($name:ident = $code:literal $text:literal;)*) => {
        impl Error {
            $(pub const $name: Error = Error($code);)*

            /// The text `:SYSTem:ERRor?` answers with; 0 is the one number outside the table.
            pub const fn message(&self) -> &'static str {
                match self.0 {
                    $($code => $text,)*
                    _ => "No error",
                }
            }
        }
    };
}

errors! {
    SYNTAX = -102 "Syntax error";
    DATA_TYPE = -104 "Data type error";
    PARAMETER_NOT_ALLOWED = -108 "Parameter not allowed";
    MISSING_PARAMETER = -109 "Missing parameter";
    COMMAND_HEADER = -110 "Command header error";
    UNDEFINED_HEADER = -113 "Undefined header";
    NUMERIC_DATA = -120 "Numeric data error";
    INVALID_SUFFIX = -131 "Invalid suffix";
    SUFFIX_NOT_ALLOWED = -138 "Suffix not allowed";
    STRING_DATA = -150 "String data error";
    INVALID_BLOCK_DATA = -161 "Invalid block data";
    EXECUTION = -200 "Execution error";
    SETTINGS_CONFLICT = -221 "Settings conflict";
    DATA_OUT_OF_RANGE = -222 "Data out of range";
    TOO_MUCH_DATA = -223 "Too much data";
    ILLEGAL_PARAMETER_VALUE = -224 "Illegal parameter value";
    DATA_STALE = -230 "Data corrupt or stale";
    HARDWARE_MISSING = -241 "Hardware missing";
    MASS_STORAGE = -250 "Mass storage error";
    FILE_NAME_NOT_FOUND = -256 "File name not found";
    POWER_CYCLE_NEEDED = -300 "Device-specific error;FPGA image not loaded, switch off and on";
    RESTORE_IMAGE = -310 "System error;FPGA image restore, build";
    QUEUE_OVERFLOW = -350 "Queue overflow";
    INPUT_BUFFER_OVERRUN = -363 "Input buffer overrun";
    QUERY = -400 "Query error";
    QUERY_INTERRUPTED = -410 "Query INTERRUPTED";
    QUERY_UNTERMINATED = -420 "Query UNTERMINATED";
}

impl Error {
    pub const NONE: Error = Error(0);

    pub const fn code(&self) -> i16 {
        self.0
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

/// Why a query ended without its answer (`Item::query`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    Error(Error),
    /// The query needs data the fw produces over main-loop passes (a screen read-out waiting for
    /// READY) or room in the transport's buffer: the engine stops at this unit (`Run::Suspended`)
    /// and `Scpi::resume` runs the unit again.
    Suspended,
}

impl From<Error> for Stop {
    fn from(e: Error) -> Self {
        Stop::Error(e)
    }
}

const CAPACITY: usize = 16;

/// An error in the queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Queued {
    pub error: Error,
    /// The value the text ends with (four hex digits), for an error whose text names one.
    pub word: Option<u16>,
}

impl Queued {
    const NONE: Queued = Queued { error: Error::NONE, word: None };
}

/// FIFO of errors; when full, the newest entry is replaced by -350 (SCPI 1999 21.8.1).
pub struct ErrorQueue {
    entries: [Queued; CAPACITY],
    head: usize,
    len: usize,
}

impl ErrorQueue {
    pub const fn new() -> Self {
        ErrorQueue { entries: [Queued::NONE; CAPACITY], head: 0, len: 0 }
    }

    pub fn push(&mut self, e: Queued) {
        if self.len == CAPACITY {
            let newest = (self.head + CAPACITY - 1) % CAPACITY;
            self.entries[newest] = Queued { error: Error::QUEUE_OVERFLOW, word: None };
            return;
        }
        self.entries[(self.head + self.len) % CAPACITY] = e;
        self.len += 1;
    }

    /// Oldest error, or 'No error'.
    pub fn pop(&mut self) -> Queued {
        if self.len == 0 {
            return Queued::NONE;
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
