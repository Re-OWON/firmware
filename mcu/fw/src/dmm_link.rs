//! DMM chip link: USART1 at 9600 8N1 (PA2 TX, PA3 RX), receive by DMA0 channel 5 into a circular
//! ring; drives the six switch lines PB5 to PB8 / PD3 / PD6 and the FPGA register DMM_AUX ([0] DMM
//! power, [1] pattern line). Runs `dmm::Plan`s step by step without blocking (the main loop calls
//! `poll` every pass).
//! Ownership: USART1 and the receive channel of DMA0 (`dma::ReceiveChannel`) by value; GPIOB pins
//! 5-8 and GPIOD pins 3/6 only, through the lent `ports::PortB` / `ports::PortD` (single-nibble
//! read-modify-writes, levels by BOP/BC); PA2/PA3 through `gpio::PortA`. Pins stay untouched until
//! the first `open` (scope-only runs keep the boot state).

use crate::clock::APB1_HZ;
use crate::dma::ReceiveChannel;
use crate::gpio::{PinMode, PortA};
use crate::ports::{PortB, PortD, Rcu};
use core::cell::Cell;
use dmm::{Plan, Reader, Step};
use gd32f3::gd32f303 as pac;

const PIN_TX: u8 = 2;
const PIN_RX: u8 = 3;
// `open` drops the results of `PortA::configure` for these two.
const _: () = assert!(PortA::is_general(PIN_TX) && PortA::is_general(PIN_RX));
/// BAUD register = PCLK1 / baud (INTDIV.FRADIV in 1/16 steps, oversampling 16).
const BAUD_REG: u32 = (APB1_HZ + dmm::BAUD / 2) / dmm::BAUD;
/// Receive ring (9600 baud = ~1 byte/ms: 256 bytes = 256 ms between polls before an overrun of the
/// ring).
const RING: usize = 256;
// ISR-shared receive ring: the DMA writes it, the main loop reads it (`poll`).
static mut RX_RING: [u8; RING] = [0; RING];
/// No frame this long after the entry plan's TX_MODE = entry failed (own design). The DMM chip
/// sends DCV frames 5 s after the power-up, so the wait is 5 s past that.
pub const START_TIMEOUT_MS: u32 = 10000;
/// No frame this long after a frame = the chip fell silent: far beyond the gap that a change of
/// function or range leaves between two frames.
const SILENT_MS: u32 = 2000;
/// The receive ring holds the bytes of this time at the full line rate (10 bits a byte): a longer
/// gap between two polls can lose some.
const RING_FILL_MS: u32 = RING as u32 * 10_000 / dmm::BAUD;
/// Raw frames kept for `DMM?` (unit items: frame rate, bytes 1/4/5, OL bits).
#[cfg(feature = "debug-cmds")]
pub const RAW_KEEP: usize = 4;

/// What `DMM?` reports beyond the link state: counters and the last raw frames. Only the debug
/// console reads it.
#[cfg(feature = "debug-cmds")]
pub struct DmmDiag {
    pub frames: u32,
    pub bytes: u32,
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

/// The PAC singleton; in the host tests a block in RAM (`drivers::host`).
#[cfg(not(test))]
type Usart = pac::USART1;
#[cfg(test)]
type Usart = &'static pac::usart0::RegisterBlock;

/// The USART of the host tests: every byte written leaves at once, none arrives.
#[cfg(test)]
pub(crate) fn host_usart() -> Usart {
    const TRANSMIT_EMPTY: u32 = 1 << 7;
    let usart: Usart = drivers::host::block();
    drivers::host::set(&usart.stat0, TRANSMIT_EMPTY);
    usart
}

/// The frame the link waits for: what tells that the chip does not send.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FrameWait {
    /// None: the chip is off or not started yet, or its silence was reported.
    Idle,
    /// The first one since the entry plan sent TX_MODE at this ms (`START_TIMEOUT_MS`).
    First(u32),
    /// The next one: the chip has been silent this long, in ms without the time of the plans
    /// (`SILENT_MS`).
    Next(u32),
}

