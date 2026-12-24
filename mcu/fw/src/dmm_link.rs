//! DMM chip link: USART1 at 9600 8N1 (PA2 TX, PA3 RX), receive by DMA0 channel 5 into a circular
//! ring; drives the six switch lines PB5 to PB8 / PD3 / PD6 and the FPGA register DMM_AUX ([0] DMM
//! power, [1] pattern line). Runs `dmm::Plan`s step by step without blocking (the main loop calls
//! `poll` every pass).
//! Ownership: USART1 by value; DMA0 channel 5 registers only (dma.rs owns channel 0, the clock
//! enable is its `new`); GPIOB pins 5-8 and GPIOD pins 3/6 only, through the lent `ports::PortB` /
//! `ports::PortD` (single-nibble read-modify-writes, levels by BOP/BC); PA2/PA3 through
//! `gpio::PortA`. Pins stay untouched until the first `open` (scope-only runs keep the boot state).

use crate::clock::APB1_HZ;
use crate::gpio::{PinMode, PortA};
use crate::ports::{PortB, PortD, Rcu};
use dmm::{Event, Plan, Reader, Step};
use gd32f3::gd32f303 as pac;

const PIN_TX: u8 = 2;
const PIN_RX: u8 = 3;
/// BAUD register = PCLK1 / baud (INTDIV.FRADIV in 1/16 steps, oversampling 16).
const BAUD_REG: u32 = (APB1_HZ + dmm::BAUD / 2) / dmm::BAUD;
/// Receive ring (9600 baud = ~1 byte/ms: 256 bytes = 256 ms between polls before an overrun of the ring).
const RING: usize = 256;
/// DMA0 ch5 (DMM RX) CHxCTL PRIO = 0b10 (high), above ch0 (FPGA deep reads, PRIO 0 = low), so a deep read
/// with the DMM on cannot starve the receive ring (TODO).
const RX_PRIO: u8 = 0b10;
// ISR-shared receive ring: the DMA writes it, the main loop reads it (`poll`).
static mut RX_RING: [u8; RING] = [0; RING];
/// No frame this long after the entry plan's TX_MODE = entry failed (own design). Unit dmmnocc: DCV
/// frames 5 s after the power-up, so the wait is 5 s past that.
pub const START_TIMEOUT_MS: u32 = 10000;
/// Raw frames kept for `DMM?` (unit items: frame rate, bytes 1/4/5, OL bits).
#[cfg(feature = "debug-cmds")]
pub const RAW_KEEP: usize = 4;
/// Output push-pull 2 MHz (MD 0b10, CTL 0b00).
const NIBBLE_OUT_2MHZ: u32 = 0b0010;

/// What `DMM?` reports beyond the link state: counters and the last raw frames. Only the debug
/// console reads it.
#[cfg(feature = "debug-cmds")]
pub struct DmmDiag {
    pub frames: u32,
    pub bytes: u32,
    pub start_answers: u32,
    /// Bytes written to USART1 DATA, wrapping (console `DMM?` tx).
    pub tx_bytes: u8,
    pub raw: [[u8; dmm::PAYLOAD_MAX]; RAW_KEEP],
    pub raw_len: [u8; RAW_KEEP],
    pub raw_ms: [u32; RAW_KEEP],
}

#[cfg(feature = "debug-cmds")]
impl DmmDiag {
    const fn new() -> Self {
        DmmDiag {
            frames: 0,
            bytes: 0,
            start_answers: 0,
            tx_bytes: 0,
            raw: [[0; dmm::PAYLOAD_MAX]; RAW_KEEP],
            raw_len: [0; RAW_KEEP],
            raw_ms: [0; RAW_KEEP],
        }
    }

    fn keep_raw(&mut self, p: &[u8], ms: u32) {
        let i = (self.frames as usize) % RAW_KEEP;
        self.frames = self.frames.wrapping_add(1);
        let n = p.len().min(dmm::PAYLOAD_MAX);
        self.raw[i][..n].copy_from_slice(&p[..n]);
        self.raw_len[i] = n as u8;
        self.raw_ms[i] = ms;
    }
}

