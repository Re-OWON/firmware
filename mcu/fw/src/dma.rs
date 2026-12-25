//! DMA0, split at start into the two channels in use: `Dma` (channel 0) and `ReceiveChannel`
//! (channel 5, the DMM link's receive ring).
//!
//! `Dma` is channel 0 in memory-to-memory mode (no peripheral request line: the EXMC
//! FPGA bus has none), 16-bit both sides. Users: FPGA register bursts (one fixed EXMC register address <-> an incrementing RAM buffer): phase 3 frame/palette
//! pushes (write), deep-memory / sample reads (read). Polled, every wait bounded (a stuck transfer returns an error and the
//! channel is switched off). One transfer at a time; every transfer borrows its buffer until it has ended.
//! `push_while` / `read_while` = a transfer that runs while the CPU works (draws the next band, consumes the last piece).

use core::sync::atomic::{Ordering, compiler_fence};
use gd32f3::gd32f303 as pac;

use crate::fpga_bus::FpgaBus;

/// Largest transfer (CNT is 16 bit).
pub const MAX_HALFWORDS: usize = 0xFFFF;
/// Polling bound: 200 ms at least, the longest transfer takes 12.6 ms.
const WAIT_LOOPS: u32 = 3_000_000;
/// HCLK cycles of one poll in `wait`, at least.
const POLL_CYCLES: u64 = 8;
/// HCLK cycles of one halfword over the EXMC bus: a read, the slower direction, measured (192 ns).
const HALFWORD_CYCLES: u64 = 23;
const _: () = assert!(
    WAIT_LOOPS as u64 * POLL_CYCLES >= 10 * MAX_HALFWORDS as u64 * HALFWORD_CYCLES,
    "a poll bound below ten times the longest transfer"
);
/// CHxCTL PWIDTH / MWIDTH = 0b01: 16 bit.
const WIDTH_16: u8 = 0b01;
/// INTF bit 1: channel 0 has transferred all halfwords.
#[cfg(test)]
const FTFIF0: u32 = 1 << 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DmaError {
    /// Empty or longer than MAX_HALFWORDS.
    Length,
    /// The buffer does not start at a halfword.
    Alignment,
    /// Bus error flag (ERRIF0) set.
    Bus,
    /// No FTFIF0 within WAIT_LOOPS.
    Timeout,
}

/// The PAC singleton; in the host tests a block in RAM (`drivers::host`).
#[cfg(not(test))]
type Block = pac::DMA0;
#[cfg(test)]
type Block = &'static pac::dma0::RegisterBlock;

/// Channel 0.
pub struct Dma {
    dma: Block,
}

/// Channel 5, the one the USART1 receiver requests: bytes into a circular ring.
pub struct ReceiveChannel {
    // only `Dma::split` makes one
    #[cfg(not(test))]
    _split: (),
    #[cfg(test)]
    block: Block,
}

impl ReceiveChannel {
    /// CHxCTL PRIO = 0b10 (high), above channel 0 (PRIO 0 = low): a deep read with the DMM on
    /// cannot starve the receive ring.
    const PRIORITY: u8 = 0b10;

    #[cfg(test)]
    fn regs(&self) -> &pac::dma0::RegisterBlock {
        self.block
    }

    #[cfg(not(test))]
    fn regs(&self) -> &pac::dma0::RegisterBlock {
        // SAFETY: a fixed peripheral address, clock on since `Dma::split`. `Dma` holds the PAC
        // block; the methods here touch channel 5 registers only and those of `Dma` none of them.
        unsafe { &*pac::DMA0::ptr() }
    }

    /// Starts the endless transfer from the data register at `source` into the ring: circular,
    /// memory increment, 8 bit both sides.
    ///
    /// # Safety
    /// `ring` stays valid for writes of `len` bytes until `stop`, and nothing else writes it.
    pub unsafe fn start(&mut self, source: u32, ring: *mut u8, len: u16) {
        let d = self.regs();
        d.ch5ctl.reset();
        // SAFETY: any address is a valid register value; the channel is still off.
        d.ch5paddr.write(|w| unsafe { w.bits(source) });
        // SAFETY: the caller's ring (contract above).
        d.ch5maddr.write(|w| unsafe { w.bits(ring as u32) });
        // SAFETY: CNT is a 16-bit field.
        d.ch5cnt.write(|w| unsafe { w.bits(u32::from(len)) });
        d.intc.write(|w| w.ftfifc5().set_bit());
        // SAFETY: PRIORITY fits the 2-bit PRIO field; the channel is enabled only on the next line.
        d.ch5ctl
            .write(|w| unsafe { w.cmen().set_bit().mnaga().set_bit().prio().bits(Self::PRIORITY) });
        d.ch5ctl.modify(|_, w| w.chen().set_bit());
    }

