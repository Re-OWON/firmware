//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

impl Key {
    /// The event list's key of the written samples `written` = [lo, hi) of a record of `depth`
    /// samples (setup::Partial::samples: a cut deep record or a roll record holds stale data
    /// outside it, which would decode to garbage). `unwritten` saturates: a 64K record with nothing
    /// written reads one sample, which lists nothing.
    #[inline(never)]
    pub fn listing_part(self, depth: Depth, written: (u32, u32)) -> Key {
        if self.live() {
            return self;
        }
        let n = depth.samples();
        let hi = written.1.min(n);
        let lo = written.0.min(hi);
        // lo = 65536 (the end of a 64K record: nothing to read) is held as 65535 with 1 unwritten
        let first = lo.min(u32::from(u16::MAX));
        let unwritten = (n - hi).max(lo - first).min(u32::from(u16::MAX)) as u16;
        Key { reads: Reads::Record { depth, first: first as u16, unwritten }, ..self }
    }
}
