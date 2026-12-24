//! Shadow driver glue of the fw: the step machine is fpgamap::shadow (host-tested, generic over
//! `Bus + Burst`); the fw lends it the 16 KB arena and the run buffers (`Mem`) and keeps the DMA FIFO burst (`FifoIo`) and the
//! console's direct record reads (`RTAKE?` / `RDUMP?`: console_cmd::record).

pub use fpgamap::shadow::{FftShadow, LatestFft, Outcome};
use core::mem::MaybeUninit;
use fpgamap::shadow::ShadowBufs;

/// The fw's Shadow: borrows the arena, the run buffers (`Mem`) and the read-out arbiter for the program (`new`, once at boot).
pub type Shadow = fpgamap::shadow::Shadow<'static>;
use fpgamap::take::ARENA_POINTS;
use fpgamap::{Burst, Bus};

use crate::dma::{Dma, DmaError};

/// The Shadow's memory (both in .bss, taken once by `pass::state::take_owners`): the O3/O4 arena (take::ARENA_BYTES =
/// 16 KB: FFT points, kept read-0 codes, a RAW record or the REF words, as `arena_owner` says) and the run buffers
/// (fpgamap::shadow::ShadowBufs: span frames, compare extents, measure states, FFT view trace), not yet written.
pub struct Mem {
    pub arena: &'static mut [[i16; 2]; ARENA_POINTS],
    pub bufs: &'static mut MaybeUninit<ShadowBufs>,
}

/// Writes the initial `ShadowBufs` into their slot (boot, once; its own frame: the value is built
/// in place, not on the caller's stack, stack-frame budget check).
#[inline(never)]
fn init_bufs(slot: &'static mut MaybeUninit<ShadowBufs>) -> &'static mut ShadowBufs {
    ShadowBufs::init(slot)
}

/// The Shadow on the fw's arena and run buffers (boot.rs, once).
pub fn new(mem: Mem, clock: crate::clock::Clock) -> Shadow {
    let Mem { arena, bufs } = mem;
    Shadow::new(arena, init_bufs(bufs), crate::readout::get(), clock.now_cycles_fn())
}

/// The shadow's FPGA access in the fw: register reads / writes on the FPGA bus and FIFO bursts by DMA
/// (Dma::read_while on the FIFO register's address, its `during` overlap kept).
pub struct FifoIo<'a, B: Bus> {
    pub fpga: &'a mut B,
    pub dma: &'a mut Dma,
}

impl<B: Bus> Bus for FifoIo<'_, B> {
    #[inline(always)]
    fn write_raw(&mut self, reg: u8, value: u16) {
        self.fpga.write_raw(reg, value)
    }
    #[inline(always)]
    fn read_raw(&mut self, reg: u8) -> u16 {
        self.fpga.read_raw(reg)
    }
}

impl<B: Bus> Burst for FifoIo<'_, B> {
    type Error = DmaError;
    #[inline(always)]
    #[cfg_attr(target_os = "none", optimize(speed))] // hot per-sample path, instantiated in fw (fw crate at "z")
    fn read_while<R>(&mut self, fifo: fpgamap::regs::Fifo, buf: &mut [u16], during: impl FnOnce() -> R) -> Result<R, DmaError> {
        self.dma.read_while(self.fpga, fifo.dma_source(), buf, |_, _| during())
    }
}