    pub fn stop(&mut self) {
        self.regs().ch5ctl.reset();
    }

    /// Bytes until the ring starts over: the write index is its length minus this.
    pub fn remaining(&self) -> usize {
        self.regs().ch5cnt.read().bits() as usize & 0xFFFF
    }

    /// `remaining` and whether the ring started over since the last call (full-transfer flag of
    /// channel 5, cleared here). The flag is read first, the clear follows the count: a start-over
    /// in between stays in the count.
    pub fn remaining_lapped(&self) -> (usize, bool) {
        let d = self.regs();
        let lapped = d.intf.read().ftfif5().bit_is_set();
        let remaining = self.remaining();
        if lapped {
            d.intc.write(|w| w.ftfifc5().set_bit());
        }
        (remaining, lapped)
    }

    /// Host tests: the channel as the hardware leaves it, `remaining` bytes to the ring end and
    /// the start-over flag.
    #[cfg(test)]
    pub(crate) fn host_ring(&self, remaining: usize, lapped: bool) {
        let d = self.regs();
        drivers::host::set(&d.ch5cnt, remaining as u32);
        drivers::host::set(&d.intf, u32::from(lapped) << 21);
    }

    /// The PRIO field as set in hardware (console `DMM`).
    pub fn priority(&self) -> u8 {
        self.regs().ch5ctl.read().prio().bits()
    }
}

impl Dma {
    /// The two channels of DMA0, clock on.
    #[cfg(not(test))]
    pub fn split(dma: pac::DMA0, rcu: &pac::RCU) -> (Self, ReceiveChannel) {
        rcu.ahben.modify(|_, w| w.dma0en().set_bit());
        dma.ch0ctl.reset();
        (Dma { dma }, ReceiveChannel { _split: () })
    }

    /// The two channels of the host tests: registers in RAM; `host_transfer` plays the channel in
    /// `push_while` / `read_while`, any other transfer ends in `Timeout`.
    #[cfg(test)]
    pub(crate) fn host() -> (Self, ReceiveChannel) {
        let dma: Block = drivers::host::block();
        (Dma { dma }, ReceiveChannel { block: dma })
    }

    /// `buffer.len()` halfwords from FPGA register `reg` (fixed address) into `buffer` (incrementing); the bus is held for the transfer.
    #[cfg(feature = "debug-cmds")]
    pub fn read_register(
        &mut self,
        _bus: &mut crate::Fpga,
        reg: u8,
        buffer: &mut [u16],
    ) -> Result<(), DmaError> {
        // SAFETY: `FpgaBus::address(reg)` is the EXMC address of FPGA register `reg`, a device register that tolerates a read.
        unsafe { self.read_fixed16(FpgaBus::address(reg), buffer) }
    }

    /// `buffer` (incrementing) into FPGA register `reg`; the bus is held for the transfer.
    #[cfg(feature = "debug-cmds")]
    pub fn write_register(
        &mut self,
        _bus: &mut crate::Fpga,
        buffer: &[u16],
        reg: u8,
    ) -> Result<(), DmaError> {
        // SAFETY: `FpgaBus::address(reg)` is the EXMC address of FPGA register `reg`, a device register that takes 16-bit writes.
        unsafe { self.write_fixed16(buffer, FpgaBus::address(reg)) }
    }

    /// Raw form (RAM and reserved-address probes only, console `DMA` / `XE`): halfwords from the fixed address `register` into `buffer` (incrementing).
    ///
    /// # Safety
    /// `register` must be a 2-byte aligned address that the DMA may read `buffer.len()` times without a side effect the
    /// caller does not want (a RAM word, a device register, or an unmapped address whose bus error is the point); the
    /// destination `buffer` is a valid slice. The transfer has ended when this returns.
    pub unsafe fn read_fixed16(
        &mut self,
        register: *const u16,
        buffer: &mut [u16],
    ) -> Result<(), DmaError> {
        self.run(register as u32, buffer.as_mut_ptr() as u32, buffer.len(), false)
    }

    /// `buffer` (incrementing) into the fixed address `register`.
    ///
    /// # Safety
    /// `register` must be a 2-byte aligned address that may take `buffer.len()` 16-bit writes, the last value of
    /// `buffer` staying there: a RAM halfword that nothing else uses meanwhile, or a device register that accepts them.
    /// Any other address (live RAM, the stack, peripheral state) is overwritten by the transfer. The transfer has ended
    /// when this returns.
    #[cfg(feature = "debug-cmds")]
    pub unsafe fn write_fixed16(
        &mut self,
        buffer: &[u16],
        register: *mut u16,
    ) -> Result<(), DmaError> {
        self.run(register as u32, buffer.as_ptr() as u32, buffer.len(), true)
    }