pub struct DmmLink {
    usart: Usart,
    receive: ReceiveChannel,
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
    frame_wait: FrameWait,
    /// ms of the last `poll`.
    polled_ms: u32,
    /// The newest frame since the last `take_newest` (the screen consumes the newest frame, not
    /// every frame).
    newest: [u8; dmm::PAYLOAD_MAX],
    /// Length of `newest` while the screen has not taken it.
    pending_len: Option<usize>,
    #[cfg(feature = "debug-cmds")]
    pub diag: DmmDiag,
    /// ms of the last `take_newest`.
    consumed_ms: u32,
    /// ORERR seen since the last `open`: every STAT0 read here (`tx`, `rx_overrun`) is the first
    /// step of the clear sequence, so the next DMA read of DATA clears the hardware flag.
    overrun: Cell<bool>,
}

impl DmmLink {
    /// No hardware access until `open`.
    pub fn new(usart: Usart, receive: ReceiveChannel) -> Self {
        DmmLink {
            usart,
            receive,
            open: false,
            plan: Plan::new(),
            step: 0,
            due: 0,
            power: false,
            aux1: false,
            reader: Reader::new(),
            rd: 0,
            frame_wait: FrameWait::Idle,
            polled_ms: 0,
            newest: [0; dmm::PAYLOAD_MAX],
            pending_len: None,
            #[cfg(feature = "debug-cmds")]
            diag: DmmDiag::new(),
            consumed_ms: 0,
            overrun: Cell::new(false),
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }
    pub fn power(&self) -> bool {
        self.power
    }
    /// USART1 ORERR: a received byte was lost because DMA ch5 did not read DATA within one byte
    /// time (observable). Sticky until the next open: a latch, because every STAT0 read here (`tx`,
    /// this one) is followed by a DMA read of DATA, which clears the hardware flag; `open` clears
    /// the latch before the ring starts.
    pub fn rx_overrun(&self) -> bool {
        let _ = self.seen_orerr();
        self.overrun.get()
    }

    /// STAT0 read: ORERR is latched; true = TBE (the transmitter is free).
    fn seen_orerr(&self) -> bool {
        let stat = self.usart.stat0.read();
        if stat.orerr().bit_is_set() {
            self.overrun.set(true);
        }
        stat.tbe().bit_is_set()
    }

    /// DMA0 ch5 (DMM RX) PRIO field as set in hardware, for the console `DMM` status line.
    pub fn rx_prio(&self) -> u8 {
        self.receive.priority()
    }

    /// A plan has steps left; the wait at its end does not count (`plan_waits`).
    pub fn busy(&self) -> bool {
        self.step < self.plan.steps().len()
    }

    /// A plan runs, or the wait at its end does (`due` is at most one step's wait ahead): the next
    /// key plan starts after it.
    pub fn plan_waits(&self, ms: u32) -> bool {
        self.busy() || (1..=u32::from(u16::MAX)).contains(&self.due.wrapping_sub(ms))
    }

    /// Switch lines as outputs (pattern 0 levels first), USART1 + DMA receive on, PA2 TX / PA3 RX.
    /// DMM power stays as is (the start plan switches it on).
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
            gpiob.set_mode(pin, PinMode::OutputPushPull2MHz);
        }
        for pin in [3, 6] {
            gpiod.set_mode(pin, PinMode::OutputPushPull2MHz);
        }
        rcu.enable_usart1();
        let u = &self.usart;
        u.ctl0.reset();
        // An overrun from the closed time (USART kept on, ring off): STAT0 then DATA read clears
        // ORERR.
        let _ = u.stat0.read().bits();
        let _ = u.data.read().bits();
        self.overrun.set(false);
        // SAFETY: BAUD_REG is the USART1 divider computed at compile time from APB1_HZ and the DMM
        // baud rate (it fits the register).
        u.baud.write(|w| unsafe { w.bits(BAUD_REG) });
        u.ctl2.write(|w| w.denr().set_bit());
        // SAFETY: RX_RING is a static of RING bytes that only this channel writes.
        unsafe {
            self.receive.start(&raw const u.data as u32, (&raw mut RX_RING).cast(), RING as u16);
        }
        self.rd = 0;
        self.reader = Reader::new();
        u.ctl0.write(|w| w.uen().set_bit().ten().set_bit().ren().set_bit());
        let _ = port_a.configure(PIN_RX, PinMode::InputFloating);
        let _ = port_a.configure(PIN_TX, PinMode::AlternatePushPull50MHz);
        self.open = true;
    }

    /// Link closed after the leave plan (`dmm::leave_plan`: chip off): the receive ring (DMA ch5)
    /// off, no more events. TX goes low: its idle high level would feed the unpowered chip through
    /// the input. The switch lines keep pattern V, the input path the leads may stay on.
    pub fn close(&mut self, port_a: &mut PortA) {
        if !self.open {
            return;
        }
        self.plan = Plan::new();
        self.step = 0;
        self.frame_wait = FrameWait::Idle;
        self.receive.stop();
        // PIN_TX is a general pin (the assert at its definition): both calls take it
        let _ = port_a.set_level(PIN_TX, false);
        let _ = port_a.configure(PIN_TX, PinMode::OutputPushPull2MHz);
        self.open = false;
    }

    /// Drops the running plan (a mode change replaces it).
    pub fn abort(&mut self) {
        self.plan = Plan::new();
        self.step = 0;
    }

    /// Starts `p` (false = a plan is still running; the caller drops or retries the request), also
    /// in the wait at the end of the plan before it: a leave or an entry does not keep to that one,
    /// a key plan is held back by the caller (`plan_waits`). A plan with TX_MODE arms the
    /// START_TIMEOUT_MS frame wait. With the chip just switched off the plan waits for the rest of
    /// the off time (`due` after the last step of the leave plan).
    pub fn run(&mut self, p: Plan, ms: u32) -> bool {
        if !self.open || self.busy() {
            return false;
        }
        self.plan = p;
        self.step = 0;
        let off_rest = self.due.wrapping_sub(ms);
        if self.power || off_rest > u32::from(dmm::POWER_OFF_MS) {
            self.due = ms;
        }
        if matches!(self.frame_wait, FrameWait::First(_)) {
            self.frame_wait = FrameWait::Idle;
        }
        true
    }

    fn set_power(&mut self, on: bool, fpga: &mut impl fpgamap::Bus) {
        self.power = on;
        if !on {
            self.frame_wait = FrameWait::Idle;
        }
        self.write_aux(fpga);
    }
    /// A reload configured the FPGA anew: its auxiliary row is 0 again (chip power off), the state
    /// here is written again. `restart` = the DMM is open and the chip lost its power: the power
    /// state is off here too, and the start plan runs again (it switches the power on, waits, and
    /// sends the mode byte as an entry does).
    pub fn image_loaded(&mut self, fpga: &mut impl fpgamap::Bus, restart: Option<Plan>, ms: u32) {
        match restart {
            Some(p) if self.open => {
                self.power = false;
                self.due = ms;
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
    /// The link as the DMM entry leaves it, without the register set-up of `open` (host tests of
    /// the reload).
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
        let bits = |pins: &[(u8, bool)]| {
            pins.iter().fold(0, |word, &(pin, high)| word | u16::from(high) << pin)
        };
        // one write per port: the switches of a port change together
        gpiob.write_pins(0x1E0, bits(&[(5, l.pb5), (6, l.pb6), (7, l.pb7), (8, l.pb8)]));
        gpiod.write_pins(0x48, bits(&[(3, l.pd3), (6, l.pd6)]));
        self.aux1 = l.aux_bit1;
        self.write_aux(fpga);
    }
    /// One byte to the chip; false while the transmitter is still busy (the step retries on the
    /// next poll).
    fn tx(&mut self, b: u8) -> bool {
        if !self.seen_orerr() {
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

    /// Forgets the frames seen so far (a new DMM entry, a reload) so the first new frame is taken
    /// at once: the pending one, the bytes of the ring up to now and a frame begun from them are
    /// dropped, and no next one is due.
    pub fn skip_frames(&mut self, ms: u32) {
        let (remaining, _) = self.receive.remaining_lapped();
        self.rd = (RING - remaining) % RING;
        self.reader = Reader::new();
        self.pending_len = None;
        self.frame_wait = FrameWait::Idle;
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

    /// Runs the due plan steps and reads the ring to its end; the newest frame waits for
    /// `take_newest`. True = the chip does not send (START_TIMEOUT_MS after the entry plan's
    /// TX_MODE, SILENT_MS after a frame): call again, until it is false.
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
        let passed = ms.wrapping_sub(self.polled_ms);
        let planned = self.plan_waits(self.polled_ms);
        self.polled_ms = ms;
        let steps = self.plan.steps().len();
        while self.step < steps && ms.wrapping_sub(self.due) as i32 >= 0 {
            match self.plan.steps()[self.step] {
                Step::Power(on) => self.set_power(on, fpga),
                Step::Pattern(n) => self.pattern(n, gpiob, gpiod, fpga),
                Step::Tx(b) => {
                    if !self.tx(b) {
                        break;
                    }
                    if b == dmm::TX_MODE {
                        self.frame_wait = FrameWait::First(ms);
                    }
                }
                Step::WaitMs(t) => self.due = ms.wrapping_add(u32::from(t)),
            }
            self.step += 1;
        }
        // the silence before what the ring holds: a frame in it starts the time again
        if let (FrameWait::Next(silent), false) = (&mut self.frame_wait, planned) {
            *silent = silent.saturating_add(passed);
        }
        let started_over = self.drain_ring(ms);
        if let (FrameWait::Next(silent), true) =
            (&mut self.frame_wait, started_over && passed >= RING_FILL_MS)
        {
            // the main loop was away and the ring may have been run over: the chip did send, also
            // when no whole frame is left of it
            *silent = 0;
        }
        let timeout = match self.frame_wait {
            FrameWait::Idle => false,
            FrameWait::First(since) => ms.wrapping_sub(since) >= START_TIMEOUT_MS,
            FrameWait::Next(silent) => silent >= SILENT_MS,
        };
        if timeout {
            self.frame_wait = FrameWait::Idle;
            // a frame from before the silence is no new reading
            self.pending_len = None;
        }
        timeout
    }

    /// Reads the ring to the DMA write index. A ring the DMA has run over (it started over and the
    /// write index is at or past the read index) holds only new bytes: the unread ones are gone,
    /// and a frame begun from them must not end in new ones, so the reader starts again. True = the
    /// DMA started over since the last call.
    fn drain_ring(&mut self, ms: u32) -> bool {
        let (remaining, lapped) = self.receive.remaining_lapped();
        // DMA write index = RING - remaining count.
        let wr = (RING - remaining) % RING;
        if lapped && wr >= self.rd {
            self.rd = wr;
            self.reader = Reader::new();
        }
        while self.rd != wr {
            // SAFETY: a byte the DMA has finished writing (index before the write index).
            let b =
                unsafe { core::ptr::addr_of!(RX_RING).cast::<u8>().add(self.rd).read_volatile() };
            self.rd = (self.rd + 1) % RING;
            #[cfg(feature = "debug-cmds")]
            {
                self.diag.bytes = self.diag.bytes.wrapping_add(1);
            }
            if let Some(p) = self.reader.push(b) {
                self.frame_wait = FrameWait::Next(0);
                self.keep_newest(p.bytes(), ms);
            }
        }
        lapped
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, MutexGuard};

    /// The tests that use the one static ring run one at a time.
    // host tests only: the lock of the ISR-shared RX_RING, one test at a time uses it
    static RING_USERS: Mutex<()> = Mutex::new(());

    fn ring_user() -> MutexGuard<'static, ()> {
        RING_USERS.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A bus that takes every write.
    struct NullBus;
    impl fpgamap::Bus for NullBus {
        fn write_raw(&mut self, _reg: u8, _value: u16) {}
        fn read_raw(&mut self, _reg: u8) -> u16 {
            0
        }
    }

    const ORERR: u32 = 1 << 3;
    const TBE: u32 = 1 << 7;

    /// The overrun flag stays seen when a byte is sent after the overrun (`tx` reads STAT0, the DMA
    /// read of DATA then clears ORERR in the hardware: the clear sequence).
    #[test]
    fn rx_overrun_stays_after_a_byte_was_sent() {
        let (_dma, receive) = crate::dma::Dma::host();
        let usart = host_usart();
        let mut link = DmmLink::new(usart, receive);
        assert!(!link.rx_overrun());
        drivers::host::set(&usart.stat0, TBE | ORERR);
        assert!(link.tx(0x55));
        // the DMA's DATA read completes the clear sequence of the hardware
        drivers::host::set(&usart.stat0, TBE);
        assert!(link.rx_overrun(), "sticky until the next open");
    }

    /// `run` is refused on a closed link and taken on an open idle one (the two `dmm::pass` callers
    /// drop the result for these reasons).
    #[test]
    fn run_is_taken_after_open_only() {
        let (_dma, receive) = crate::dma::Dma::host();
        let mut link = DmmLink::new(host_usart(), receive);
        assert!(!link.run(dmm::mode_plan(), 0), "closed link");
        link.host_open();
        link.abort();
        assert!(link.run(dmm::mode_plan(), 0), "open and idle");
        assert!(!link.run(dmm::mode_plan(), 0), "busy");
    }

    fn ring_bytes(at: usize, bytes: &[u8]) {
        for (i, b) in bytes.iter().enumerate() {
            // SAFETY: a test write into the static ring, the hardware's part (nothing else writes
            // it on the host).
            unsafe { (&raw mut RX_RING).cast::<u8>().add(at + i).write_volatile(*b) };
        }
    }

    /// A frame begun before the ring was run over does not end in the new bytes: the "\r\n" after
    /// the lap must not complete the "f " + 7 payload bytes read before it.
    #[test]
    fn a_lapped_ring_does_not_complete_the_stale_frame() {
        let _ring = ring_user();
        let (_dma, receive) = crate::dma::Dma::host();
        let mut link = DmmLink::new(host_usart(), receive);
        ring_bytes(0, b"f 1234567");
        link.receive.host_ring(RING - 9, false);
        link.drain_ring(10_000);
        assert_eq!(link.rd, 9);
        assert_eq!(link.take_newest(10_000), None);
        // the ring was run over: the write index is at 11, the bytes at 9 and 10 are new
        ring_bytes(9, b"\r\n");
        link.receive.host_ring(RING - 11, true);
        link.drain_ring(20_000);
        assert_eq!(link.rd, 11);
        assert_eq!(link.take_newest(20_000), None, "no frame from the stale partial one");
    }

    /// A start-over behind the read index is the normal wrap: a frame across the ring end is whole.
    #[test]
    fn a_wrap_behind_the_read_index_keeps_the_frame() {
        let _ring = ring_user();
        let (_dma, receive) = crate::dma::Dma::host();
        let mut link = DmmLink::new(host_usart(), receive);
        let frame = b"f 1234567\r\n";
        let at = RING - 4;
        ring_bytes(at, &frame[..4]);
        ring_bytes(0, &frame[4..]);
        link.rd = at;
        link.receive.host_ring(RING - (frame.len() - 4), true);
        link.drain_ring(10_000);
        assert!(link.take_newest(10_000).is_some());
    }

    /// After a reload no byte that arrived before it is given out: neither a whole frame still
    /// unread in the ring, nor the head of a frame whose tail comes after it.
    #[test]
    fn a_reload_drops_the_frames_that_came_before_it() {
        let _ring = ring_user();
        let frame = b"f 1234567\r\n";
        let (_dma, receive) = crate::dma::Dma::host();
        let mut link = DmmLink::new(host_usart(), receive);
        link.host_open();
        // a whole frame in the ring, not read yet
        ring_bytes(0, frame);
        link.receive.host_ring(RING - frame.len(), false);
        link.image_loaded(&mut NullBus, Some(dmm::mode_plan()), 10_000);
        link.drain_ring(10_000);
        assert_eq!(link.take_newest(20_000), None, "unread frame from before the reload");
        // the head of a frame read before the reload, its tail after it
        ring_bytes(11, b"f 123");
        link.receive.host_ring(RING - 16, false);
        link.drain_ring(21_000);
        link.image_loaded(&mut NullBus, Some(dmm::mode_plan()), 22_000);
        ring_bytes(16, b"4567\r\n");
        link.receive.host_ring(RING - 22, false);
        link.drain_ring(23_000);
        assert_eq!(link.take_newest(30_000), None, "frame begun before the reload");
        // a frame wholly after it is taken
        ring_bytes(22, frame);
        link.receive.host_ring(RING - 33, false);
        link.drain_ring(31_000);
        assert!(link.take_newest(40_000).is_some(), "a new frame");
    }

    /// The link with its session, driven as `pass::dmm` does, and the chip's end of the ring.
    struct Meter {
        link: DmmLink,
        session: dmm::Session,
        gpiob: PortB,
        gpiod: PortD,
        written: usize,
        _ring: MutexGuard<'static, ()>,
    }

    impl Meter {
        /// Entered at 0 ms, the start plan done, DC V 1.234 V on show.
        fn measuring() -> (Meter, u32) {
            let ring = ring_user();
            let (_dma, receive) = crate::dma::Dma::host();
            let mut m = Meter {
                link: DmmLink::new(host_usart(), receive),
                session: dmm::Session::new(),
                gpiob: PortB::new(drivers::host::block()),
                gpiod: PortD::new(drivers::host::block()),
                written: 0,
                _ring: ring,
            };
            m.link.host_open();
            m.link.receive.host_ring(RING, false);
            m.link.skip_frames(0);
            assert!(m.link.run(m.session.enter(), 0));
            let ms = m.passes(0, 1_000, true);
            assert!(m.shows_value());
            (m, ms)
        }

        /// The chip writes `n` frames.
        fn frames(&mut self, n: usize) {
            const FRAME: [u8; 11] = *b"f \x32\x04\xD2\x10\x01\x20\x00\r\n";
            let mut lapped = false;
            for b in FRAME.iter().cycle().take(n * FRAME.len()) {
                ring_bytes(self.written, &[*b]);
                self.written = (self.written + 1) % RING;
                lapped |= self.written == 0;
            }
            self.link.receive.host_ring(RING - self.written, lapped);
        }

        fn pass(&mut self, ms: u32) {
            if let Some(p) = self.session.next_plan(self.link.plan_waits(ms)) {
                assert!(self.link.run(p, ms));
            }
            while self.link.poll(ms, &self.gpiob, &self.gpiod, &mut NullBus) {
                self.session.chip_silent();
            }
            // the DMA's flag was cleared by the read
            self.link.receive.host_ring(RING - self.written, false);
            if let Some((bytes, n)) = self.link.take_newest(ms) {
                self.session.frame_in(&bytes[..n]);
            }
        }

        /// A pass every 10 ms for `time` ms, with a frame every 30 ms from a chip that `sends`; the
        /// ms at the end.
        fn passes(&mut self, from: u32, time: u32, sends: bool) -> u32 {
            for t in (10..=time).step_by(10) {
                if sends && t % 30 == 0 {
                    self.frames(1);
                }
                self.pass(from + t);
            }
            from + time
        }

        fn shows_value(&self) -> bool {
            self.session.shown().is_some()
        }
    }

    /// A chip that stops sending: its last value goes after SILENT_MS, not before, and the next
    /// frame brings a value back.
    #[test]
    fn a_chip_silent_for_two_seconds_shows_no_value_until_its_next_frame() {
        let (mut m, ms) = Meter::measuring();
        let ms = m.passes(ms, SILENT_MS - 100, false);
        assert!(m.shows_value(), "a gap between two frames");
        let ms = m.passes(ms, 200, false);
        assert!(!m.shows_value());
        assert_eq!(m.session.meter(), dmm::Meter::Failed);
        let ms = m.passes(ms, 5_000, false);
        assert!(!m.shows_value(), "no old frame comes back");
        m.passes(ms, 200, true);
        assert!(m.shows_value());
    }

    /// The waits of a plan the scope sends are no silence of the chip; the chip that stays silent
    /// after them is.
    #[test]
    fn a_running_plan_is_no_silence() {
        let (mut m, mut ms) = Meter::measuring();
        for _ in 0..4 {
            m.session.queue(dmm::auto_plan());
            ms = m.passes(ms, u32::from(dmm::AUTO_WAIT_MS), false);
        }
        let ms = m.passes(ms, 1_500, false);
        assert!(m.shows_value());
        m.passes(ms, 1_000, false);
        assert!(!m.shows_value());
    }

    /// The chip that lost its power in a reload, or was left and is entered again, is no silent
    /// one: the page says Starting, not a fault.
    #[test]
    fn a_chip_that_starts_again_is_not_silent() {
        let (mut m, ms) = Meter::measuring();
        m.link.image_loaded(&mut NullBus, m.session.restart_after_reload(), ms);
        let ms = m.passes(ms, 5_000, false);
        assert_eq!(m.session.meter(), dmm::Meter::Starting);
        let ms = m.passes(ms, 200, true);
        assert!(m.shows_value());
        m.link.abort();
        assert!(m.link.run(m.session.leave(), ms));
        let ms = m.passes(ms, 5_000, false);
        assert_eq!((m.session.link(), m.session.note()), (dmm::Link::Off, None));
        m.link.abort();
        m.link.skip_frames(ms);
        assert!(m.link.run(m.session.enter(), ms));
        m.passes(ms, 5_000, false);
        assert_eq!(m.session.meter(), dmm::Meter::Starting);
    }

    /// The main loop held up by a file write: what the chip sent meanwhile tells that it runs, also
    /// when the ring was run over and no whole frame is left. A chip that sent nothing is silent at
    /// the first pass, and a frame from before the silence brings no value back.
    #[test]
    fn a_held_up_main_loop_is_no_silence_of_the_chip() {
        const HELD_MS: u32 = 3_000;
        // 20 frames fit the ring; 94 run over it and end just past the read index: none is left
        for frames in [20, 94] {
            let (mut m, ms) = Meter::measuring();
            m.frames(frames);
            m.pass(ms + HELD_MS);
            assert_eq!(m.session.link(), dmm::Link::Running, "{frames} frames");
            m.passes(ms + HELD_MS, 500, true);
            assert!(m.shows_value());
        }
        let (mut m, ms) = Meter::measuring();
        for t in [100, 110] {
            m.frames(1);
            m.pass(ms + t);
        }
        assert!(m.link.pending_len.is_some(), "a frame the screen has not taken yet");
        m.pass(ms + 110 + HELD_MS);
        assert!(!m.shows_value());
    }
}
