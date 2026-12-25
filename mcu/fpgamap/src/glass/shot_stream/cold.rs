//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

impl Encoder {
    /// Hand the collected bytes to `sink`; false = the sink gave up.
    pub fn flush(&mut self, sink: &mut dyn FnMut(&[u8]) -> bool) -> bool {
        let n = core::mem::take(&mut self.len);
        n == 0 || sink(&self.buf[..n])
    }

    /// `b` = CHUNK bytes at most.
    pub(super) fn put(&mut self, b: &[u8], sink: &mut dyn FnMut(&[u8]) -> bool) -> bool {
        if self.len + b.len() > CHUNK && !self.flush(sink) {
            return false;
        }
        self.buf[self.len..self.len + b.len()].copy_from_slice(b);
        self.len += b.len();
        true
    }

    /// The pending run as one pair.
    pub(super) fn pair(&mut self, sink: &mut dyn FnMut(&[u8]) -> bool) -> bool {
        let v = u32::from(self.colour) << 8 | u32::from(self.run);
        let mut d = [0u8; PAIR];
        for (k, o) in d.iter_mut().enumerate() {
            let nibble = v >> (4 * (PAIR - 1 - k)) & 15;
            self.sum = self.sum.wrapping_add(nibble);
            *o = HEX[nibble as usize];
        }
        self.run = 0;
        self.put(&d, sink)
    }
}