    /// Sends `bytes` as little-endian halfwords (incrementing, 16-bit reads) to the overlay data
    /// register and runs
    /// `during` (which may poll `transfer_ended` and gets the bus the burst holds for its duration) while the DMA reads them, then waits for the end (bounded). `bytes` is
    /// borrowed until the transfer has ended, so `during` cannot write it.
    /// `during` does not run when the start fails (odd length / address, empty, a failed earlier transfer).
    /// The burst goes round the write gate of the bus (`fpgamap::image::Gated`): the one register it
    /// can write is a row the gate lets pass on any image.
    pub fn push_while<B: fpgamap::Bus, R>(
        &mut self,
        bus: &mut B,
        bytes: &[u8],
        during: impl FnOnce(&Dma, &mut B) -> R,
    ) -> Result<R, DmaError> {
        const REGISTER: u8 = fpgamap::glass::display::OVERLAY_DATA_ADDR;
        const { assert!(fpgamap::image::written_on_any_image(REGISTER)) };
        if !bytes.as_ptr().cast::<u16>().is_aligned() {
            return Err(DmaError::Alignment);
        }
        if bytes.len() % 2 != 0 {
            return Err(DmaError::Length);
        }
        self.start(
            FpgaBus::address(REGISTER) as u32,
            bytes.as_ptr() as u32,
            bytes.len() / 2,
            true,
        )?;
        #[cfg(test)]
        self.host_transfer(true, |i| {
            bus.write_raw(REGISTER, u16::from_le_bytes([bytes[2 * i], bytes[2 * i + 1]]));
        });
        let result = during(self, bus);
        self.wait()?;
        Ok(result)
    }

    /// Reads `buffer.len()` halfwords from the fixed address `register` (a FIFO: every read pops) into `buffer`
    /// (incrementing) and runs `during` while the DMA fills it, then waits for the end (bounded). `buffer` is borrowed
    /// until the transfer has ended, so `during` cannot read it.
    /// `during` does not run when the start fails.
    pub fn read_while<B: fpgamap::Bus, R>(
        &mut self,
        bus: &mut B,
        register: u8,
        buffer: &mut [u16],
        during: impl FnOnce(&Dma, &mut B) -> R,
    ) -> Result<R, DmaError> {
        self.start(
            FpgaBus::address(register) as u32,
            buffer.as_mut_ptr() as u32,
            buffer.len(),
            false,
        )?;
        #[cfg(test)]
        self.host_transfer(false, |i| buffer[i] = bus.read_raw(register));
        let result = during(self, bus);
        self.wait()?;
        Ok(result)
    }

    /// Bus error test (console XE): one halfword from a reserved address (0x3000_0000: no slave on the GD32F303 bus matrix;
    /// checked on the device: LOOP? 'last bus' after XE)
    /// into RAM = a real bus error (ERRIF0) through the normal wait path; nothing reaches the FPGA.
    #[cfg(any(test, feature = "debug-cmds"))]
    pub fn fault_probe(&mut self) -> Result<(), DmaError> {
        let mut sink = [0u16; 1];
        // SAFETY: 0x3000_0000 has no slave on the GD32F303 bus matrix, so the read reaches no memory and no register;
        // it ends in the bus error this probe tests; `sink` is a local halfword.
        unsafe { self.read_fixed16(0x3000_0000 as *const u16, &mut sink) }
    }

    /// The hardware's part of a started transfer: `halfword` once per CNT, then CNT 0 and FTFIF0.
    #[cfg(test)]
    fn host_transfer(&self, to_fixed: bool, halfword: impl FnMut(usize)) {
        let control = self.dma.ch0ctl.read();
        assert!(control.chen().bit_is_set() && control.dir().bit() == to_fixed);
        (0..self.dma.ch0cnt.read().bits() as usize).for_each(halfword);
        drivers::host::set(&self.dma.ch0cnt, 0);
        drivers::host::set(&self.dma.intf, FTFIF0);
    }

    /// The transfer started by `push_while` / `read_while` has ended (complete or bus error); only
    /// meaningful inside its `during`.
    pub fn transfer_ended(&self) -> bool {
        let f = self.dma.intf.read();
        f.ftfif0().bit_is_set() || f.errif0().bit_is_set()
    }

    /// PADDR = the fixed register (PNAGA 0), MADDR = the buffer (MNAGA 1); DIR 0 = PADDR -> MADDR, 1 = MADDR -> PADDR.
    fn run(&mut self, fixed: u32, memory: u32, len: usize, to_fixed: bool) -> Result<(), DmaError> {
        self.start(fixed, memory, len, to_fixed)?;
        self.wait()
    }

