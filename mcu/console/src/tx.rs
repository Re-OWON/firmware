//! The CDC transmit queue (`TxQueue`) and the SCPI reply sink writing into it (`ScpiReply`). Kept in this crate on purpose: scpi
//! and usbtmc have no dependency on this crate and no second queue to share it with; only the fw uses it.

/// CDC transmit queue (the static CDC_TX in fw main.rs, borrowed by UsbState.cdc_tx): replies wait here until usbd-serial takes them, so a reply longer than its
/// 128 B buffer (SCPI responses) is not cut. Full = the reply is dropped whole (SCPI: the partial output is removed).
pub struct TxQueue {
    bytes: [u8; 1024],
    len: usize,
    sent: usize,
}

impl TxQueue {
    pub const fn new() -> Self {
        TxQueue { bytes: [0; 1024], len: 0, sent: 0 }
    }

    /// Bytes waiting (the mark for `truncate`; compaction in `push` keeps it valid).
    pub fn pending_len(&self) -> usize {
        self.len - self.sent
    }

    /// Bytes `push` takes now (`push` compacts the sent part away).
    pub fn room(&self) -> usize {
        self.bytes.len() - self.pending_len()
    }

    /// Back to `pending` waiting bytes: removes a failed SCPI response queued after the mark.
    pub fn truncate(&mut self, pending: usize) {
        self.len = self.sent + pending.min(self.len - self.sent);
    }

    pub fn push(&mut self, bytes: &[u8]) -> Result<(), scpi::Full> {
        if self.len + bytes.len() > self.bytes.len() && self.sent > 0 {
            self.bytes.copy_within(self.sent..self.len, 0);
            self.len -= self.sent;
            self.sent = 0;
        }
        let end = self.len + bytes.len();
        if end > self.bytes.len() {
            return Err(scpi::Full);
        }
        self.bytes[self.len..end].copy_from_slice(bytes);
        self.len = end;
        Ok(())
    }

    pub fn pending(&self) -> &[u8] {
        &self.bytes[self.sent..self.len]
    }

    /// `n` bytes of `pending()` went to the serial port.
    pub fn consumed(&mut self, n: usize) {
        self.sent = (self.sent + n).min(self.len);
        if self.sent == self.len {
            self.len = 0;
            self.sent = 0;
        }
    }
}

impl TxQueue {
    /// The queue as the reply of one SCPI run (`scpi::ScpiSession` execute/resume), marked where the run starts.
    pub fn scpi_reply(&mut self) -> ScpiReply<'_> {
        let mark = self.pending_len();
        ScpiReply { queue: self, mark }
    }
}

/// One SCPI run's output into the CDC queue. Overflow: only what this run queued is removed (NB2: parts of a
/// suspended message sent during the wait stay on the wire), then the failed query's empty line.
pub struct ScpiReply<'q> {
    queue: &'q mut TxQueue,
    mark: usize,
}

impl scpi::Output for ScpiReply<'_> {
    fn write_bytes(&mut self, bytes: &[u8]) -> Result<(), scpi::Full> {
        self.queue.push(bytes)
    }

    fn room(&self) -> usize {
        self.queue.room()
    }
}

impl scpi::Reply for ScpiReply<'_> {
    fn overflowed(&mut self) {
        self.queue.truncate(self.mark);
        let _ = self.queue.push(b"\n"); // fails only if older unsent output fills the queue
    }
}
