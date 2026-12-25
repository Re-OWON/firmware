//! The parts that run in every pass or take: `mcu/fw/memory.x` places each module of this name in
//! the fast flash.
use super::*;

impl Logger {
    /// One pass: a writer step only when it has work (file to create, stop to finish, or the
    /// flush policy: rows waiting and `FLUSH_MS` since the last flush / the buffer near full).
    /// Some(note, bytes) when the log ended.
    pub fn poll<D: Lend>(&mut self, drive: &mut D, ms: u32) -> Option<(FileResult, u32)> {
        if self.writer.idle() {
            return None;
        }
        let pending = self.writer.pending_len();
        let flush = pending > 0
            && (pending + self.row_max() > PENDING
                || ms.wrapping_sub(self.last_flush_ms) >= FLUSH_MS);
        if self.writer.in_state(State::Logging) && !flush {
            return None;
        }
        match self.writer.poll(drive, ms) {
            LogPass::End { note, written } => {
                let note =
                    if self.full && note == FileResult::Saved { FileResult::LogFull } else { note };
                self.full = false;
                return Some((note, written));
            }
            LogPass::Started { .. } | LogPass::Pending => {}
        }
        if self.writer.pending_len() == 0 {
            self.last_flush_ms = ms;
        }
        None
    }
}