pub struct DmmLink {
    usart: pac::USART1,
    open: bool,
    plan: Plan,
    step: usize,
    /// ms when the next step may run.
    due: u32,
    power: bool,
    aux1: bool,
    reader: Reader,
    /// Next ring index to read.
    rd: usize,
    /// Entry plan sent TX_MODE at this ms and no frame yet.
    start_wait: Option<u32>,
    /// The newest frame since the last `take_newest` (the screen consumes the newest frame, not
    /// every frame).
    newest: [u8; dmm::PAYLOAD_MAX],
    /// Length of `newest` while the screen has not taken it.
    pending_len: Option<usize>,
    #[cfg(feature = "debug-cmds")]
    pub diag: DmmDiag,
    /// ms of the last `take_newest`.
    consumed_ms: u32,
}

fn dma() -> &'static pac::dma0::RegisterBlock {
    // SAFETY: channel 5 registers only (module doc); the DMA0 clock is on since dma::Dma::new.
    unsafe { &*pac::DMA0::ptr() }
}

impl DmmLink {
    /// Takes USART1; no hardware access until `open`.
    pub fn new(usart: pac::USART1) -> Self {
        DmmLink {
            usart,
            open: false,
            plan: Plan::new(),
            step: 0,
            due: 0,
            power: false,
            aux1: false,
            reader: Reader::new(),
            rd: 0,
            start_wait: None,
            newest: [0; dmm::PAYLOAD_MAX],
            pending_len: None,
            #[cfg(feature = "debug-cmds")]
            diag: DmmDiag::new(),
            consumed_ms: 0,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }
    pub fn power(&self) -> bool {
        self.power
    }
    /// USART1 ORERR: a received byte was lost because DMA ch5 did not read DATA within one byte time
    /// (observable). Sticky until the next open: never cleared here, because the clear sequence (STAT0 then DATA read)
    /// would take a byte from the DMA ring; `open` clears it before the ring starts.
    pub fn rx_overrun(&self) -> bool {
        self.usart.stat0.read().orerr().bit_is_set()
    }

    /// DMA0 ch5 (DMM RX) PRIO field as set in hardware, for the console `DMM` status line.
    pub fn rx_prio(&self) -> u8 {
        dma().ch5ctl.read().prio().bits()
    }

    /// A plan is still running.
    pub fn busy(&self) -> bool {
        self.step < self.plan.steps().len()
    }

    /// Switch lines as outputs (pattern 0 levels first), USART1 + DMA receive on, PA2 TX / PA3 RX. DMM power stays as is
    /// (the start plan cycles it).
    pub fn open(
        &mut self,
        rcu: &Rcu,
        port_a: &mut PortA,
        gpiob: &PortB,
        gpiod: &PortD,
        fpga: &mut impl fpgamap::Bus,
    ) {
        if self.open {
            return;
        }
        self.pattern(dmm::Pattern::V, gpiob, gpiod, fpga);
        for pin in [5, 6, 7, 8] {
            gpiob.set_pin_config(pin, NIBBLE_OUT_2MHZ);
        }
        for pin in [3, 6] {
            gpiod.set_pin_config(pin, NIBBLE_OUT_2MHZ);
        }
        rcu.enable_usart1();
        let u = &self.usart;
        u.ctl0.reset();
        // An overrun from the closed time (USART kept on, ring off): STAT0 then DATA read clears ORERR.
        let _ = u.stat0.read().bits();
        let _ = u.data.read().bits();
        // SAFETY: BAUD_REG is the USART1 divider computed at compile time from APB1_HZ and the DMM
        // baud rate (it fits the register).
        u.baud.write(|w| unsafe { w.bits(BAUD_REG) });
        u.ctl2.write(|w| w.denr().set_bit());
        // Receive ring: circular, memory increment, 8 bit both sides, peripheral = USART1 DATA.
        let d = dma();
        d.ch5ctl.reset();
        // SAFETY: `u.data` is the USART1 data register: its address is the peripheral address of
        // the receive channel.
        d.ch5paddr.write(|w| unsafe { w.bits(&raw const u.data as u32) });
        // SAFETY: the ring is written only by this DMA channel and read only here.
        d.ch5maddr.write(|w| unsafe { w.bits(core::ptr::addr_of!(RX_RING) as u32) });
        // SAFETY: RING (256) fits the 16-bit CNT field.
        d.ch5cnt.write(|w| unsafe { w.bits(RING as u32) });
        // SAFETY: RX_PRIO = 0b10 is a constant of this file and fits the 2-bit PRIO field; the
        // channel is enabled only on the next line.
        d.ch5ctl.write(|w| unsafe { w.cmen().set_bit().mnaga().set_bit().prio().bits(RX_PRIO) });
        d.ch5ctl.modify(|_, w| w.chen().set_bit());
        self.rd = 0;
        self.reader = Reader::new();
        u.ctl0.write(|w| w.uen().set_bit().ten().set_bit().ren().set_bit());
        let _ = port_a.configure(PIN_RX, PinMode::InputFloating);
        let _ = port_a.configure(PIN_TX, PinMode::AlternatePushPull50MHz);
        self.open = true;
    }

    /// Link closed after the stop plan: the receive ring (DMA ch5) off, no more events. The DMM
    /// power, the USART with the TX pin (idle high) and the switch lines (pattern 0) stay as the
    /// stop plan left them: the leave (`dmm::mode_plan`) keeps the chip powered outside DMM mode.
    /// Switching the power off here (TX floating, switch lines still driven) left the chip stuck on
    /// the next start (frames with count 0 and no AC/DC bit).
    pub fn close(&mut self) {
        if !self.open {
            return;
        }
        self.plan = Plan::new();
        self.step = 0;
        self.start_wait = None;
        dma().ch5ctl.reset();
        self.open = false;
    }

    /// Drops the running plan (a mode change replaces it).
    pub fn abort(&mut self) {
        self.plan = Plan::new();
        self.step = 0;
    }

    /// Starts `p` (false = a plan is still running; the caller drops or retries the request). A plan with TX_MODE arms the
    /// START_TIMEOUT_MS frame wait.
    pub fn run(&mut self, p: Plan, ms: u32) -> bool {
        if !self.open || self.busy() {
            return false;
        }
        self.plan = p;
        self.step = 0;
        self.due = ms;
        self.start_wait = None;
        true
    }

    fn set_power(&mut self, on: bool, fpga: &mut impl fpgamap::Bus) {
        self.power = on;
        self.write_aux(fpga);
    }
    /// A reload configured the FPGA anew: its auxiliary row is 0 again (chip power off), the state here is written again.
    /// `restart` = the DMM is open and the chip lost its power: the power state is off here too, and the start plan runs
    /// again (it switches the power on, waits, and sends the mode byte as an entry does).
    pub fn image_loaded(&mut self, fpga: &mut impl fpgamap::Bus, restart: Option<Plan>, ms: u32) {
        match restart {
            Some(p) if self.open => {
                self.power = false;
                self.abort();
                self.write_aux(fpga);
                self.skip_frames(ms);
                let _ = self.run(p, ms);
            }
            _ => self.write_aux(fpga),
        }
    }
    /// The plan being run or waiting for its steps (host tests of the reload).
    #[cfg(test)]
    pub(crate) fn running_plan(&self) -> Plan {
        if self.step < self.plan.steps().len() { self.plan } else { Plan::new() }
    }
    /// The link as the DMM entry leaves it, without the register set-up of `open` (host tests of the reload).
    #[cfg(test)]
    pub(crate) fn host_open(&mut self) {
        self.open = true;
    }
    fn write_aux(&self, fpga: &mut impl fpgamap::Bus) {
        fpgamap::fe::write_dmm_aux(fpga, self.power, self.aux1);
    }
    fn pattern(
        &mut self,
        n: dmm::Pattern,
        gpiob: &PortB,
        gpiod: &PortD,
        fpga: &mut impl fpgamap::Bus,
    ) {
        let l = dmm::lines(n);
        gpiob.set_level(7, l.pb7);
        gpiob.set_level(6, l.pb6);
        gpiod.set_level(6, l.pd6);
        gpiob.set_level(5, l.pb5);
        gpiob.set_level(8, l.pb8);
        gpiod.set_level(3, l.pd3);
        self.aux1 = l.aux_bit1;
        self.write_aux(fpga);
    }
    /// One byte to the chip; false while the transmitter is still busy (the step retries on the next poll).
    fn tx(&mut self, b: u8) -> bool {
        if self.usart.stat0.read().tbe().bit_is_clear() {
            return false;
        }
        // SAFETY: a byte widened to u32 fits the USART data register (9-bit DATA field).
        self.usart.data.write(|w| unsafe { w.bits(u32::from(b)) });
        #[cfg(feature = "debug-cmds")]
        {
            self.diag.tx_bytes = self.diag.tx_bytes.wrapping_add(1);
        }
        true
    }

    /// Forgets the frames seen so far (a new DMM entry) so the first new frame is taken at once.
    pub fn skip_frames(&mut self, ms: u32) {
        self.pending_len = None;
        self.consumed_ms = ms.wrapping_sub(u32::from(dmm::POLL_MS));
    }

    /// The newest frame payload received since the last call, at most once per `dmm::POLL_MS`;
    /// frames in between are dropped, the newest one is kept for the next due call.
    pub fn take_newest(&mut self, ms: u32) -> Option<([u8; dmm::PAYLOAD_MAX], usize)> {
        if ms.wrapping_sub(self.consumed_ms) < u32::from(dmm::POLL_MS) {
            return None;
        }
        let n = self.pending_len.take()?;
        self.consumed_ms = ms;
        Some((self.newest, n))
    }

    /// Console `DMMPWR`: DMM power line now; false = link closed.
    pub fn raw_power(&mut self, on: bool, fpga: &mut impl fpgamap::Bus) -> bool {
        self.open && {
            self.set_power(on, fpga);
            true
        }
    }

    /// Runs the due plan steps and reads the ring to its end; the newest frame waits for `take_newest`.
    /// True = START_TIMEOUT_MS passed without a frame: call again, until it is false.
    pub fn poll(
        &mut self,
        ms: u32,
        gpiob: &PortB,
        gpiod: &PortD,
        fpga: &mut impl fpgamap::Bus,
    ) -> bool {
        if !self.open {
            return false;
        }
        let steps = self.plan.steps().len();
        while self.step < steps && ms.wrapping_sub(self.due) as i32 >= 0 {
            match self.plan.steps()[self.step] {
                Step::Power(on) => self.set_power(on, fpga),
                Step::Pattern(n) => self.pattern(n, gpiob, gpiod, fpga),
                Step::Key(k) => {
                    if !self.tx(k as u8) {
                        break;
                    }
                }
                Step::Tx(b) => {
                    if !self.tx(b) {
                        break;
                    }
                    if b == dmm::TX_MODE {
                        self.start_wait = Some(ms);
                    }
                }
                Step::WaitMs(t) => self.due = ms.wrapping_add(u32::from(t)),
            }
            self.step += 1;
        }
        // DMA write index = RING - remaining count.
        let wr = (RING - (dma().ch5cnt.read().bits() as usize & 0xFFFF)) % RING;
        while self.rd != wr {
            // SAFETY: a byte the DMA has finished writing (index before the write index).
            let b =
                unsafe { core::ptr::addr_of!(RX_RING).cast::<u8>().add(self.rd).read_volatile() };
            self.rd = (self.rd + 1) % RING;
            #[cfg(feature = "debug-cmds")]
            {
                self.diag.bytes = self.diag.bytes.wrapping_add(1);
            }
            match self.reader.push(b) {
                // 0xBB / 0xEE answer only the 0xCC start, which no plan sends (dmm::mode_plan)
                Some(Event::Start(_)) => {
                    #[cfg(feature = "debug-cmds")]
                    {
                        self.diag.start_answers += 1;
                    }
                }
                Some(Event::Frame(p)) => {
                    self.start_wait = None;
                    self.keep_newest(p.bytes(), ms);
                }
                None => {}
            }
        }
        let timeout = self.start_wait.is_some_and(|t| ms.wrapping_sub(t) >= START_TIMEOUT_MS);
        if timeout {
            self.start_wait = None;
        }
        timeout
    }

    /// A frame arrived: it replaces the pending one; the debug record keeps the last `RAW_KEEP`.
    fn keep_newest(&mut self, p: &[u8], ms: u32) {
        let n = p.len().min(dmm::PAYLOAD_MAX);
        self.newest[..n].copy_from_slice(&p[..n]);
        self.pending_len = Some(n);
        #[cfg(feature = "debug-cmds")]
        self.diag.keep_raw(p, ms);
        #[cfg(not(feature = "debug-cmds"))]
        let _ = ms;
    }
}
