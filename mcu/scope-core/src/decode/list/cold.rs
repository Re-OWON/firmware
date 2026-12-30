//! The way into the list for the decoders in the slow flash: `mcu/fw/memory.x` places each module
//! of this name there.
use super::{Entry, EntryList, Fault, Kind};

impl EntryList {
    /// `push` of `Entry::new` with the same arguments, as one function: for the decoders that
    /// `Decoder::feed_cold` runs, whose code in the slow flash lists an entry in many places.
    #[inline(never)]
    pub fn add(&mut self, kind: Kind, start: u32, end: u32, value: u32, fault: Fault) -> bool {
        self.push(Entry::new(kind, start, end, value, fault))
    }
}
