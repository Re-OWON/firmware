//! The terminal state of the CDC port (CMD-34): a terminal that opens starts clean.
use crate::Console;

impl Console {
    /// The terminal state of this pass (`open` = the host holds the CDC port with DTR set; a bus
    /// reset clears DTR). Returns true when a terminal opens: the half line a closed terminal
    /// left is dropped (the new terminal's first line is its own), and the caller drops the
    /// replies still queued.
    pub fn link(&mut self, open: bool) -> bool {
        let opened = open && !self.open;
        self.open = open;
        if opened {
            self.len = 0;
            self.overflow = false;
            self.message = None;
        }
        opened
    }
}
