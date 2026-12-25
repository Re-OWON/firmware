//! The CDC transmit queue (`TxQueue`) and the SCPI reply sink writing into it (`ScpiReply`): the
//! one queue the console replies and the SCPI responses of the CDC transport share.

/// CDC transmit queue (the static CDC_TX in `pass::state`, borrowed by UsbState.cdc_tx): replies
/// wait here until usbd-serial takes them, so a reply longer than its 128 B buffer (SCPI responses)
/// is not cut. Full = the reply is dropped whole (SCPI: the partial output is removed).
pub struct TxQueue {
    bytes: [u8; Self::CAP],
    len: usize,
    sent: usize,
    /// A console reply line did not fit and was dropped: the next one is led by the mark line
    /// (`console_cmd::reply_queue`).
    pub(crate) lost: bool,
}

impl TxQueue {
    /// Bytes the empty queue takes.
    pub const CAP: usize = 1024;

    pub const fn new() -> Self {
        TxQueue { bytes: [0; Self::CAP], len: 0, sent: 0, lost: false }
    }

    /// Bytes waiting (the mark for `truncate`; compaction in `push` keeps it valid).
    pub fn pending_len(&self) -> usize {
        self.len - self.sent
    }

    /// Bytes `push` takes now (`push` compacts the sent part away).
    pub fn room(&self) -> usize {
        self.bytes.len() - self.pending_len()
    }

    /// Drops the waiting bytes (a terminal opens: the replies of the one before are not its).
    pub fn clear(&mut self) {
        self.len = 0;
        self.sent = 0;
        self.lost = false;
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

impl Default for TxQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl TxQueue {
    /// The queue as the reply of one SCPI run (`scpi::ScpiSession` execute/resume), marked where
    /// the run starts.
    pub fn scpi_reply(&mut self) -> ScpiReply<'_> {
        let mark = self.pending_len();
        ScpiReply { queue: self, mark }
    }
}

/// One SCPI run's output into the CDC queue. Overflow: only what this run queued is removed (parts
/// of a suspended message sent during the wait stay on the wire), then the failed query's empty
/// line.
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

    fn written(&mut self) -> &mut [u8] {
        &mut self.queue.bytes[self.queue.sent..self.queue.len]
    }

    fn truncate(&mut self, len: usize) {
        self.queue.truncate(len);
    }
}

impl scpi::Reply for ScpiReply<'_> {
    fn overflowed(&mut self) {
        self.queue.truncate(self.mark);
        let _ = self.queue.push(b"\n"); // fails only if older unsent output fills the queue
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use scpi::{Output, Reply};

    #[test]
    fn tx_queue_compacts_truncates_and_refuses_overflow() {
        let mut q = TxQueue::new();
        q.push(&[1; 1000]).unwrap();
        assert!(q.push(&[2; 100]).is_err(), "no room, nothing sent yet");
        q.consumed(600);
        q.push(&[2; 100]).unwrap(); // compaction makes room
        assert_eq!(q.pending().len(), 500);
        let mark = q.pending_len();
        q.push(b"partial").unwrap();
        q.truncate(mark);
        assert_eq!(q.pending_len(), 500);
        q.consumed(500);
        assert_eq!(q.pending_len(), 0);
    }

    /// The CDC overflow rule of a SCPI run (scpi::Reply): what this run queued goes, older pending
    /// bytes and the bytes already taken by the serial port stay, the failed query's empty line
    /// ends the reply.
    #[test]
    fn tx_queue_scpi_reply_overflow_drops_only_this_run() {
        let mut q = TxQueue::new();
        q.push(b"sent-").unwrap();
        q.consumed(5);
        q.push(b"older").unwrap();
        let mut r = q.scpi_reply();
        r.write_bytes(b"this run").unwrap();
        assert!(r.write_bytes(&[0; 1024]).is_err());
        r.overflowed();
        assert_eq!(q.pending(), b"older\n");
    }

    /// A terminal that opens drops the replies the one before did not read.
    #[test]
    fn tx_queue_clear_drops_the_unread_replies() {
        let mut q = TxQueue::new();
        q.push(&[1; 900]).unwrap();
        q.consumed(100);
        q.lost = true;
        q.clear();
        assert!(
            !q.lost,
            "the mark of a reply dropped for the terminal before is not the next one's"
        );
        assert!(q.pending().is_empty());
        assert_eq!(q.room(), TxQueue::CAP);
        q.push(&[2; 1024]).unwrap();
    }
}