    fn start(
        &mut self,
        fixed: u32,
        memory: u32,
        len: usize,
        to_fixed: bool,
    ) -> Result<(), DmaError> {
        if len == 0 || len > MAX_HALFWORDS {
            return Err(DmaError::Length);
        }
        let d = &self.dma;
        d.ch0ctl.reset();
        d.intc.write(|w| w.gifc0().set_bit());
        #[cfg(test)] // the effect of GIFC0
        drivers::host::set(&d.intf, 0);
        // SAFETY: the raw peripheral address: `start` is private and its callers pass the EXMC
        // register address (`FpgaBus::address`).
        d.ch0paddr.write(|w| unsafe { w.bits(fixed) });
        // SAFETY: the raw memory address: `start` is private and its callers pass the address of a
        // slice they hold borrowed.
        d.ch0maddr.write(|w| unsafe { w.bits(memory) });
        // SAFETY: `len` is range-checked (1..=MAX_HALFWORDS, 16-bit CNT field) above.
        d.ch0cnt.write(|w| unsafe { w.bits(len as u32) });
        compiler_fence(Ordering::SeqCst);
        // SAFETY: the 16-bit widths, PNAGA 0, MNAGA 1 and M2M are constants of this file within
        // their fields; the channel was reset above.
        d.ch0ctl.write(|w| unsafe {
            w.m2m()
                .set_bit()
                .pwidth()
                .bits(WIDTH_16)
                .mwidth()
                .bits(WIDTH_16)
                .pnaga()
                .clear_bit()
                .mnaga()
                .set_bit()
        });
        d.ch0ctl.modify(|_, w| w.dir().bit(to_fixed).chen().set_bit());
        Ok(())
    }

    /// Poll the running transfer to its end (bounded), then switch the channel off.
    fn wait(&mut self) -> Result<(), DmaError> {
        let d = &self.dma;
        let mut result = Err(DmaError::Timeout);
        for _ in 0..WAIT_LOOPS {
            let f = d.intf.read();
            if f.errif0().bit_is_set() {
                result = Err(DmaError::Bus);
                break;
            }
            if f.ftfif0().bit_is_set() {
                result = Ok(());
                break;
            }
        }
        d.ch0ctl.reset();
        d.intc.write(|w| w.gifc0().set_bit());
        compiler_fence(Ordering::SeqCst);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fpga_model::{Answers, RegFile};
    use fpgamap::glass::display::OVERLAY_DATA_ADDR;
    use fpgamap::regs::RECORD_FIFO;

    #[test]
    fn a_push_writes_the_bytes_as_halfwords_before_it_returns() {
        let (mut dma, _) = Dma::host();
        let mut bus = RegFile::with(Answers::new(&[]));
        #[repr(align(2))]
        struct Band([u8; 4]);
        let band = Band([0x34, 0x12, 0x78, 0x56]);
        let ended = dma.push_while(&mut bus, &band.0, |d, _| d.transfer_ended());
        assert_eq!(ended, Ok(true));
        assert_eq!(bus.writes(), [(OVERLAY_DATA_ADDR, 0x1234), (OVERLAY_DATA_ADDR, 0x5678)]);
        assert!(!dma.dma.ch0ctl.read().chen().bit_is_set(), "the channel is off after the end");
    }

    #[test]
    fn a_read_pops_one_fifo_word_per_halfword() {
        let (mut dma, _) = Dma::host();
        let fifo = RECORD_FIFO.dma_source();
        let mut bus = RegFile::with(Answers::new(&[(fifo, 0xA5C3)]));
        let mut words = [0u16; 3];
        assert_eq!(dma.read_while(&mut bus, fifo, &mut words, |_, _| 7), Ok(7));
        assert_eq!((words, bus.reads_of(fifo)), ([0xA5C3; 3], 3));
    }

    /// The end flag of one transfer does not end the next: with no end it is a `Timeout`.
    #[test]
    fn a_transfer_without_an_end_is_a_timeout() {
        let (mut dma, _) = Dma::host();
        drivers::host::set(&dma.dma.intf, FTFIF0);
        assert_eq!(dma.fault_probe(), Err(DmaError::Timeout));
        assert!(!dma.dma.ch0ctl.read().chen().bit_is_set(), "the channel is off after the wait");
    }

    #[test]
    fn a_transfer_of_no_or_odd_bytes_or_from_an_odd_address_does_not_start() {
        let (mut dma, _) = Dma::host();
        let mut bus = RegFile::with(Answers::new(&[]));
        #[repr(align(2))]
        struct Band([u8; 4]);
        let Band(band) = &Band([0; 4]);
        for (bytes, error) in [
            (&band[..0], DmaError::Length),
            (&band[..1], DmaError::Length),
            (&band[1..3], DmaError::Alignment),
        ] {
            let pushed = dma.push_while(&mut bus, bytes, |_, _| ());
            assert_eq!(pushed, Err(error));
        }
        assert!(bus.log().is_empty());
    }
}
