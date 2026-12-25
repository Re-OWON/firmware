//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

impl FileSave {
    /// One file step a pass (Open / Free / Write / Close / Remove; Idle and Source: Pending).
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn poll<D: Lend>(&mut self, drive: &mut D, ms: u32, src: &mut dyn Source) -> Pass {
        match self.step {
            Step::Idle | Step::Source => Pass::Pending,
            Step::Remove { file, note } => self.remove_step(drive, file, note),
            Step::Open => self.open_step(drive, ms, src),
            Step::Free { volume, entry, old } => self.free_step(drive, ms, volume, entry, old),
            Step::Write { volume, entry, cluster } => {
                self.write_step(drive, ms, volume, entry, cluster, src)
            }
            Step::Close { volume, entry, len } => self.close_step(drive, ms, volume, entry, len),
        }
    }
}
