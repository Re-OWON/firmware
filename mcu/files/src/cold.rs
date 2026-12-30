//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

impl FileSave {
    /// One file step a pass (Open / Free / Write / Close / Remove; Idle and Source: Pending).
    pub fn poll<D: Lend>(&mut self, drive: &mut D, ms: u32, src: &mut dyn Source) -> Pass {
        match self.step {
            Step::Idle | Step::Source => Pass::Pending,
            Step::Open => self.open_step(drive, ms, src),
            Step::File { file, next } => match next {
                Next::Free { old } => self.free_step(drive, ms, file, old),
                Next::Write { cluster } => self.write_step(drive, ms, file, cluster, src),
                Next::Close { len } => self.close_step(drive, ms, file, len),
                Next::Remove { old, note } => self.remove_step(drive, file, old, note),
            },
        }
    }
}
