//! `regs::Burst` on the take model: a FIFO burst is `buf.len()` pops of its FIFO row through `read_raw` (kind checked
//! and logged like register pops), then `during` runs (fw dma.rs Dma::read_while: the transfer fills `buf` while
//! `during` overlaps it, the end awaited; `during` does not run when the start fails).
use crate::{RegFile, Take};
use regs::{Bus, Burst, Fifo};

impl Burst for RegFile<Take> {
    type Error = ();
    fn read_while<R>(&mut self, fifo: Fifo, buf: &mut [u16], during: impl FnOnce() -> R) -> Result<R, ()> {
        let row = fifo.dma_source();
        self.rows.bursts += 1;
        if self.rows.fail_after.is_some_and(|n| self.rows.bursts > n) {
            return Err(());
        }
        for w in buf.iter_mut() {
            *w = self.read_raw(row);
        }
        self.rows.burst_pops += buf.len();
        Ok(during())
    }
}

/// A burst on the two-lane model (fpgamap spans::display_math tests): `buf.len()` pops of the FIFO row
/// through `read_raw` (counted in `Lanes::pops`), then `during`; never fails.
impl<F: FnMut(usize, usize) -> u16> Burst for RegFile<crate::Lanes<F>> {
    type Error = ();
    fn read_while<R>(&mut self, fifo: Fifo, buf: &mut [u16], during: impl FnOnce() -> R) -> Result<R, ()> {
        let row = fifo.dma_source();
        for w in buf.iter_mut() {
            *w = self.read_raw(row);
        }
        Ok(during())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A burst pops through the register file (logged FIFO reads); a failing start pops nothing and skips `during`.
    #[test]
    fn burst_pops_through_the_register_file() {
        let mut b = RegFile::with(Take::held([(0..8).collect(), (100..108).collect()], 0));
        b.strobe(regs::CMD_TAKE);
        let mut buf = [0u16; 3];
        assert_eq!(b.read_while(regs::FIFO_B, &mut buf, || 7), Ok(7));
        assert_eq!((buf, b.reads_of(regs::addr::FIFO_B), b.burst_pops, b.pops), ([100, 101, 102], 3, 3, 3));
        b.fail_after = Some(1);
        let mut ran = false;
        assert_eq!(b.read_while(regs::FIFO_A, &mut buf, || ran = true), Err(()));
        assert!(!ran && b.reads_of(regs::addr::FIFO_A) == 0 && b.bursts == 2);
    }
}
