//! `regs::Burst` on the take model: a FIFO burst is `buf.len()` pops of its FIFO row through
//! `read_raw` (kind checked and logged like register pops), then `during` runs. The firmware's
//! `Dma::read_while` (`mcu/fw/src/dma.rs`) behaves alike: the transfer fills `buf` while `during`
//! overlaps it, the end is awaited, and `during` does not run when the start fails.
use crate::{RegFile, Take};
use regs::{Burst, Bus, Fifo};

/// The pop loop of both models: `buf.len()` pops of the FIFO row through `read_raw`.
fn pop_all<B: Bus>(bus: &mut B, fifo: Fifo, buf: &mut [u16]) {
    let row = fifo.dma_source();
    for w in buf.iter_mut() {
        *w = bus.read_raw(row);
    }
}

impl Burst for RegFile<Take> {
    type Error = ();
    fn read_while<R>(
        &mut self,
        fifo: Fifo,
        buf: &mut [u16],
        during: impl FnOnce() -> R,
    ) -> Result<R, ()> {
        self.rows.bursts += 1;
        if self.rows.fail_after.is_some_and(|n| self.rows.bursts > n) {
            return Err(());
        }
        pop_all(self, fifo, buf);
        self.rows.burst_pops += buf.len();
        Ok(during())
    }
}

/// A burst on the word model (fpgamap spans::display_math tests): `buf.len()` pops of the FIFO row
/// through `read_raw` (counted in `Words::pops`), then `during`; never fails.
impl<F: FnMut(usize) -> u16> Burst for RegFile<crate::Words<F>> {
    type Error = ();
    fn read_while<R>(
        &mut self,
        fifo: Fifo,
        buf: &mut [u16],
        during: impl FnOnce() -> R,
    ) -> Result<R, ()> {
        pop_all(self, fifo, buf);
        Ok(during())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Fmt, Record};

    /// A burst pops through the register file (logged FIFO reads); a failing start pops nothing and
    /// skips `during`.
    #[test]
    fn burst_pops_through_the_register_file() {
        let a: Vec<i8> = (0..8).collect();
        let r = Record::new(Fmt::Dual, 1, 0, [&a, &a], Some((0, 0)));
        let mut b = RegFile::with(Take::held(vec![r], 0));
        b.set(regs::WIN_WORDS, 8);
        b.strobe(regs::CMD_TAKE);
        assert_eq!(b.read_row(regs::STATUS), regs::status::TAKE_READY);
        let mut buf = [0u16; 3];
        assert_eq!(b.read_while(regs::RECORD_FIFO, &mut buf, || 7), Ok(7));
        assert_eq!(
            (buf, b.reads_of(regs::addr::RECORD_FIFO), b.burst_pops, b.pops),
            ([0, 0x0101, 0x0202], 3, 3, 3)
        );
        b.fail_after = Some(1);
        let mut ran = false;
        assert_eq!(b.read_while(regs::RECORD_FIFO, &mut buf, || ran = true), Err(()));
        assert!(!ran && b.reads_of(regs::addr::RECORD_FIFO) == 3 && b.bursts == 2);
    }
}
