//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

impl FileName {
    /// The name as the drive, the notes and the SAVE line have it, written into `out`.
    #[inline(never)] // one copy for the readers of a name
    pub fn text(self, out: &mut [u8; 12]) -> &str {
        // the 0 stands for the number
        let (text, number) = match self {
            FileName::Wave(n) => ("WAVE0.CSV", n),
            FileName::Image(n) => ("IMAGE0.BMP", n),
            FileName::Log(n) => ("LOG0.CSV", n),
            FileName::Arb(n) => ("ARB0.CSV", n),
            FileName::Fft => ("FFT.CSV", 0),
            FileName::Bode => ("BODE.CSV", 0),
            FileName::Decode => ("DECODE.CSV", 0),
        };
        for (to, c) in out.iter_mut().zip(text.bytes()) {
            *to = if c == b'0' { b'1' + number.min(7) } else { c };
        }
        core::str::from_utf8(&out[..text.len()]).unwrap_or("")
    }
}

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
