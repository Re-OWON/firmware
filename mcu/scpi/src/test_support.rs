//! Byte sink for host tests: `scpi`'s own tests and, through the `test-support` feature
//! (dev-dependencies only, never the firmware), the tests of the crates that run the engine (app).
extern crate std;
use crate::{Full, Output};
use std::vec::Vec;

/// `Output` into memory; `.0` = the bytes written, `.1` = the capacity (`Full` when a write would
/// pass it).
pub struct Sink(pub Vec<u8>, pub usize);

impl Sink {
    /// No capacity limit.
    pub fn new() -> Sink {
        Sink(Vec::new(), usize::MAX)
    }

    pub fn with_cap(cap: usize) -> Sink {
        Sink(Vec::new(), cap)
    }
}

impl Default for Sink {
    fn default() -> Sink {
        Sink::new()
    }
}

impl Output for Sink {
    fn write_bytes(&mut self, bytes: &[u8]) -> Result<(), Full> {
        if self.0.len() + bytes.len() > self.1 {
            return Err(Full);
        }
        self.0.extend_from_slice(bytes);
        Ok(())
    }

    fn room(&self) -> usize {
        self.1.saturating_sub(self.0.len())
    }

    fn written(&mut self) -> &mut [u8] {
        &mut self.0
    }

    fn truncate(&mut self, len: usize) {
        self.0.truncate(len);
    }
}
