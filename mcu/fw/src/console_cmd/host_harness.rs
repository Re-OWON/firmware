//! Host test harness of the fw (`cargo test` builds this crate for the host): the fw's own `boot`
//! and `main_pass` (main.rs) run on the host over doubles: fpga-model `RegFile` as the FPGA bus,
//! the SPI0 drive as a RAM image, the DWT counter and the watchdog, the power key, the USB classes
//! on the USBD register model with a PC attached, and the GPIO ports, RCU, keypad, DMM link USART
//! and DMA0 on register blocks in RAM. A harness pass is one `main_pass` at the next fw time step;
//! console lines go in and reply lines come out (`Harness::line`). A line of a domain whose handler
//! reaches a driver without host double panics before it runs. The test `fwhost_stdio` (ignored) is
//! the harness as a stdin / stdout console (`--host`). See `mcu/fw/README.md`.
use crate::pass::state::{Buffers, Owners, Pending, UsbBufs};
use crate::usbd_model::Handshake;
use crate::{
    Hw, State, adc, clock, config_flash, dma, dmm_link, drive_flash, gpio, keypad, ports,
    power_key, take_run, uptime, usb,
};
use console::{Action, DeviceCmd, FlashCmd, KeyCmd, ScreenCmd, SelfcalCmd};
use core::mem::MaybeUninit;
use fpga_model::adc_link::{Adc, LinkModel};
use fpga_model::{Answers, RegFile};
use scope_core::gen::{Arb, Shape};
use scope_core::gen_settings::GenSettings;
use std::{boxed::Box, format, string::String, vec::Vec};
use usb_device::device::UsbDeviceState;

/// fw time of one harness pass (the unit's loop runs a pass in a few ms; a reply comes after many).
pub(crate) const PASS_MS: u32 = 10;
/// The drive's bulk endpoint, IN and OUT (allocation order of pass/boot.rs `init_usb`).
const DRIVE_ENDPOINT: usize = 5;
/// Harness passes after each console line (the unit script's next line comes >= 100 ms later).
pub(crate) const PASSES_PER_LINE: u32 = 20;
/// Passes a console line may wait for its bytes to be read (a suspended CDC SCPI line holds the
/// feed).
const FEED_PASSES_MAX: u32 = 1000;

/// The FPGA double of the harness (main.rs `Fpga` in the host test): fpga-model's register file
/// (map rows checked) and the reload trigger (the 0 after a key, fpgamap image.rs `reload`): 0x49
/// reads 0 for `LOAD_READS` reads, then the fresh image answers, with 0x4A = 0. The register file
/// keeps the values written before; `loads` counts the reloads.
/// With a `Capture` its take rows answer from a running capture. With an `AdcLink` it is the FPGA
/// of the link board of the build. With a co-simulation model (feature `cosim`) the design answers
/// every row but those of the pad layer, which it has not.
pub(crate) struct HostFpga(
    pub(crate) RegFile<Answers>,
    pub(crate) Load,
    pub(crate) Option<super::capture_list::Capture>,
    pub(crate) Option<AdcLink>,
    #[cfg(feature = "cosim")] pub(crate) Option<fpga_cosim::Model>,
);

/// The rows the chip's pad layer answers, outside the simulated design
/// (`docs/developer/43-top.md`).
#[cfg(feature = "cosim")]
const PAD_ROWS: [u8; 3] = [
    fpgamap::regs::FPGA_READY.addr(),
    fpgamap::regs::PLL_LOCK_LOST.addr(),
    fpgamap::regs::IMAGE_ID.addr(),
];

/// The rows of a link board: the link to its ADC. The phase stepper of the default board is
/// not there: `RegFile` panics on an access to its rows.
pub(crate) struct AdcLink {
    pub(crate) model: LinkModel,
    /// `clock::host::peek` up to which `model.now_ms` counts.
    seen_cycles: u32,
}

impl AdcLink {
    pub(crate) fn new(adc: Adc) -> AdcLink {
        use fpgamap::regs::{board::HDS2202_LS, image_kind::BOARD_CODE};
        let clock_chip = BOARD_CODE == HDS2202_LS;
        let model = if clock_chip { LinkModel::with_clock_chip(adc) } else { LinkModel::new(adc) };
        AdcLink { model, seen_cycles: clock::host::peek() }
    }

    /// The model at the fw time of this access.
    fn now(&mut self) -> &mut LinkModel {
        let ms = clock::host::peek().wrapping_sub(self.seen_cycles) / clock::CYCLES_PER_MS;
        self.seen_cycles = self.seen_cycles.wrapping_add(ms * clock::CYCLES_PER_MS);
        self.model.now_ms += ms;
        &mut self.model
    }

    /// The model if it has the row `reg`.
    fn row(&mut self, reg: u8) -> Option<&mut LinkModel> {
        LinkModel::has_row(reg).then(|| self.now())
    }
}

#[derive(Default)]
pub(crate) struct Load {
    key: bool,
    reads_left: u32,
    pub(crate) loads: u32,
}

const LOAD_READS: u32 = 5;

impl fpgamap::Bus for HostFpga {
    fn write_raw(&mut self, reg: u8, value: u16) {
        #[cfg(feature = "cosim")]
        if let Some(model) = self.4.as_mut().filter(|_| !PAD_ROWS.contains(&reg)) {
            return model.write_raw(reg, value);
        }
        use fpgamap::regs::{FPGA_READY, IMAGE_ID, RELOAD_KEY, RELOAD_KEY_B};
        if let Some(link) = self.3.as_mut().and_then(|link| link.row(reg)) {
            return link.write_raw(reg, value);
        }
        if reg == IMAGE_ID.addr() {
            if value == 0 && self.1.key {
                self.1.reads_left = LOAD_READS;
                self.1.loads += 1;
                self.0.rows.answer(FPGA_READY.addr(), 0);
                if let Some(link) = &mut self.3 {
                    link.now().load_image();
                }
            }
            self.1.key = value == RELOAD_KEY || value == RELOAD_KEY_B;
        }
        if let Some(capture) = &mut self.2 {
            capture.pass_time(&self.0);
        }
        self.0.write_raw(reg, value);
        if let Some(capture) = &mut self.2 {
            capture.write(reg, value, &self.0);
        }
    }
    fn read_raw(&mut self, reg: u8) -> u16 {
        #[cfg(feature = "cosim")]
        if let Some(model) = self.4.as_mut().filter(|_| !PAD_ROWS.contains(&reg)) {
            return model.read_raw(reg);
        }
        use fpgamap::regs::{FPGA_READY, PLL_LOCK_LOST};
        if let Some(link) = self.3.as_mut().and_then(|link| link.row(reg)) {
            return link.read_raw(reg);
        }
        if let Some(capture) = &mut self.2 {
            capture.pass_time(&self.0);
            if let Some(v) = capture.read(reg, &self.0) {
                self.0.rows.answer(reg, v);
            }
        }
        let value = self.0.read_raw(reg);
        if reg == FPGA_READY.addr() && self.1.reads_left > 0 {
            self.1.reads_left -= 1;
            if self.1.reads_left == 0 {
                self.0.rows.answer(FPGA_READY.addr(), 1);
                self.0.rows.answer(PLL_LOCK_LOST.addr(), 0);
            }
        }
        value
    }
}

impl HostFpga {
    /// fpga_bus.rs `FpgaBus::write_timing` (the EXMC timing registers), which the host does not
    /// have: `FPGA?` copies them into its reply and nothing depends on them.
    pub(crate) fn write_timing(&self) -> (u32, u32) {
        (0, 0)
    }
}

fn leak<T>(v: T) -> &'static mut T {
    Box::leak(Box::new(v))
}

fn slot<T>() -> &'static mut MaybeUninit<T> {
    Box::leak(Box::new(MaybeUninit::uninit()))
}

/// Every pixel the glass read-back gives (RGB565).
pub(crate) const GLASS_COLOR: u16 = 0x1234;

/// The FPGA of the harness: a ready v3 image of this fw's map of kind product (fpgamap image.rs
/// `Loaded::read`); its glass read-back gives a picture of `GLASS_COLOR`; every other read answers
/// 0 (fpga-model `()`: no record, no status bit). In a build for the board hds2102_ls it has the
/// link to a good ADC.
pub(crate) fn fpga() -> crate::Fpga {
    fpga_of(fpgamap::regs::MAP_REV_V3)
}

/// `fpga` with an image of the register map `map_rev`.
fn fpga_of(map_rev: u16) -> crate::Fpga {
    use fpgamap::regs::{
        BUILD, FPGA_READY, IMAGE_ID, IMAGE_ID_V3, IMAGE_KIND, MAP_REV, SHOT_READY,
    };
    crate::Fpga::new(HostFpga(
        RegFile::with(Answers::new(&[
            (FPGA_READY.addr(), 1),
            (IMAGE_ID.addr(), IMAGE_ID_V3),
            (MAP_REV.addr(), map_rev),
            (BUILD.addr(), 0x1221),
            (IMAGE_KIND.addr(), fpgamap::regs::image_kind::PRODUCT_WORD),
            (SHOT_READY.addr(), 1),
            (fpgamap::regs::addr::SHOT_FIFO, GLASS_COLOR),
        ])),
        Load::default(),
        None,
        (fpgamap::regs::image_kind::BOARD_CODE != 0).then(|| AdcLink::new(Adc::Good)),
        #[cfg(feature = "cosim")]
        None,
    ))
}

/// main.rs `Hw` on the host doubles (main's driver bring-up has no host form: it is the register
/// set-up).
fn host_hw(clock: clock::Clock, map_rev: u16) -> Hw {
    // SAFETY: host build: the PAC handles are zero-sized tokens; only SPI1 is taken, and
    // `Spi1Flash::host` writes no register.
    let dp = unsafe { gd32f3::gd32f303::Peripherals::steal() };
    let (dma, receive) = dma::Dma::host();
    let port = || drivers::host::block();
    let (gpioc, gpioe) = (ports::PortC::new(port()), ports::PortE::new(port()));
    let gpiob = ports::PortB::new(port());
    Hw {
        port_a: gpio::host_port_a(),
        power_key: power_key::PowerKey::new(),
        fpga: fpga_of(map_rev),
        dmm: dmm_link::DmmLink::new(dmm_link::host_usart(), receive),
        battery: Err(adc::AdcError::Conversion),
        uptime: uptime::Uptime::new(clock.now_cycles()),
        dma,
        keys: keypad::Keypad::host(&gpioc, &gpioe, clock.now_cycles()),
        flash: Ok(drive_flash::host::flash(clock)),
        spi1: {
            // programmed cells: `S1CRC?` reads them
            drivers::nor_host::HostSpi::Configuration
                .load(vec![0; fpgamap::image::SLOT_B_END as usize]);
            config_flash::Spi1Flash::host(dp.SPI1, clock)
        },
        loaded_image: crate::loaded_image::LoadedImage::new(),
        reset_flags: 0,
        rcu: ports::Rcu::new(drivers::host::block()),
        run_light: ports::RunLight::take(&gpiob, drivers::host::block(), ports::Light::Red),
        gpiob,
        gpioc,
        gpiod: ports::PortD::new(port()),
        gpioe,
        clock,
    }
}

/// state.rs `take_owners` per harness (that one hands the statics out once per process; here each
/// harness leaks its own).
fn host_owners() -> (&'static mut Owners, Buffers) {
    // SAFETY: every field of `Owners` is a `MaybeUninit`, so the uninitialised struct is a valid
    // value.
    let slots = unsafe { slot::<Owners>().assume_init_mut() };
    let bufs = Buffers {
        msc_block: leak([0u8; drive_flash::SECTOR_SIZE]),
        usb: UsbBufs {
            bus: slot(),
            transport: leak([0u8; 512]),
            tmc_state: slot(),
            cdc_tx: leak(crate::cdc_tx::TxQueue::new()),
        },
        frame: leak(ui::Frame::new()),
        frame_back: leak(ui::Frame::new()),
        readout: leak(scope_core::readout::ReadOut::new()),
        take_run: take_run::Mem {
            arena: leak([[0i16; 2]; scope_core::take::ARENA_POINTS]),
            bufs: slot(),
        },
    };
    (slots, bufs)
}

/// A drive image with `files` written into its root (fat crate calls, as files tests/arb.rs `put`).
pub(crate) fn drive_with(files: &[(&str, &[u8])]) -> Vec<u8> {
    struct Mem(Vec<u8>);
    impl fat::Disk for Mem {
        type Error = ();
        fn read(&mut self, addr: u32, buf: &mut [u8]) -> Result<(), ()> {
            let a = addr as usize;
            buf.copy_from_slice(self.0.get(a..a + buf.len()).ok_or(())?);
            Ok(())
        }
        fn write_sector(&mut self, addr: u32, data: &fat::Sector) -> Result<(), ()> {
            self.0[addr as usize..addr as usize + data.len()].copy_from_slice(data);
            Ok(())
        }
    }
    let mut d = Mem(crate::test_drive::drive());
    for (name, bytes) in files {
        let v = fat::Volume::mount(&mut d).unwrap();
        let mut s = [0u8; fat::SECTOR];
        let e = v.create_len(&mut d, &mut s, "", name, bytes.len().max(1) as u32).unwrap();
        for (c, chunk) in bytes.chunks(fat::SECTOR).enumerate() {
            let mut b = [0u8; fat::SECTOR];
            b[..chunk.len()].copy_from_slice(chunk);
            v.write_block(&mut d, "", &e, c as u32, &b).unwrap();
        }
    }
    d.0
}

/// Held by a test whose harness runs on `STAGING` (`Harness::boot_on_staging`) or that reads the
/// staging view: the one process-global buffer, so such tests run one after the other.
pub(crate) type StagingLock = std::sync::MutexGuard<'static, ()>;

/// Takes the staging lock (a test that panicked while holding it does not block the next).
pub(crate) fn staging_lock() -> StagingLock {
    // static-lifetime: host-test lock that serialises the staging tests
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The fw state of one harness (main.rs `State` on leaked host `Hw` and `Pending`) and the fw time.
pub(crate) struct Harness {
    pub(crate) s: State<'static>,
    /// the routing check's own line editor (`routed`): parses each line once more, never runs it
    check: console::Console,
    pub(crate) ms: u32,
    /// passes run by `simulated_pass`
    #[cfg(feature = "cosim")]
    pub(crate) simulated_passes: usize,
    /// what the PC has read from the CDC port since the last `line`
    heard: Vec<u8>,
}

/// The CDC port's bulk endpoint, IN and OUT (allocation order of pass/boot.rs `init_usb`).
const CDC_ENDPOINT: usize = 4;
/// Its packet size in bytes.
const CDC_PACKET: usize = 64;
/// Passes the PC's control transfer may take.
const CONTROL_PASSES_MAX: u32 = 10;

impl Harness {
    /// main.rs `boot` on the drive `image` (one harness per test thread: the flash and the clock
    /// doubles are per thread).
    pub(crate) fn boot(image: Vec<u8>) -> Harness {
        Harness::boot_on(image, fpgamap::regs::MAP_REV_V3)
    }

    /// `boot` with an FPGA image of the register map `map_rev`.
    fn boot_on(image: Vec<u8>, map_rev: u16) -> Harness {
        let mut h = Harness::boot_with(image, None, map_rev);
        h.attach();
        h.adc_up();
        h.passes(PASSES_PER_LINE);
        h
    }

    /// `boot` without the passes after it: the FPGA log holds exactly the bus accesses of main.rs
    /// `boot`.
    pub(crate) fn boot_bare(image: Vec<u8>) -> Harness {
        Harness::boot_with(image, None, fpgamap::regs::MAP_REV_V3)
    }

    /// `boot` on the take-run memory of the fw's own `STAGING` (zeroed arena, as after a reset),
    /// for the tests of the RAM-loader take: what a staged image overwrites is what the passes use.
    /// `_lock` (`staging_lock`) is held by the test for the life of the harness.
    pub(crate) fn boot_on_staging(_lock: &StagingLock, image: Vec<u8>) -> Harness {
        // SAFETY: the lock lets one test at a time in, and that test dropped its earlier harness
        // (one `Harness` binding per test, reassigned), so no other reference is in use.
        let mem = unsafe { crate::pass::state::staging_mem() };
        *mem.arena = [[0; 2]; scope_core::take::ARENA_POINTS];
        let mut h = Harness::boot_with(image, Some(mem), fpgamap::regs::MAP_REV_V3);
        h.attach();
        h.adc_up();
        h.passes(PASSES_PER_LINE);
        h
    }

    /// `boot_bare`; `staging` replaces the harness's own take-run memory.
    fn boot_with(image: Vec<u8>, staging: Option<take_run::Mem>, map_rev: u16) -> Harness {
        Harness::boot_changed(image, staging, map_rev, |_| ())
    }

    /// `boot_with`, the hardware as `change` leaves it before the app starts.
    pub(crate) fn boot_changed(
        image: Vec<u8>,
        staging: Option<take_run::Mem>,
        map_rev: u16,
        change: impl FnOnce(&mut Hw),
    ) -> Harness {
        drive_flash::host::load(image);
        clock::host::set_ms(0);
        usb::host::power_up();
        let hw = leak(host_hw(clock::host::clock(), map_rev));
        change(hw);
        let (slots, mut bufs) = host_owners();
        if let Some(mem) = staging {
            bufs.take_run = mem;
        }
        let s = crate::boot(hw, slots, bufs, leak(Pending::default()));
        Harness {
            s,
            check: console::Console::new(),
            ms: 0,
            #[cfg(feature = "cosim")]
            simulated_passes: 0,
            heard: Vec::new(),
        }
    }

    /// The PC resets the bus and configures the device (main.rs attaches the pull-up after `boot`).
    pub(crate) fn attach(&mut self) {
        usb::host::port_reset();
        self.pass();
        assert_eq!(usb::host::configure(), Handshake::Ack);
        let mut left = CONTROL_PASSES_MAX;
        while self.s.usb.device.state() != UsbDeviceState::Configured {
            assert_ne!(left, 0, "harness: the device is not configured");
            left -= 1;
            self.pass();
            let _ = usb::host::receive(0);
        }
        self.pass();
    }

    /// Passes until the ADC gives samples: at once on the default board, after the start of the
    /// link (about 0.6 s) on hds2102_ls.
    pub(crate) fn adc_up(&mut self) {
        use fpgamap::adc_side::AdcSide;
        const START_MS_MAX: u32 = 3_000;
        let end_ms = self.ms + START_MS_MAX;
        while self.s.acq.acquire.fw.adc.down().is_some() {
            assert!(self.ms < end_ms, "harness: the link to the ADC does not come up");
            self.pass();
        }
    }

    /// One main.rs `main_pass` at the next fw time step (the DWT double set to it; `pass_power`
    /// reads it).
    fn pass(&mut self) {
        #[cfg(feature = "cosim")]
        if self.s.hw.fpga.ungated().4.is_some() {
            return self.simulated_pass();
        }
        self.pass_after(PASS_MS);
    }

    /// `pass`, `step_ms` of fw time after the last one.
    pub(crate) fn pass_after(&mut self, step_ms: u32) {
        self.next_ms(step_ms);
        self.main_pass();
    }

    /// The fw time `step_ms` after the last pass; a pass with long waits takes longer than its
    /// step: the clock never goes back.
    pub(crate) fn next_ms(&mut self, step_ms: u32) {
        let waited = clock::host::cycles().wrapping_sub(self.ms.wrapping_mul(clock::CYCLES_PER_MS));
        self.ms += step_ms.max(waited.div_ceil(clock::CYCLES_PER_MS));
        clock::host::set_ms(self.ms);
    }

    /// One main.rs `main_pass`, and what the PC reads after it.
    pub(crate) fn main_pass(&mut self) {
        crate::main_pass(&mut self.s);
        while let Handshake::Data(packet) = usb::host::receive(CDC_ENDPOINT) {
            self.heard.extend(packet);
        }
    }

    /// The PC types `text` and a line end into the CDC port; one pass per packet and per NAK.
    fn type_line(&mut self, text: &str) {
        self.routed(text);
        if self.s.usb.device.state() != UsbDeviceState::Configured {
            self.attach();
        }
        let bytes: Vec<u8> = text.bytes().chain(*b"\n").collect();
        for packet in bytes.chunks(CDC_PACKET) {
            let mut waited = 0;
            while usb::host::send(CDC_ENDPOINT, packet) != Handshake::Ack {
                waited += 1;
                assert!(waited < FEED_PASSES_MAX, "harness: line {text:?} not taken");
                self.pass();
            }
            self.pass();
        }
    }

    /// The PC opens (DTR set) or closes the terminal on the CDC port (SET_CONTROL_LINE_STATE); a
    /// bus reset clears DTR too. The passes that follow are the ones of a control transfer.
    pub(crate) fn terminal(&mut self, open: bool) {
        assert_eq!(usb::host::set_control_lines(u8::from(open)), Handshake::Ack);
        let mut left = CONTROL_PASSES_MAX;
        while self.s.usb.serial.dtr() != open {
            assert_ne!(left, 0, "harness: the terminal state did not change");
            left -= 1;
            self.pass();
            let _ = usb::host::receive(0);
        }
    }

    /// The PC types `text` without a line end (a terminal closed in mid-line).
    pub(crate) fn type_half_line(&mut self, text: &str) {
        assert_eq!(usb::host::send(CDC_ENDPOINT, text.as_bytes()), Handshake::Ack);
        self.passes(PASSES_PER_LINE);
    }

    /// The PC types the short line `text`; no pass runs yet.
    pub(crate) fn type_unread(&mut self, text: &str) {
        let line: Vec<u8> = text.bytes().chain(*b"\n").collect();
        assert_eq!(usb::host::send(CDC_ENDPOINT, &line), Handshake::Ack);
    }

    /// `n` harness passes without a console line.
    pub(crate) fn passes(&mut self, n: u32) {
        for _ in 0..n {
            self.pass();
        }
    }

    /// The PC asks for block 0 of the drive.
    pub(crate) fn pc_starts_a_drive_read(&mut self) {
        const BLOCK_BYTES: u32 = crate::drive_flash::SECTOR_SIZE as u32;
        let mut command = Vec::from(*b"USBC");
        command.extend(1u32.to_le_bytes());
        command.extend(BLOCK_BYTES.to_le_bytes());
        command.extend([0x80, 0, 10]); // data to the PC, unit 0, a 10-byte command
        command.extend([0x28, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0]); // READ(10), 1 block
        let sent = crate::usb::host::send(DRIVE_ENDPOINT, &command);
        assert_eq!(sent, crate::usbd_model::Handshake::Ack);
    }

    /// The PC takes a packet of the drive, if there is one; true = the status that ends a command.
    pub(crate) fn pc_takes_drive_data(&mut self) -> bool {
        let packet = crate::usb::host::receive(DRIVE_ENDPOINT);
        matches!(packet, crate::usbd_model::Handshake::Data(p) if p.len() == 13)
    }

    /// What the PC read on the console since the last reply.
    pub(crate) fn heard(&mut self) -> String {
        String::from_utf8_lossy(&core::mem::take(&mut self.heard)).into_owned()
    }

    /// One console line (as typed on the CDC port, no line end) -> its reply (what the PC reads
    /// until `PASSES_PER_LINE` - 1 passes after the line has run and its reply has left the queue).
    pub(crate) fn line(&mut self, text: &str) -> String {
        self.type_line(text);
        let mut waited = 0;
        while self.s.usb.cdc_pos < self.s.usb.cdc_len || !self.s.usb.cdc_tx.pending().is_empty() {
            waited += 1;
            assert!(
                waited < FEED_PASSES_MAX,
                "harness: line {text:?} not read in {FEED_PASSES_MAX} passes"
            );
            self.pass();
        }
        self.passes(PASSES_PER_LINE - 1);
        self.heard()
    }

    /// Panics unless `text` is a line whose `console_dispatch` handler needs no driver beyond the
    /// harness's (console_cmd keys.rs `console_keys` KeyCmd::Press / SetupQuery /
    /// AutosetQuery / FftQuery, device.rs
    /// `console_device` DmmRead, screen.rs `console_screen` NoteQuery /
    /// CalibQuery / Shot, flash.rs Spi1Crc / Reload, scpi.rs `console_scpi`, the
    /// starts of keys.rs ACQ / FFT, take_run.rs SHADOW .. and selfcal.rs SCAL GAIN / TRIM, PHASE
    /// SCAN; a line the editor answers itself).
    fn routed(&mut self, text: &str) {
        for &b in text.as_bytes() {
            self.check.feed(b);
        }
        match self.check.feed(b'\n') {
            Action::None
            | Action::Reply(_)
            | Action::Keys(
                KeyCmd::Press(_) | KeyCmd::SetupQuery(_) | KeyCmd::AutosetQuery | KeyCmd::FftQuery,
            )
            | Action::Device(DeviceCmd::DmmRead)
            | Action::Screen(ScreenCmd::NoteQuery | ScreenCmd::CalibQuery | ScreenCmd::Shot(_))
            | Action::Flash(FlashCmd::Spi1Id | FlashCmd::Spi1Crc { .. } | FlashCmd::Reload(_))
            | Action::Probe(console::ProbeCmd::FpgaRead)
            | Action::Selfcal(
                SelfcalCmd::PhaseSet(_)
                | SelfcalCmd::Set { .. }
                | SelfcalCmd::PhaseScan
                | SelfcalCmd::HalfGain { .. },
            )
            | Action::Keys(KeyCmd::Acquire(_) | KeyCmd::FftView(_))
            | Action::TakeRun(
                console::TakeRunCmd::Depth(_)
                | console::TakeRunCmd::Loop(_)
                | console::TakeRunCmd::Start(_),
            )
            | Action::RamLoad(_)
            | Action::Scpi(_) => {}
            _ => panic!(
                "harness: line {text:?} not routed (KEY SETUP? NOTE? CALIB? SHOT? S1ID? S1CRC? RELOAD PHASE <p> SCAL SET SCPI)"
            ),
        }
    }
}

/// The ARB<n>.CSV of a unit drive that made the Type row stick: a file in slot 1 only (Type stuck
/// at FILE1). Content = the staircase test file of the files crate's ARB tests.
const ARB1: &[u8] = include_bytes!("../../../testdata/arb_staircase.csv");

/// The generator on: sine, 100 Hz, 2 Vpp, offset 0.
const GEN_SINE: &str = ":FUNC SIN;:FUNC:FREQ 100;AMPL 2;OFFS 0;:CHAN ON";
/// The CAN pattern: its table has the most corners, so it takes more than one pass also when a
/// sample takes 1 us (`clock::host`).
#[cfg(feature = "debug-cmds")]
const GEN_CAN: &str = ":FUNC CAN;:FUNC:AMPL 2;OFFS 0;:CHAN ON";

/// The shape the generator is set to.
fn gen_shape(h: &Harness) -> Shape {
    h.s.acq.app.gen_settings().shape()
}

/// GEN on, the GEN screen, the Type row selected and stepped to ARB0.
fn type_row_at_arb0(h: &mut Harness) {
    h.line(GEN_SINE);
    assert!(h.s.acq.app.gen_settings().on);
    h.line("KEY MODE");
    h.line("KEY MODE");
    let arb = |s: Shape| matches!(s, Shape::Arb(_) | Shape::File(_) | Shape::Bits(_));
    for _ in 0..8 {
        if arb(gen_shape(h)) {
            break;
        }
        h.line("KEY F1");
    }
    assert!(arb(gen_shape(h)), "F1 did not reach an Arb-kind shape");
    for _ in 0..12 {
        let sel = h.s.acq.app.gen_ui().state().sel;
        if sel == 3 {
            break;
        }
        h.line(if sel < 3 { "KEY F4" } else { "KEY F3" });
    }
    for _ in 0..40 {
        if gen_shape(h) == Shape::Arb(Arb::ALL[0]) {
            break;
        }
        h.line("KEY F2");
    }
    assert_eq!(gen_shape(h), Shape::Arb(Arb::ALL[0]), "F2 did not reach the first Type");
}

/// The typekey walk of the unit's ETS / generator script (`row_typekey`): a sine on, KEY MODE x2
/// to the GEN screen, F1 until an Arb-kind shape, F4 / F3 until the Type row (3) is
/// selected, F2 until ARB0, then 27 F2 presses. Returns the shape after each.
fn typekey_walk(h: &mut Harness) -> Vec<Shape> {
    type_row_at_arb0(h);
    (0..27)
        .map(|_| {
            h.line("KEY F2");
            gen_shape(h)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    /// Frames of the display setup before the first backlight write: under a lit backlight the
    /// picture would jump. The first page is whole before that write: the light would show an
    /// overlay without a picture.
    fn setup_before_light(writes: &[(u8, u16)]) -> usize {
        use fpgamap::regs::addr::{BACKLIGHT, DISPLAY_WORD};
        let lit = writes.iter().position(|w| w.0 == BACKLIGHT).expect("backlight on");
        let count = |row: u8| writes[..lit].iter().filter(|w| w.0 == row).count();
        use fpgamap::glass::{BAND_WORDS, BANDS, display::OVERLAY_DATA_ADDR};
        assert_eq!(count(OVERLAY_DATA_ADDR), BANDS * BAND_WORDS, "the first page, then the light");
        count(DISPLAY_WORD)
    }

    /// The bus accesses of main.rs `boot` (`Harness::boot_bare`) against
    /// fpga/scope/verify/v3stim/v3/boot_full.lst before its first 0xC0 write (the palette = the
    /// first redraw, main_pass), in order: the list's reads and writes up to the last image read
    /// stand first; the boot's phase scan (setup block, capture phase, take, per candidate: the
    /// host FPGA gives it no record, the RTL replay would decide it by its own records) stands
    /// between; the list's final start block closes the log. A differing row is fixed in the
    /// generator (fpgamap tests.rs `ui_lists::boot_full_with_time`), not here. The list is of the
    /// default board: without a phase stepper the first start waits for the ADC and only the head
    /// is the same.
    #[test]
    fn fwhost_boot_log_is_the_boot_full_list_head() {
        const LIST: &str = include_str!("../../../../fpga/scope/verify/v3stim/v3/boot_full.lst");
        let mut head: Vec<(char, u8, u16)> = Vec::new();
        for l in LIST.lines().filter(|l| !l.starts_with('#')) {
            let f: Vec<&str> = l.split_whitespace().collect();
            let hex = |t: &str| u8::from_str_radix(t, 16).unwrap();
            match f[0] {
                "W" if hex(f[1]) == 0xC0 => break,
                "W" => head.push(('w', hex(f[1]), u16::from_str_radix(f[2], 16).unwrap())),
                "R" => head.push(('r', hex(f[1]), 0)),
                _ => {}
            }
        }
        // the list's first block ends with the last image read (0x05, IMAGE_KIND) of engine.start's
        // Loaded::read
        let kind = fpgamap::regs::IMAGE_KIND.addr();
        let split = head.iter().rposition(|a| a.0 == 'r' && a.1 == kind).unwrap() + 1;
        let (before, start_block) = head.split_at(split);
        let h = Harness::boot_bare(drive_with(&[]));
        // reads carry the fpga's answer in the log; the list only names the row
        let log: Vec<(char, u8, u16)> =
            h.s.hw
                .fpga
                .ungated()
                .0
                .log()
                .iter()
                .map(|a| (a.0, a.1, if a.0 == 'r' { 0 } else { a.2 }))
                .collect();
        // the 0x0E STATUS polls of the scan's takes: bounded reads in the host log, a poll op (T)
        // in the list
        let mut log: Vec<(char, u8, u16)> = log
            .into_iter()
            .filter(|a| !(a.0 == 'r' && a.1 == fpgamap::regs::STATUS.addr()))
            .collect();
        // the display setup is not in the list
        log.retain(|a| a.1 != fpgamap::regs::addr::DISPLAY_WORD);
        assert_eq!(&log[..before.len()], before, "boot head");
        if fpgamap::regs::PHASE_STEPPER.is_none() {
            return;
        }
        // the page of the phase scan (palette to the backlight after the last overlay word) is not
        // in the list: one block of display writes after the boot head
        let page = |a: &(char, u8, u16)| a.1 == fpgamap::glass::display::OVERLAY_DATA_ADDR;
        let first = log.iter().position(|a| a.1 == 0xC0).expect("the page's palette");
        let light = fpgamap::regs::BACKLIGHT.addr();
        let last = log.iter().position(|a| a.1 == light).expect("the light after the page");
        let block: Vec<_> = log.drain(first..=last).collect();
        let display = [light, fpgamap::regs::OVERLAY_PTR.addr()];
        assert!(
            block.iter().all(|a| page(a) || (0xC0..0xD0).contains(&a.1) || display.contains(&a.1)),
            "only display writes in the page's block"
        );
        assert!(
            log.len() > before.len() + start_block.len(),
            "the scan sits between the two blocks"
        );
        assert_eq!(&log[log.len() - start_block.len()..], start_block, "final start block");
        let scan = &log[before.len()..log.len() - start_block.len()];
        assert!(scan.iter().all(|a| a.1 != 0xC0), "no second palette write in the boot");
    }

    /// The backlight comes on over a whole first page: the user sees no display setup and no half
    /// picture.
    #[test]
    fn fwhost_the_light_comes_on_over_the_first_page() {
        let h = Harness::boot(drive_with(&[]));
        assert_eq!(setup_before_light(&h.s.hw.fpga.ungated().0.writes()), 46);
        assert_eq!(h.s.ui.display_frames, 46);
    }

    /// A power cut left the FAT erased and the journal record of that write open (layout:
    /// fat/src/journal.rs): the boot writes the FAT before the settings file is opened, marks the
    /// record done, and its own files go beside the old ones.
    #[test]
    fn fwhost_boot_ends_an_interrupted_fat_write() {
        const FAT: usize = 0x40000;
        const RECORD: usize = 0x1000;
        const SLOT: u32 = 5;
        let mut image = drive_with(&[("ARB1.CSV", ARB1)]);
        let whole = image[FAT..FAT + fat::SECTOR].to_vec();
        image[0x2000 + SLOT as usize * fat::SECTOR..][..fat::SECTOR].copy_from_slice(&whole);
        let head = [(FAT as u32).to_le_bytes(), SLOT.to_le_bytes()].concat();
        let crc = crc32::crc32(crc32::crc32(0, &head), &whole);
        image[RECORD..RECORD + 8].copy_from_slice(&head);
        image[RECORD + 8..RECORD + 12].copy_from_slice(&crc.to_le_bytes());
        image[FAT..FAT + fat::SECTOR].fill(0xFF);
        let _h = Harness::boot_bare(image);
        let after = drive_flash::host::image();
        assert_eq!(after[RECORD + 12..RECORD + 16], [0; 4], "record done");
        // the clusters in use before the cut stay linked (the boot's own files take free ones)
        let used = whole.iter().rposition(|&b| b != 0).unwrap();
        assert_eq!(after[FAT..FAT + used], whole[..used]);
        assert!(after[FAT + used + 8..FAT + fat::SECTOR].contains(&0), "free clusters again");
    }

    /// Keep rule: with only ARB1.CSV on the drive, 27 F2 presses from ARB0 read every Type once
    /// (ARB1..15, FILE1, the missing file slots stepped past, BITS...) and never stay on FILE1 (as
    /// found on the unit before the fix).
    #[cfg(feature = "debug-cmds")]
    #[test]
    fn fwhost_typekey_walk_reads_every_type_once() {
        let mut h = Harness::boot(drive_with(&[("ARB1.CSV", ARB1)]));
        let walk = typekey_walk(&mut h);
        std::println!("typekey walk: {walk:?}");
        // A missing file slot reverts the shape to FILE1 ("No file"), so
        // FILE1 reads once for the present slot plus once per missing slot (FILE2..FILE8) on the
        // fixed fw; every other Type reads exactly once and the walk wraps to ARB0 through BITS0 /
        // BITS1 / BITS3. Before the fix (stuck): FILE1 to the end, no BITS, no wrap.
        let mut steps = walk.clone();
        steps.dedup();
        let want: Vec<Shape> = Arb::ALL[1..]
            .iter()
            .map(|&a| Shape::Arb(a))
            .chain([Shape::File(1), Shape::Bits(0), Shape::Bits(1), Shape::Bits(3)])
            .chain([Shape::Arb(Arb::ALL[0])])
            .collect();
        assert_eq!(steps, want, "Type walk (consecutive repeats folded): {walk:?}");
        assert_eq!(
            walk.iter().filter(|s| **s == Shape::File(1)).count(),
            8,
            "FILE1 = slot 1 + the 7 missing slots: {walk:?}"
        );
    }

    /// A file copied onto the drive over USB while the main loop has no file work: the next Type
    /// key steps from the shown slot again and loads the new file (slot 2 failed before the copy;
    /// the failed slot would otherwise steer the next key past it).
    #[cfg(feature = "debug-cmds")]
    #[test]
    fn fwhost_copied_arb_file_is_read_by_the_next_type_key_while_idle() {
        let mut h = Harness::boot(drive_with(&[("ARB1.CSV", ARB1)]));
        type_row_at_arb0(&mut h);
        for _ in 0..40 {
            if gen_shape(&h) == Shape::File(1) {
                break;
            }
            h.line("KEY F2");
        }
        assert_eq!(gen_shape(&h), Shape::File(1), "slot 1 is on the drive");
        h.line("KEY F2");
        h.passes(200);
        assert_eq!(gen_shape(&h), Shape::File(1), "slot 2 is missing: the shown shape stays FILE1");
        // the PC copied ARB2.CSV
        drive_flash::host::load(drive_with(&[("ARB1.CSV", ARB1), ("ARB2.CSV", ARB1)]));
        h.s.usb.disk.count_host_write();
        h.passes(200);
        h.line("KEY F2");
        h.passes(200);
        assert_eq!(gen_shape(&h), Shape::File(2), "the next Type key reads the copied ARB2.CSV");
    }

    /// Save > Setting > Save when the PC has deleted NSETUP.BIN: the saver's write fails later, and
    /// the screen says so; "Saved to S1" never shows.
    #[test]
    fn fwhost_setting_save_failure_shows_a_failure_note() {
        let mut h = Harness::boot(drive_with(&[]));
        h.passes(2 * crate::settings_io::DEBOUNCE_MS / PASS_MS);
        drive_flash::host::load(drive_with(&[])); // the PC deleted SYSTEM/NSETUP.BIN
        let s = &mut h.s;
        let (hw, mut work, ..) = s.split();
        crate::pass::keys::cold::setting_act(hw, &mut work, h.ms, ui::menu::Act::SaveSetting);
        let mut seen = std::vec::Vec::new();
        seen.extend(s.ui.note.text().map(String::from));
        for _ in 0..100 {
            h.passes(1);
            if let Some(t) = h.s.ui.note.text() {
                if seen.last().map(|l: &String| l.as_str()) != Some(t) {
                    seen.push(t.to_string());
                }
            }
        }
        std::println!("notes seen: {seen:?}");
        assert!(
            !seen.iter().any(|t| t.starts_with("Saved to")),
            "a save that failed shows Saved: {seen:?}"
        );
        assert!(seen.iter().any(|t| t.contains("not saved")), "no failure note: {seen:?}");
    }

    /// Save > Setting > Save on a good drive: "Saving" in the item box, then "Saved to S1" once the
    /// saver wrote the slot.
    #[test]
    fn fwhost_setting_save_shows_saved_after_the_write() {
        let mut h = Harness::boot(drive_with(&[]));
        // the test drive's TABLE.BIN differs: its boot note is not what is looked at here
        h.s.ui.note.clear();
        h.passes(2 * crate::settings_io::DEBOUNCE_MS / PASS_MS);
        let writes = h.s.files.saver.writes;
        let s = &mut h.s;
        let (hw, mut work, ..) = s.split();
        crate::pass::keys::cold::setting_act(hw, &mut work, h.ms, ui::menu::Act::SaveSetting);
        assert_eq!(s.ui.note.text(), None, "nothing is saved yet");
        assert_eq!(s.ui.menu.note(ui::menu::Act::SaveSetting), Some("Saving"));
        h.passes(20);
        assert_eq!(h.s.ui.note.text(), Some("Saved to S1"));
        assert_eq!(h.s.ui.menu.note(ui::menu::Act::SaveSetting), None);
        assert_eq!(h.s.files.saver.writes, writes + 1);
    }

    /// After a reload to an image of another map (the old image ID, an older major map revision)
    /// the main loop writes only the rows of the image message, whatever ran before it: the
    /// acquisition, the generator with an ARB file load, then the generator
    /// keys and lines. The control (the same steps, reloaded to the matching image) writes other
    /// rows. The passes without host double (drawing, trace upload, DMM link) are not in it
    /// (fpgamap tests.rs has them).
    #[cfg(feature = "debug-cmds")]
    #[test]
    fn fwhost_reload_to_another_map_writes_only_the_message_rows() {
        use fpgamap::regs::{IMAGE_ID, IMAGE_ID_V3, MAP_REV, MAP_REV_V3};
        let foreign_writes = |id: u16, rev: u16| {
            let mut h = Harness::boot(drive_with(&[("ARB1.CSV", ARB1)]));
            h.line(GEN_SINE);
            h.s.files.arb.render_start(&mut h.s.hw.fpga);
            let rows = &mut h.s.hw.fpga.ungated().0.rows;
            rows.answer(IMAGE_ID.addr(), id);
            rows.answer(MAP_REV.addr(), rev);
            h.s.hw.fpga.ungated().0.clear_log();
            let s = &mut h.s;
            crate::pass::image::cold::after_reload(
                s.hw,
                s.acq,
                s.ui,
                s.files,
                fpgamap::image::Reloaded::Loaded,
            );
            h.passes(300);
            for l in [
                "KEY MODE",
                "KEY MODE",
                "KEY F1",
                "KEY F2",
                "KEY F4",
                ":FUNC:FREQ 200;AMPL 1;:CHAN ON",
                ":CHAN OFF",
            ] {
                h.line(l);
            }
            let mut w: Vec<u8> = h.s.hw.fpga.ungated().0.writes().iter().map(|w| w.0).collect();
            w.sort_unstable();
            w.dedup();
            w.retain(|&r| !fpgamap::image::written_on_any_image(r));
            w
        };
        assert_eq!(foreign_writes(0x53C3, 12), [], "old image ID");
        assert_eq!(foreign_writes(IMAGE_ID_V3, MAP_REV_V3 - 0x100), [], "old major");
        let own = foreign_writes(IMAGE_ID_V3, MAP_REV_V3);
        for r in [
            fpgamap::regs::addr::DMM_AUX,
            fpgamap::regs::addr::REF_SHOW,
            fpgamap::regs::addr::GEN_ON,
        ] {
            assert!(own.contains(&r), "matching image: row {r:02X} written, {own:02X?}");
        }
    }

    /// Presses `text` (a key line) and runs single passes until `done` holds (at most `max`): the
    /// state in the middle of a job that the 20 passes of `line` would run to its end. True =
    /// `done` was reached.
    fn line_until(h: &mut Harness, text: &str, max: u32, done: impl Fn(&Harness) -> bool) -> bool {
        h.type_line(text);
        for _ in 1..max {
            if done(h) {
                break;
            }
            h.pass();
        }
        h.heard.clear(); // the replies of the key line are not wanted
        done(h)
    }

    /// The generator on a file selection: a running ARB file load. F2 steps the Type on from ARB0
    /// until the load of ARB1.CSV is running.
    fn start_file_load(h: &mut Harness) {
        typekey_walk(h);
        for _ in 0..20 {
            if line_until(h, "KEY F2", 30, |h| h.s.files.arb.loading()) {
                return;
            }
            h.passes(PASSES_PER_LINE); // the next press starts from a settled state
        }
        panic!("no file load started");
    }

    /// RELOAD during an arbitrary-wave file load (`after_reload`, matching image): the load ends
    /// like a failed one, the selection goes back and the note "Bad file" shows. No file load
    /// running (control): no note, nothing changes.
    #[cfg(feature = "debug-cmds")]
    #[test]
    fn fwhost_reload_ends_a_running_file_load() {
        let mut h = Harness::boot(drive_with(&[("ARB1.CSV", ARB1)]));
        start_file_load(&mut h);
        let s = &mut h.s;
        crate::pass::image::cold::after_reload(
            s.hw,
            s.acq,
            s.ui,
            s.files,
            fpgamap::image::Reloaded::Loaded,
        );
        assert!(!h.s.files.arb.loading(), "the load is still running after the reload");
        assert_eq!(h.s.ui.note.text(), Some("ARB1.CSV: bad file"), "note after the reload");
        // the load does not come back: later passes leave the note and the shape alone
        let shape = *h.s.acq.app.gen_settings();
        h.passes(100);
        assert!(
            !h.s.files.arb.loading() && *h.s.acq.app.gen_settings() == shape,
            "load or shape changed after the reload"
        );

        let mut h = Harness::boot(drive_with(&[("ARB1.CSV", ARB1)]));
        // the test drive's TABLE.BIN differs: its boot note is not what is looked at here
        h.s.ui.note.clear();
        h.line(GEN_SINE);
        let s = &mut h.s;
        crate::pass::image::cold::after_reload(
            s.hw,
            s.acq,
            s.ui,
            s.files,
            fpgamap::image::Reloaded::Loaded,
        );
        assert_eq!(
            (h.s.ui.note.text(), h.s.ui.menu.note(ui::menu::Act::SaveFile)),
            (None, None),
            "no load was running: no note"
        );
    }

    /// The same settings with the output off.
    fn output_off(mut s: GenSettings) -> GenSettings {
        s.on = false;
        s
    }

    /// RELOAD (`after_reload`, matching image) with a built-in shape: `before` brings the generator
    /// into the state to test, then the reload and 400 passes, then `GEN_SINE`. Returns (the
    /// settings before, the settings after the reload, table words written after the reload, the
    /// last GEN_ON value written after it, a table job still running, table words written by
    /// `GEN_SINE`).
    fn reload_with_shape(
        before: impl Fn(&mut Harness),
    ) -> (GenSettings, GenSettings, usize, Option<u16>, bool, usize) {
        use fpgamap::regs::addr::{GEN_DATA, GEN_ON};
        let mut h = Harness::boot(drive_with(&[]));
        before(&mut h);
        let was = *h.s.acq.app.gen_settings();
        h.s.hw.fpga.ungated().0.clear_log();
        let s = &mut h.s;
        crate::pass::image::cold::after_reload(
            s.hw,
            s.acq,
            s.ui,
            s.files,
            fpgamap::image::Reloaded::Loaded,
        );
        h.passes(400);
        let log = &h.s.hw.fpga.ungated().0;
        let on = log.writes().iter().rev().find(|w| w.0 == GEN_ON).map(|w| w.1);
        let data = log.writes_to(GEN_DATA);
        let active = h.s.files.arb.active();
        let now = *h.s.acq.app.gen_settings();
        h.s.hw.fpga.ungated().0.clear_log();
        h.line(GEN_SINE);
        h.passes(400);
        (was, now, data, on, active, h.s.hw.fpga.ungated().0.writes_to(GEN_DATA))
    }

    /// RELOAD during the render of a built-in table: a fresh configuration has the generator off
    /// (`Start::ImageLoaded`), so the render ends with no table word written after the reload;
    /// Type, frequency and amplitude stay, only the output state reads off; the next setting
    /// renders the table again from its first word.
    #[cfg(feature = "debug-cmds")]
    #[test]
    fn fwhost_reload_during_a_table_render_ends_it_output_off() {
        let (was, now, data, on, active, again) = reload_with_shape(|h| {
            assert!(
                line_until(h, GEN_CAN, 30, |h| h.s.files.arb.rendering()),
                "the render did not start"
            );
        });
        std::println!(
            "during render: was {was:?} now {now:?} data {data} on {on:?} active {active} again {again}"
        );
        assert!(
            data == 0 && on == Some(0) && !active && again >= 1024,
            "{data} {on:?} {active} {again}"
        );
        assert!(
            was.on && output_off(was) == now,
            "only the output state differs: {was:?} / {now:?}"
        );
    }

    /// RELOAD after the table was written and the output is on: the output is off, no table word is
    /// written (the table of the FPGA is gone with the image and is not needed while off); the next
    /// setting writes it whole.
    #[cfg(feature = "debug-cmds")]
    #[test]
    fn fwhost_reload_after_a_finished_render_leaves_the_output_off() {
        let (was, now, data, on, active, again) = reload_with_shape(|h| {
            h.line(GEN_SINE);
            h.passes(400);
            assert!(!h.s.files.arb.active(), "the render did not finish");
        });
        std::println!(
            "after render: was {was:?} now {now:?} data {data} on {on:?} active {active} again {again}"
        );
        assert!(
            data == 0 && on == Some(0) && !active && again >= 1024,
            "{data} {on:?} {active} {again}"
        );
        assert!(
            was.on && output_off(was) == now,
            "only the output state differs: {was:?} / {now:?}"
        );
    }

    /// RELOAD with the generator off: nothing is written to the table, the output stays off.
    #[test]
    fn fwhost_reload_with_the_generator_off_writes_no_table() {
        let (was, now, data, on, active, _) = reload_with_shape(|h| {
            h.line(GEN_SINE);
            h.line(":CHAN OFF");
        });
        std::println!(
            "generator off: was {was:?} now {now:?} data {data} on {on:?} active {active}"
        );
        assert!(data == 0 && on != Some(1) && !active && was == now, "{data} {on:?} {active}");
    }

    /// RELOAD with the DMM open (`after_reload`): the chip lost its power, so the start plan runs
    /// again and the first measuring frame restores the function the user had set. DMM closed: no
    /// plan. Foreign image: no plan.
    #[test]
    fn fwhost_reload_restarts_an_open_dmm() {
        use fpgamap::regs::{IMAGE_ID, MAP_REV};
        let mv = [0x10 | 1, 0x00, 0x05, 0x03, 0x02, 0, 0]; // mV input, manual (dmm session tests)
        let run = |open: bool, id: Option<u16>| {
            let mut h = Harness::boot(drive_with(&[]));
            if open {
                h.s.hw.dmm.host_open();
                let _ = h.s.ui.dmm_ui.enter();
                let _ = h.s.ui.dmm_ui.frame(&mv);
            }
            if let Some(id) = id {
                let rows = &mut h.s.hw.fpga.ungated().0.rows;
                rows.answer(IMAGE_ID.addr(), id);
                rows.answer(MAP_REV.addr(), 12);
            }
            let s = &mut h.s;
            crate::pass::image::cold::after_reload(
                s.hw,
                s.acq,
                s.ui,
                s.files,
                fpgamap::image::Reloaded::Loaded,
            );
            (h.s.hw.dmm.running_plan(), h.s.ui.dmm_ui.link())
        };
        let (plan, link) = run(true, None);
        assert_eq!(
            (plan, link),
            (dmm::mode_plan(), dmm::Link::Starting),
            "open DMM: the start plan again"
        );
        let (plan, link) = run(false, None);
        assert_eq!((plan, link), (dmm::Plan::new(), dmm::Link::Off), "DMM closed: no plan");
        let (plan, _) = run(true, Some(0x53C3));
        assert_eq!(plan, dmm::Plan::new(), "image of another map: no plan");
    }

    /// 0x4A of the harness FPGA reads `value` from now on. Slot A holds an image to load again: it
    /// comes after the boot, which would load a changed slot A itself.
    fn set_lock_lost(h: &mut Harness, value: u16) {
        drivers::nor_host::HostSpi::Configuration.load(crate::start_image_tests::slot_a(1));
        h.s.hw.fpga.ungated().0.rows.answer(fpgamap::regs::PLL_LOCK_LOST.addr(), value);
    }

    /// Runs one second (two polls of 0x4A): the note, the reloads so far, the rows written in that
    /// second.
    fn second(h: &mut Harness) -> (Option<String>, u32, Vec<u8>) {
        h.s.hw.fpga.ungated().0.clear_log();
        h.passes(1000 / PASS_MS);
        let loads = h.s.hw.fpga.ungated().1.loads;
        (h.s.ui.note.text().map(String::from), loads, rows_written(h))
    }

    /// The rows written since the log was cleared, each once.
    fn rows_written(h: &mut Harness) -> Vec<u8> {
        let writes = h.s.hw.fpga.ungated().0.writes();
        let mut rows: Vec<u8> = writes.iter().map(|w| w.0).collect();
        rows.sort_unstable();
        rows.dedup();
        rows
    }

    /// A lost PLL lock: one reload in the main loop, the same rows written again as by the boot (so
    /// every setting), the note until a key; lost again: the note only, once.
    #[cfg(feature = "debug-cmds")]
    #[test]
    fn fwhost_lost_lock_reloads_once_then_reports() {
        const RESTARTED: &str = "FPGA clock fault: restarted";
        const FAULT: &str = "FPGA clock fault: switch off and on";
        let mut h = Harness::boot(drive_with(&[]));
        let booted = rows_written(&mut h);
        let started = fpgamap::regs::addr::SAMPLE_RELOAD_LO;
        assert!(booted.contains(&started), "{booted:02X?}");

        set_lock_lost(&mut h, 1);
        let (note, loads, _) = second(&mut h);
        assert_eq!((note.as_deref(), loads), (Some(RESTARTED), 1));
        h.adc_up();
        h.passes(PASSES_PER_LINE);
        let rows = rows_written(&mut h);
        let missing: Vec<&u8> = booted.iter().filter(|r| !rows.contains(r)).collect();
        assert!(missing.is_empty(), "written at boot, not after the reload: {missing:02X?}");
        let writes = h.s.hw.fpga.ungated().0.writes();
        let reload = writes.iter().rposition(|w| w.0 == fpgamap::regs::addr::IMAGE_ID).unwrap();
        assert_eq!(setup_before_light(&writes[reload..]), 46);
        h.line("KEY F1");
        assert_eq!(second(&mut h).0, None, "a key clears the note, the healthy image shows none");

        set_lock_lost(&mut h, 1);
        let (note, loads, rows) = second(&mut h);
        assert_eq!((note.as_deref(), loads), (Some(FAULT), 1));
        assert!(!rows.contains(&started), "a report writes no setting: {rows:02X?}");
        h.line("KEY F2"); // Coupling: F1 = Switch would report the trigger source
        assert_eq!(second(&mut h).0, None, "one report per loss");
    }

    /// The page of the capture phase comes only before a scan, after the generator-off writes; a
    /// start that keeps the stored phase after its check draws nothing. Only the phase stepper has
    /// a scan and its page.
    #[test]
    fn fwhost_the_scan_page_comes_before_a_scan_only_and_after_generator_off() {
        use fpgamap::glass::{BAND_WORDS, BANDS, display::OVERLAY_DATA_ADDR};
        use fpgamap::image::Reloaded;
        use fpgamap::regs::addr::{CMD_TAKE, GEN_ON};
        if fpgamap::regs::PHASE_STEPPER.is_none() {
            return;
        }
        // (GEN_ON writes, takes) before the page, its words, takes after it; None = no page
        let page = |h: &mut Harness| {
            let writes = h.s.hw.fpga.ungated().0.writes();
            let count = |w: &[(u8, u16)], row: u8| w.iter().filter(|a| a.0 == row).count();
            let first = writes.iter().position(|w| w.0 == OVERLAY_DATA_ADDR)?;
            let (before, after) = writes.split_at(first);
            assert_eq!(count(after, GEN_ON), 0, "no generator write after the page");
            assert!(before.contains(&(GEN_ON, 0)), "the output is off before the page");
            Some((
                count(before, CMD_TAKE) > 0,
                count(after, OVERLAY_DATA_ADDR),
                count(after, CMD_TAKE) > 0,
            ))
        };
        const WORDS: usize = BAND_WORDS * BANDS;
        let mut h = Harness::boot_bare(drive_with(&[]));
        assert_eq!(page(&mut h), Some((false, WORDS, true)), "nothing stored: scanned at once");
        h.passes(300);
        let key = h.s.acq.acquire.engine.loaded_key().expect("a choice was made");
        let stored = settings::CapPhase { key, phase: 12 };
        for (fresh, stored, shown) in [
            // the host FPGA gives no record: the check proves nothing and keeps the stored phase
            (true, Some(stored), None),
            (true, None, Some((false, WORDS, true))),
            (false, None, None),
        ] {
            h.s.hw.fpga.ungated().0.clear_log();
            let s = &mut h.s;
            let reloaded = if fresh { Reloaded::Loaded } else { Reloaded::NoTrigger };
            let acq = &mut *s.acq;
            acq.acquire.set_stored_phase(stored);
            crate::pass::take_run::scan_preempt(
                &mut s.hw.fpga,
                &mut acq.take_run,
                &mut acq.take_loop,
            );
            crate::pass::image::cold::after_reload(s.hw, acq, s.ui, s.files, reloaded);
            assert_eq!(page(&mut h), shown, "fresh {fresh}, stored {}", stored.is_some());
            assert!(h.s.acq.app.acq_setup().is_some(), "the acquisition runs after the page");
        }
    }

    /// The first start of a loaded image was refused: the start that a key, a recall or an SCPI
    /// message tries again shows the page before its scan, and the live screen comes back. Without
    /// a phase stepper it runs once the ADC is up, also after a key before that.
    #[cfg(feature = "debug-cmds")]
    #[test]
    fn fwhost_a_start_after_a_refused_one_shows_the_page_before_its_scan() {
        use fpgamap::glass::{BAND_WORDS, BANDS, display::OVERLAY_DATA_ADDR};
        use fpgamap::regs::{MAP_REV, PHASE_STEPPER};
        const WORDS: usize = BAND_WORDS * BANDS;
        let recall = |h: &mut Harness| {
            let (hw, mut work, ..) = h.s.split();
            crate::pass::keys::cold::setting_act(hw, &mut work, 1, ui::menu::Act::DefaultSetting);
        };
        type Retry<'a> = (&'a str, &'a dyn Fn(&mut Harness));
        let retries: [Retry; 3] = [
            ("key", &|h| drop(h.line("KEY RUNSTOP"))),
            ("SCPI", &|h| drop(h.line(":TRIGger:SWEep NORMal"))),
            ("recall", &recall),
        ];
        for (way, retry) in retries {
            let mut h = Harness::boot(drive_with(&[]));
            let s = &mut h.s;
            let acq = &mut *s.acq;
            acq.acquire.set_stored_phase(None);
            s.hw.fpga.ungated().0.rows.answer(MAP_REV.addr(), 12);
            crate::pass::take_run::scan_preempt(
                &mut s.hw.fpga,
                &mut acq.take_run,
                &mut acq.take_loop,
            );
            crate::pass::image::cold::after_reload(
                s.hw,
                acq,
                s.ui,
                s.files,
                fpgamap::image::Reloaded::Loaded,
            );
            assert!(acq.app.acq_setup().is_none(), "{way}: the start is refused");
            h.passes(300);
            let rev = fpgamap::image::EXPECTED.map_rev;
            h.s.hw.fpga.ungated().0.rows.answer(MAP_REV.addr(), rev);
            let State { hw, ui, .. } = &mut h.s;
            crate::pass::image::load_image(&mut ui.image, &mut ui.redraw, &mut hw.fpga);
            h.passes(20);
            h.s.hw.fpga.ungated().0.clear_log();
            retry(&mut h);
            h.adc_up();
            assert!(h.s.acq.app.acq_setup().is_some(), "{way}: it runs now");
            h.passes(20);
            let Some((_, walk)) = PHASE_STEPPER else { continue };
            let writes = h.s.hw.fpga.ungated().0.writes();
            let chosen =
                writes.iter().position(|w| w.0 == walk.addr()).expect("the scan chooses a phase");
            let words = |w: &[(u8, u16)]| w.iter().filter(|a| a.0 == OVERLAY_DATA_ADDR).count();
            let (before, after) = writes.split_at(chosen);
            assert!(words(before) >= WORDS, "{way}: the page before the scan");
            assert!(words(after) >= WORDS, "{way}: the live screen after it");
        }
    }

    /// `start` on a running acquisition whose capture phase is still to be chosen (no stored one):
    /// the page is on the glass before the scan, the live screen after it. Without a phase stepper
    /// there is nothing to choose: the start runs.
    fn assert_page_before_scan(h: &mut Harness, way: &str, start: &dyn Fn(&mut Harness)) {
        use fpgamap::glass::{BAND_WORDS, BANDS, display::OVERLAY_DATA_ADDR};
        use fpgamap::regs::PHASE_STEPPER;
        const WORDS: usize = BAND_WORDS * BANDS;
        h.s.acq.acquire.set_stored_phase(None);
        h.s.acq.acquire.engine.forget_phase();
        // no take run holds the read-out: the start may scan
        let (hw, work, ..) = h.s.split();
        let acq = work.acq;
        crate::pass::take_run::scan_preempt(&mut hw.fpga, &mut acq.take_run, &mut acq.take_loop);
        hw.fpga.ungated().0.clear_log();
        start(h);
        assert!(h.s.acq.app.acq_setup().is_some(), "{way}: it runs");
        h.passes(20);
        let Some((_, walk)) = PHASE_STEPPER else { return };
        let writes = h.s.hw.fpga.ungated().0.writes();
        let chosen =
            writes.iter().position(|w| w.0 == walk.addr()).expect("the scan chooses a phase");
        let words = |w: &[(u8, u16)]| w.iter().filter(|a| a.0 == OVERLAY_DATA_ADDR).count();
        let (before, after) = writes.split_at(chosen);
        assert!(words(before) >= WORDS, "{way}: the page before the scan");
        assert!(words(after) >= WORDS, "{way}: the live screen after it");
    }

    /// AUTO on a signal taller than the screen, its second look started: another Setup than the
    /// user's (KEY is a debug command).
    #[cfg(feature = "debug-cmds")]
    fn with_autoset() -> Harness {
        let mut h = Harness::boot(drive_with(&[]));
        h.line("KEY AUTO");
        assert!(h.s.acq.app.autoset().is_some(), "an autoset runs");
        let next = autoset_look(&mut h, scope_core::measure::Extremes { min: -120, max: 119 });
        assert_eq!(next, Some(app::autoset::Next::Look));
        h.passes(20);
        h
    }

    /// The look of a running AUTO judged with `extremes` on both channels.
    #[cfg(feature = "debug-cmds")]
    fn autoset_look(
        h: &mut Harness,
        extremes: scope_core::measure::Extremes,
    ) -> Option<app::autoset::Next> {
        let stats =
            [scope_core::measure::StatsRaw { extremes: Some(extremes), ..Default::default() }; 2];
        let ms = h.ms;
        let (hw, work, ..) = h.s.split();
        work.acq.app.autoset_stats(&stats);
        let (app, mut ports) = work.acq.app_view(&mut hw.fpga);
        app.autoset_step(&mut ports, &mut work.ui.note, &stats, &[0; 2], ms).map(|l| l.next)
    }

    /// What a script that polls `AUTO?` sees of a press on 1 kHz: every look in its order, the last
    /// with the end word. A script on the wrong look judges the wrong range.
    #[cfg(feature = "debug-cmds")]
    #[test]
    fn fwhost_auto_query_answers_the_looks_of_a_press_in_order() {
        use fpgamap::regs;
        let mut h = Harness::boot(drive_with(&[]));
        assert_eq!(h.line("AUTO?"), "AUTO -\r\n");
        // 1000 Hz: 67 events in 67 ms of 125 MHz
        let (events, ticks) = (67, 8_375_000_u32);
        let rows = [
            (regs::addr::EVENTS_HI_CH1, regs::addr::EVENTS_LO_CH1, events),
            (regs::addr::EVENTS_HI_CH2, regs::addr::EVENTS_LO_CH2, events),
            (regs::addr::TICKS_HI_CH1, regs::addr::TICKS_LO_CH1, ticks),
            (regs::addr::TICKS_HI_CH2, regs::addr::TICKS_LO_CH2, ticks),
        ];
        for (hi, lo, value) in rows {
            let answers = &mut h.s.hw.fpga.ungated().0.rows;
            answers.answer(hi, (value >> 16) as u16);
            answers.answer(lo, value as u16);
        }
        let show = |h: &mut Harness, max: i8, min: i8| {
            for row in regs::EXTREMES_CH {
                let word = u16::from_be_bytes([max, min].map(i8::cast_unsigned));
                h.s.hw.fpga.ungated().0.rows.answer(row.addr(), word);
            }
        };
        let press = |h: &mut Harness| {
            // the first look clips and does not wait for the counter, the second fits
            show(h, 119, -120);
            let before = h.line("AUTO?");
            h.line("KEY AUTO");
            let mut seen: std::vec::Vec<String> = std::vec::Vec::new();
            loop {
                let runs = h.s.acq.app.autoset().is_some();
                let reply = h.line("AUTO?");
                if reply != before && seen.last() != Some(&reply) {
                    show(h, 30, -30);
                    seen.push(reply);
                }
                if !runs {
                    return seen;
                }
            }
        };
        for _ in 0..2 {
            let seen = press(&mut h);
            let [first, second] = &seen[..] else { panic!("two looks: {seen:?}") };
            assert!(first.starts_with("AUTO 1 ms ") && first.contains(" next r "), "{first}");
            assert!(first.contains(" ch1 -120/119 "), "{first}");
            assert!(second.starts_with("AUTO 2 ms ") && second.contains(" Signal r "), "{second}");
            assert!(second.contains(" ch1 -30/30 1000000"), "{second}");
        }
    }

    #[cfg(feature = "debug-cmds")]
    #[test]
    fn fwhost_the_mode_key_that_ends_an_autoset_shows_the_page_before_a_scan() {
        let mut h = with_autoset();
        assert_page_before_scan(&mut h, "Mode key", &|h| {
            let ms = h.ms;
            let (hw, mut work, ..) = h.s.split();
            let press = app::keyrep::Press { key: ui::menu::Key::Mode, repeat: 0 };
            crate::pass::keys::cold::key_press(hw, &mut work, press, true, ms);
        });
        assert!(h.s.acq.app.autoset().is_none(), "the key ended it");
    }

    #[cfg(feature = "debug-cmds")]
    #[test]
    fn fwhost_an_autoset_pass_shows_the_page_before_a_scan() {
        let mut h = with_autoset();
        assert_page_before_scan(&mut h, "autoset pass", &|h| {
            let ms = h.ms + scope_core::autoset::DEADLINE_MS; // it ends without a reading
            let (hw, mut work, ..) = h.s.split();
            crate::pass::acq::pass_tasks(hw, &mut work, crate::pass::state::Pass { now: 0, ms });
        });
    }

    #[test]
    fn fwhost_the_trigger_centre_wait_shows_the_page_before_a_scan() {
        let mut h = Harness::boot(drive_with(&[]));
        assert_page_before_scan(&mut h, "Trigger Center", &|h| {
            let ms = h.ms;
            let (hw, mut work, ..) = h.s.split();
            work.acq.app.clear_meas();
            for key in [ui::menu::Key::Trigger, ui::menu::Key::UpDown] {
                let press = app::keyrep::Press { key, repeat: 0 };
                crate::pass::keys::cold::key_press(hw, &mut work, press, true, ms);
            }
            assert!(work.acq.app.centre().pending(), "it waits for the next record");
            let levels = scope_core::meas_stream::SignalLevels {
                n: 1000,
                min: -20,
                max: 80,
                top: 80,
                base: -20,
                rest: None,
                sum: 0,
                sq: 0,
                tone: None,
                rail: scope_core::meas_stream::Rail::HIGHEST,
            };
            let stats = Default::default();
            let record = scope_core::measure::Update {
                aliased: false,
                aliased_in_math: false,
                levels,
                timing: None,
                run_mean: None,
                stats,
            };
            work.acq.app.set_meas(scope_core::channel::ChannelId::Ch1, Some(record));
            assert!(work.acq.acquire.engine.phase().state().is_none(), "no start so far");
            crate::pass::acq::pass_tasks(hw, &mut work, crate::pass::state::Pass { now: 0, ms });
        });
    }

    #[test]
    fn fwhost_the_end_of_a_selfcal_shows_the_page_before_a_scan() {
        let mut h = Harness::boot(drive_with(&[]));
        let ms = h.ms;
        let (app, mut ports) = h.s.acq.app_view(&mut h.s.hw.fpga);
        assert!(app.selfcal_begin(&mut ports, ms).is_ok(), "a Self-cal run starts");
        assert_page_before_scan(&mut h, "Self-cal end", &|h| {
            // no measure update came: the run fails at its give-up time
            let ms = h.ms + 600_000;
            let (hw, mut work, ..) = h.s.split();
            crate::pass::acq::pass_tasks(hw, &mut work, crate::pass::state::Pass { now: 0, ms });
            assert!(!h.s.acq.app.selfcal().active(), "the run ended");
        });
    }

    /// A running Self-cal, started on a boot with no stored capture phase.
    fn with_selfcal() -> Harness {
        let h = Harness::boot(drive_with(&[]));
        let ms = h.ms;
        let (app, mut ports) = h.s.acq.app_view(&mut h.s.hw.fpga);
        assert!(app.selfcal_begin(&mut ports, ms).is_ok(), "a Self-cal run starts");
        h
    }

    #[test]
    fn fwhost_a_key_that_cancels_a_selfcal_shows_the_page_before_a_scan() {
        // the console path (KEY, a debug command) and the panel path (a held key, pass_keys)
        let all = ["console key", "held key"];
        let ways = if cfg!(feature = "debug-cmds") { &all[..] } else { &all[1..] };
        for &way in ways {
            let mut h = with_selfcal();
            assert_page_before_scan(&mut h, way, &|h| {
                if way == "console key" {
                    h.line("KEY F1");
                } else {
                    let (ms, hold) = (h.ms, &mut h.s.ui.console_hold);
                    assert!(hold.start(ui::menu::Key::F1, 50, ms), "the key is held");
                }
                h.passes(3);
                assert!(!h.s.acq.app.selfcal().active(), "{way}: the key ended the run");
            });
        }
    }

    #[cfg(feature = "debug-cmds")]
    #[test]
    fn fwhost_a_scpi_message_that_cancels_a_selfcal_shows_the_page_before_a_scan() {
        let mut h = with_selfcal();
        assert_page_before_scan(&mut h, "SCPI", &|h| {
            h.line(":TRIGger:SWEep NORMal");
            assert!(!h.s.acq.app.selfcal().active(), "the message ended the run");
        });
    }

    /// The event list key and the samples of a 64K UART record of 200 frames; those numbered in
    /// `bad` have a low stop bit (a framing error).
    fn listed_record(bad: &[u8]) -> (scope_core::decode::job::Key, Vec<u16>) {
        uart_record(200, bad)
    }

    /// `listed_record` with `frames` frames, frame k = the low byte of k.
    fn uart_record(frames: u16, bad: &[u8]) -> (scope_core::decode::job::Key, Vec<u16>) {
        use scope_core::acq::Depth;
        let lvl = |b: bool| i16::from(if b { 50i8 } else { -50 }) as u16;
        // 115200 baud 8N1, byte k = k back to back (as files/src/tests/decode_csv.rs uart_64k)
        let mut bits = vec![true; 20];
        for k in (0..frames).map(|k| k as u8) {
            bits.push(false);
            bits.extend((0..8).map(|i| (k >> i) & 1 == 1));
            bits.extend([!bad.contains(&k), true]);
        }
        let rec: Vec<u16> = (0..65_536u64)
            .map(|i| lvl(*bits.get((i * 115_200 / 1_000_000) as usize).unwrap_or(&true)))
            .collect();
        (window_key(300).listing(Depth::K64), rec)
    }

    /// The key of the window [1000, 1000 + `len`) of the record of `listed_record`, held.
    fn window_key(len: u16) -> scope_core::decode::job::Key {
        use scope_core::decode::menu::{DEFAULT, DecodeItem};
        use scope_core::window::{Mode, Window};
        const RATE: u32 = 1_000_000;
        let options = DecodeItem::Baud.put(DecodeItem::Decode.put(DEFAULT, 1), 7);
        scope_core::decode::job::Key::new(5, options, Window::new(Mode::Pass, 1000, len), RATE)
    }

    /// The decode job reads `rec` until the page it was asked for is done.
    fn decode_page(h: &mut Harness, key: scope_core::decode::job::Key, rec: &[u16]) {
        read_page(h, key, rec);
        assert!(h.s.acq.decode.page().is_some_and(|p| !p.entries.is_empty()), "a listed page");
    }

    /// `decode_page`; the page may lie past the end of the list.
    fn read_page(h: &mut Harness, key: scope_core::decode::job::Key, rec: &[u16]) {
        let j = &mut *h.s.acq.decode;
        while let Some(t) = j.run_take(Some(key), 0, false) {
            j.run_begin(t, 0);
            for p in rec[t.first as usize..(t.first + t.len) as usize].chunks(64) {
                j.feed(p);
            }
            j.run_end(0, 0);
        }
    }

    /// The decode job holds a done 64K UART record with an event list (its first entry selected).
    fn list_a_decoded_record(h: &mut Harness) {
        let (key, rec) = listed_record(&[]);
        *h.s.acq.decode = scope_core::decode::job::DecodeJob::new();
        decode_page(h, key, &rec);
    }

    /// The press of `key` at `ms` with the menu action it asks for, then the page the event list's
    /// selection needs (`pass_menu_act` asks for it in the next pass).
    fn press_on_the_list(h: &mut Harness, key: ui::menu::Key, ms: u32) -> ui::menu::Event {
        let (hw, mut work, power, ..) = h.s.split();
        let press = app::keyrep::Press { key, repeat: 0 };
        let (event, ..) = crate::pass::keys::cold::key_press(hw, &mut work, press, true, ms);
        for _ in 0..2 {
            crate::pass::keys::pass_menu_act(hw, &mut work, power, ms);
        }
        event
    }

    /// Return over the event list: with the Decode menu open it closes it and the selection stays;
    /// with no menu open it selects the next entry with an error, on any page, and after the last
    /// one the first. While the page is not decoded, and with List off, it moves nothing.
    #[test]
    fn fwhost_return_selects_the_next_error_of_the_event_list() {
        use ui::menu::Key;
        let mut h = Harness::boot(drive_with(&[]));
        let mut ms = h.ms;
        // the steps are longer than a peek list or a prompt stays
        let mut press = |h: &mut Harness, key: Key| {
            ms += 10_000;
            let _ = press_on_the_list(h, key, ms);
        };
        for key in [Key::Measure, Key::F4, Key::F1, Key::F1, Key::F4, Key::F2] {
            press(&mut h, key);
        }
        assert!(h.s.acq.app.settings().decode_list() && h.s.ui.menu.is_open());
        let (key, rec) = listed_record(&[5, 150]);
        *h.s.acq.decode = scope_core::decode::job::DecodeJob::new();
        decode_page(&mut h, key, &rec);
        while h.s.ui.menu.is_open() {
            press(&mut h, Key::Return);
            assert_eq!(h.s.ui.menu.list_cursor().sel, 0, "the menu takes Return");
        }
        for want in [5, 150, 5] {
            press(&mut h, Key::Return);
            assert_eq!(h.s.ui.menu.list_cursor().sel, want);
            if h.s.acq.decode.page().is_none() {
                press(&mut h, Key::Return);
                assert_eq!(h.s.ui.menu.list_cursor().sel, want, "no page: nothing to select");
            }
            decode_page(&mut h, key, &rec);
        }
        for key in [Key::Measure, Key::F4, Key::F1, Key::F4, Key::F2, Key::Return, Key::Return] {
            press(&mut h, key);
        }
        assert!(!h.s.acq.app.settings().decode_list() && !h.s.ui.menu.is_open(), "List off");
        press(&mut h, Key::Return);
        assert_eq!(h.s.ui.menu.list_cursor().sel, 5, "List off: no list key");
    }

    /// Right over the event list goes one page of its title, also from one job page to the next,
    /// and stops at the last entry; Left goes one page back.
    #[test]
    fn fwhost_right_goes_one_title_page_of_the_event_list() {
        use ui::menu::Key;
        let mut h = Harness::boot(drive_with(&[]));
        let mut ms = h.ms;
        let mut press = |h: &mut Harness, key: Key| {
            ms += 10_000;
            let _ = press_on_the_list(h, key, ms);
        };
        for key in [Key::Measure, Key::F4, Key::F1, Key::F1, Key::F4, Key::F2] {
            press(&mut h, key);
        }
        h.s.ui.menu.close();
        // 100 entries: the line rests from byte 100 on (20 bits of rest, then 11 bits a byte)
        let (key, mut rec) = listed_record(&[]);
        let high = rec[0];
        rec[(20 + 100 * 11) * 1_000_000 / 115_200 + 1..].fill(high);
        *h.s.acq.decode = scope_core::decode::job::DecodeJob::new();
        let title = |h: &mut Harness| {
            decode_page(h, key, &rec);
            let total = h.s.acq.decode.page().map_or(0, |p| p.total);
            let sel = h.s.ui.menu.list_cursor().sel;
            String::from(ui::event_list::position_text(sel, total).as_str())
        };
        assert_eq!(title(&mut h), "1/100  Page 1/13");
        for page in 2..=13 {
            press(&mut h, Key::Right);
            assert_eq!(title(&mut h), format!("{}/100  Page {page}/13", (page - 1) * 8 + 1));
        }
        press(&mut h, Key::Right);
        assert_eq!(title(&mut h), "100/100  Page 13/13");
        press(&mut h, Key::Left);
        assert_eq!(title(&mut h), "92/100  Page 12/13");
    }

    /// Another Baud on a held record gives another list: its first entry is selected. Another
    /// Format shows the same list: the selection stays.
    #[test]
    fn fwhost_another_baud_selects_the_first_entry_of_the_event_list() {
        use scope_core::decode::{job::Key, menu::DecodeItem, table::Cursor};
        let mut h = Harness::boot(drive_with(&[]));
        *h.s.acq.decode = scope_core::decode::job::DecodeJob::new();
        let (key, rec) = uart_record(500, &[]);
        // the passes of the main loop with a run read between them, until the selection's page is
        // done
        let title = |h: &mut Harness, key: Key| {
            for _ in 0..3 {
                read_page(h, key, &rec);
                let ms = h.ms;
                let (hw, mut work, power, ..) = h.s.split();
                crate::pass::keys::pass_menu_act(hw, &mut work, power, ms);
            }
            let total = h.s.acq.decode.page().expect("a done page").total;
            let sel = h.s.ui.menu.list_cursor().sel;
            String::from(ui::event_list::position_text(sel, total).as_str())
        };
        let with = |item: DecodeItem, value: u8| {
            let options = item.put(key.options.get(), value);
            Key { options: Key::pack_options(options), ..key }
        };
        assert_eq!(title(&mut h, key), "1/500  Page 1/63");
        h.s.ui.menu.set_inputs(h.s.ui.menu.inputs().with_list_cursor(Cursor { sel: 399 }));
        assert_eq!(title(&mut h, key), "400/500  Page 50/63");
        assert_eq!(title(&mut h, with(DecodeItem::Format, 2)), "400/500  Page 50/63");
        let other = title(&mut h, with(DecodeItem::Baud, 6));
        assert!(other.starts_with("1/") && !other.starts_with("1/500 "), "{other}");
    }

    /// In RUN with List on there is no table: Return moves no selection, opens or closes no menu
    /// and does not stop the acquisition, also when the record held before listed errors.
    #[test]
    fn fwhost_return_in_run_with_list_on_changes_nothing() {
        use scope_core::decode::list::Fault;
        use ui::menu::{Act, Event, Key, MenuChange};
        let mut h = Harness::boot(drive_with(&[]));
        let mut ms = h.ms;
        for key in [Key::Measure, Key::F4, Key::F1, Key::F1, Key::F4, Key::F2] {
            ms += 10_000;
            let _ = press_on_the_list(&mut h, key, ms);
        }
        assert!(h.s.acq.app.settings().decode_list(), "List on");
        let bad: Vec<u8> = (8..200).collect();
        let (held, rec) = listed_record(&bad);
        *h.s.acq.decode = scope_core::decode::job::DecodeJob::new();
        decode_page(&mut h, held, &rec);
        let sel = scope_core::decode::table::Cursor { sel: 7 };
        h.s.ui.menu.close();
        h.s.ui.menu.set_inputs(h.s.ui.menu.inputs().with_list_cursor(sel));
        let want = crate::pass::take_run::decode_want(&mut h.s.hw.fpga, h.s.acq);
        assert!(want.is_ok_and(|k| k.live() && k.list().is_none()), "RUN decodes the window");
        // live reads replace the held page: the first finds the thresholds, the second decodes
        let j = &mut *h.s.acq.decode;
        for _ in 0..2 {
            ms += 10_000;
            let t =
                j.run_take(Some(window_key(4000).with_live(true)), ms, false).expect("a live read");
            j.run_begin(t, 0);
            j.feed(&rec[t.first as usize..(t.first + t.len) as usize]);
            j.run_end(ms, 0);
        }
        assert!(
            j.entries().0.iter().skip(8).any(|e| e.fault != Fault::None),
            "the bus row has errors"
        );

        let state = |h: &mut Harness| {
            let setup = *h.s.acq.app.acq_setup();
            let stopped = setup.map(|s| h.s.acq.acquire.engine.held(&mut h.s.hw.fpga, &s));
            (setup, stopped, *h.s.acq.app.settings(), h.s.ui.menu.list_cursor())
        };
        let (before, menu) = (state(&mut h), h.s.ui.menu.clone());
        assert_eq!((before.1, before.3, menu.is_open()), (Some(false), sel, false));
        let event = press_on_the_list(&mut h, Key::Return, ms + 10_000);
        assert_eq!(event, Event::Do(Act::ListNextFault), "the key reaches the list");
        assert!(state(&mut h) == before, "selection, run state and settings stay");
        assert_eq!(h.s.ui.menu.drawn_change(&menu), MenuChange::Same);
    }

    /// Measure > Decode > Setup (UART) > Find.
    fn find(h: &mut Harness) {
        let ms = h.ms;
        let (hw, mut work, ..) = h.s.split();
        crate::pass::keys::cold::list_act(hw, &mut work, ms, ui::menu::Act::BaudFind);
    }

    fn decode_on(h: &mut Harness) {
        use scope_core::decode::menu::{DEFAULT, DecodeItem};
        let on = app::command::Command::SetDecode(DecodeItem::Decode.put(DEFAULT, 1));
        let (app, mut ports) = h.s.acq.app_view(&mut h.s.hw.fpga);
        assert!(app.apply(on, &mut ports).is_ok());
    }

    fn baud_and_note(h: &Harness) -> (u8, Option<String>) {
        let options = h.s.acq.app.settings().decode();
        let baud = scope_core::decode::menu::DecodeItem::Baud.get(options);
        (baud, h.s.ui.note.text().map(String::from))
    }

    /// Find in the UART setup with a wrong Baud: the rate of the record is set and the note says
    /// it. With the input not decoded Baud stays, and the note says that.
    #[test]
    fn fwhost_find_sets_the_baud_rate_of_the_record() {
        let mut h = Harness::boot(drive_with(&[]));
        find(&mut h);
        h.passes(2);
        let stays = "Baud not found: input is not decoded";
        assert_eq!(baud_and_note(&h), (3, Some(stays.into())));

        decode_on(&mut h);
        find(&mut h);
        let (key, rec) = listed_record(&[]);
        let j = &mut *h.s.acq.decode;
        while j.finds_baud() {
            let t = j.run_take(Some(key), 0, false).expect("Find reads the record");
            j.run_begin(t, 0);
            rec.chunks(64).for_each(|p| j.feed(p));
            j.run_end(0, 0);
        }
        h.passes(1);
        assert_eq!(baud_and_note(&h), (7, Some("Baud set to 115200".into())));
    }

    /// Find with no trigger: it does not wait for records that come minutes later and change Baud
    /// then.
    #[test]
    fn fwhost_find_without_records_ends_after_5_s() {
        let mut h = Harness::boot(drive_with(&[]));
        decode_on(&mut h);
        h.passes(2);
        find(&mut h);
        h.passes(4800 / PASS_MS);
        assert!(h.s.acq.decode.finds_baud());
        h.passes(400 / PASS_MS);
        assert!(!h.s.acq.decode.finds_baud());
        let stays = "Baud not found: no 2 records in 5 s";
        assert_eq!(baud_and_note(&h), (3, Some(stays.into())));
    }

    /// Find while a decode log runs: it would take records from the log and change the rate in the
    /// middle of the file.
    #[test]
    fn fwhost_find_is_refused_while_a_decode_log_runs() {
        let mut h = Harness::boot(drive_with(&[]));
        decode_on(&mut h);
        h.passes(2);
        let source = files::logger::LogSource::Decode;
        h.s.files.log.start("LOG1.CSV", 0, source, h.ms).unwrap();
        find(&mut h);
        assert!(!h.s.acq.decode.finds_baud());
        let stays = "Baud not found: a decode log runs";
        assert_eq!(baud_and_note(&h), (3, Some(stays.into())));
    }

    #[test]
    fn fwhost_the_event_list_jump_shows_the_page_before_a_scan() {
        let mut h = Harness::boot(drive_with(&[]));
        assert_page_before_scan(&mut h, "list jump", &|h| {
            list_a_decoded_record(h);
            let ms = h.ms;
            let (hw, mut work, ..) = h.s.split();
            crate::pass::keys::cold::list_act(hw, &mut work, ms, ui::menu::Act::ListJump);
        });
    }

    /// One console command that restarts the running acquisition: its page is on the glass before
    /// the scan.
    #[cfg(feature = "debug-cmds")]
    fn console_start_shows_the_page(cmd: &str) {
        let mut h = Harness::boot(drive_with(&[]));
        if cmd.starts_with("SCAL GAIN") {
            h.line(":FUNC SIN;:FUNC:FREQ 1003000;AMPL 2;OFFS 0;:CHAN ON");
            assert!(h.s.acq.app.gen_settings().on);
        }
        assert_page_before_scan(&mut h, cmd, &|h| {
            let reply = h.line(cmd);
            assert!(!reply.starts_with("ERR"), "{cmd}: {reply}");
        });
    }

    #[cfg(feature = "debug-cmds")]
    #[test]
    fn fwhost_console_acq_shows_the_page_before_a_scan() {
        console_start_shows_the_page("ACQ");
    }

    #[cfg(feature = "debug-cmds")]
    #[test]
    fn fwhost_console_fft_shows_the_page_before_a_scan() {
        console_start_shows_the_page("FFT 1 HANN 1 4 0 0 N 0 0 0 0 3853");
    }

    #[cfg(feature = "debug-cmds")]
    #[test]
    fn fwhost_console_take_run_depth_shows_the_page_before_a_scan() {
        console_start_shows_the_page("SHADOW DEPTH 8192");
    }

    #[cfg(feature = "debug-cmds")]
    #[test]
    fn fwhost_console_phase_scan_shows_the_page_before_a_scan() {
        console_start_shows_the_page("PHASE SCAN");
    }

    #[cfg(feature = "debug-cmds")]
    #[test]
    fn fwhost_console_scal_gain_shows_the_page_before_a_scan() {
        // a board that refuses the command starts nothing (`adc_link_tests`)
        if fpgamap::adc_side::GAIN_CELL == scope_core::fe::GainCell::AdcTrim {
            return;
        }
        console_start_shows_the_page("SCAL GAIN 1");
    }

    #[cfg(feature = "debug-cmds")]
    #[test]
    fn fwhost_console_scal_set_shows_the_page_before_a_scan() {
        console_start_shows_the_page("SCAL SET 1 9 MI 5");
    }

    /// The generator output is off after every image load; the note says so when it was on.
    #[cfg(feature = "debug-cmds")]
    #[test]
    fn fwhost_lost_lock_names_the_generator() {
        let mut h = Harness::boot(drive_with(&[]));
        h.line(GEN_SINE);
        set_lock_lost(&mut h, 1);
        assert_eq!(second(&mut h).0.as_deref(), Some("FPGA clock fault: restarted, generator off"));
        assert!(!h.s.acq.app.gen_settings().on);
    }

    /// A port reset that comes while a read-back compare holds the pass is answered inside the
    /// command, not after it (usb_io.rs `pass_drive_step` + poll, screen.rs `HeldUsb::serve`).
    #[cfg(feature = "debug-cmds")]
    #[test]
    fn fwhost_read_back_compares_answer_a_port_reset() {
        let mut h = Harness::boot(drive_with(&[]));
        let crate::State { hw, acq, ui, usb, files, power, pending, .. } = &mut h.s;
        let before = crate::usb::host::resets_answered();
        crate::usb::host::port_reset();
        let mut out = console::Line::new();
        let mut w = crate::pass::state::Work { acq, ui, usb, files, pending };
        crate::console_cmd::screen::console_screen(&mut out, ScreenCmd::Shot(0), hw, &mut w, power);
        let shot = crate::usb::host::resets_answered();

        let setup = *acq.app.acq_setup().as_ref().unwrap();
        let win = scope_core::window::Window::new(scope_core::window::Mode::Pass, 0, 300);
        acq.take_run.set_outcome(crate::take_run::Outcome::Spans {
            setup,
            win,
            gen: acq.acquire.engine.record().gen,
        });
        crate::usb::host::port_reset();
        let t = crate::pass::state::Pass { now: 0, ms: 0 };
        let mut w = crate::pass::state::Work { acq, ui, usb, files, pending };
        crate::console_cmd::take_run::console_take_run(
            &mut out,
            console::TakeRunCmd::Query,
            hw,
            &mut w,
            power,
            t,
        );
        let compare = crate::usb::host::resets_answered();
        assert_eq!((shot - before, compare - shot), (1, 1), "resets answered in SHOT?, SHADOW?");
    }

    /// `SHADOW` reads a record that stands still: a running scope refuses it, and the results of
    /// the last run stay.
    #[cfg(feature = "debug-cmds")]
    #[test]
    fn fwhost_shadow_on_a_running_scope_is_refused_and_keeps_the_results() {
        let mut h = Harness::boot(drive_with(&[]));
        assert!(h.line("SHADOW LOOP 0").starts_with("SHADOW LOOP off"));
        let acq = &mut h.s.acq;
        let spans = crate::take_run::Outcome::Spans {
            setup: *acq.app.acq_setup().as_ref().unwrap(),
            win: scope_core::window::Window::new(scope_core::window::Mode::Pass, 0, 300),
            gen: acq.acquire.engine.record().gen,
        };
        acq.take_run.set_outcome(spans);
        let reply = h.line("SHADOW");
        assert!(reply.starts_with("ERR SHADOW record not held"), "{reply}");
        assert!(matches!(h.s.acq.take_run.outcome(), crate::take_run::Outcome::Spans { .. }));
    }

    /// A requested redraw reaches the FPGA through the pass: every band pointed at once, its words
    /// pushed, then nothing more until the next request.
    #[test]
    fn fwhost_a_requested_redraw_uploads_every_band_once() {
        use fpgamap::glass::{BAND_WORDS, BANDS, display::OVERLAY_DATA_ADDR};
        let mut h = Harness::boot(drive_with(&[]));
        h.passes(100);
        h.s.ui.redraw.request();
        for (sweep, words) in [("requested", BANDS * BAND_WORDS), ("none", 0)] {
            h.s.hw.fpga.ungated().0.clear_log();
            h.passes(100);
            let fpga = &h.s.hw.fpga.ungated().0;
            assert_eq!(fpga.writes_to(OVERLAY_DATA_ADDR), words, "sweep {sweep}");
            let pointer = fpgamap::regs::OVERLAY_PTR.addr();
            let bands: Vec<u16> =
                fpga.writes().iter().filter(|w| w.0 == pointer).map(|w| w.1).collect();
            let mut each: Vec<u16> = (0..words).step_by(BAND_WORDS).map(|w| w as u16).collect();
            each.sort_unstable();
            let mut drawn = bands.clone();
            drawn.sort_unstable();
            assert_eq!(drawn, each, "sweep {sweep}: {bands:?}");
        }
    }

    /// A granted take goes through the pass to the glass: the record FIFO read by the DMA, then the
    /// trace rows written from its words.
    #[test]
    fn fwhost_a_granted_record_becomes_a_trace() {
        use fpgamap::regs;
        let mut h = Harness::boot(drive_with(&[]));
        let fpga = &mut h.s.hw.fpga.ungated().0;
        fpga.clear_log();
        for (reg, value) in [
            (regs::STATUS.addr(), regs::status::TAKE_READY),
            (regs::TAKE_LEN.addr(), 0x4000),
            (regs::RECORD_FIFO.dma_source(), 0x8080),
        ] {
            fpga.rows.answer(reg, value);
        }
        h.passes(20);
        let fpga = &h.s.hw.fpga.ungated().0;
        let ops = fpga.ops();
        let read = ops.iter().position(|op| *op == ('r', regs::RECORD_FIFO.dma_source()));
        let shown = ops.iter().position(|op| *op == ('w', regs::CMD_SPAN_SWAP.addr()));
        assert!(read.is_some() && read < shown, "FIFO read {read:?}, trace shown {shown:?}");
    }

    /// A panel key pressed at its pin (PC14 low) is scanned by the pass and changes the screen; a
    /// panel at rest does not.
    #[test]
    fn fwhost_a_pressed_panel_key_changes_the_screen() {
        const PC14: u16 = 1 << 14;
        let overlay = fpgamap::glass::display::OVERLAY_DATA_ADDR;
        let mut h = Harness::boot(drive_with(&[]));
        h.passes(100);
        for (levels, changes) in [(0xFFFF, false), (!PC14, true)] {
            h.s.hw.fpga.ungated().0.clear_log();
            h.s.hw.gpioc.host_set_levels(levels);
            h.passes(PASSES_PER_LINE);
            let words = h.s.hw.fpga.ungated().0.writes_to(overlay);
            assert_eq!(words != 0, changes, "levels {levels:04X}: {words} words");
        }
    }

    /// A menu that opens between two single setup queries leaves two records of different states;
    /// `SETUP ALL?` gives the three records of one state, each as its own query gives it.
    #[cfg(feature = "debug-cmds")]
    #[test]
    fn fwhost_setup_all_answers_three_records_of_one_state() {
        let mut h = Harness::boot(drive_with(&[]));
        h.passes(100);
        let single = |h: &mut Harness| ["SETUP?", "SETUP2?", "SETUP3?"].map(|q| h.line(q));
        let all = |h: &mut Harness| -> Vec<String> {
            h.line("SETUP ALL?").split_inclusive("\r\n").map(String::from).collect()
        };
        // `SETUP3` holds the run time in ms: the one word that moves without a state change
        let changed = |a: &str, b: &str| {
            let (wa, wb) = (a.split(' '), b.split(' '));
            let lone = wa.clone().count().abs_diff(wb.clone().count());
            lone + wa.zip(wb).filter(|(a, b)| a != b).count()
        };
        let closed = single(&mut h);
        let first = all(&mut h);
        h.line("KEY CH1");
        let open = single(&mut h);
        let second = all(&mut h);
        assert_ne!(closed[1], open[1], "the menu flag of SETUP2? did not change");
        assert!(changed(&closed[2], &open[2]) > 1, "the menu path of SETUP3? did not change");
        for (one, three) in [(&closed, &first), (&open, &second)] {
            assert_eq!(three.len(), 3, "{three:?}");
            assert_eq!(three[..2], one[..2]);
            assert!(three[2].starts_with("%SETUP3 "), "{three:?}");
            assert!(changed(&three[2], &one[2]) <= 1, "{} / {}", three[2], one[2]);
        }
    }

    /// The Mode key reaches the DMM screen and opens the link; after the next Mode key the leave
    /// plan runs to its end and the link closes.
    #[cfg(feature = "debug-cmds")]
    #[test]
    fn fwhost_the_mode_key_opens_and_closes_the_dmm_link() {
        const LEAVE_PASSES: u32 = (dmm::LEAVE_HOLD_MS + 1000) / PASS_MS;
        let mut h = Harness::boot(drive_with(&[]));
        assert!(!h.s.hw.dmm.is_open());
        h.line("KEY MODE");
        assert!(h.s.hw.dmm.is_open());
        assert_eq!(h.s.ui.dmm_ui.link(), dmm::Link::Starting);
        h.line("KEY MODE");
        assert_eq!(h.s.ui.dmm_ui.link(), dmm::Link::Off);
        h.passes(LEAVE_PASSES);
        assert!(!h.s.hw.dmm.is_open(), "the leave plan has ended");
        assert!(!h.s.hw.dmm.power(), "chip off");
    }

    /// A leave in the middle of the entry plan (inside its power wait) still ends with the chip
    /// off, and an entry right after the power went off waits for the off time.
    #[cfg(feature = "debug-cmds")]
    #[test]
    fn fwhost_a_leave_inside_the_dmm_entry_switches_the_chip_off() {
        let mut h = Harness::boot(drive_with(&[]));
        h.line("KEY MODE");
        assert!(h.s.hw.dmm.power() && h.s.hw.dmm.busy(), "entry plan in its power wait");
        h.line("KEY MODE"); // DMM -> GEN
        h.line("KEY MODE"); // GEN -> SCOPE
        let mut passes = 0;
        while h.s.hw.dmm.power() {
            h.passes(1);
            passes += 1;
            assert!(passes * PASS_MS <= dmm::LEAVE_HOLD_MS + 100, "chip still on");
        }
        let off_at = h.ms;
        h.line("KEY MODE");
        while !h.s.hw.dmm.power() {
            h.passes(1);
            assert!(h.ms - off_at <= u32::from(dmm::POWER_OFF_MS) + 100, "chip still off");
        }
        assert!(h.ms - off_at >= u32::from(dmm::POWER_OFF_MS) - PASS_MS, "real off time");
    }

    /// Keys pressed in the wait behind AUTO reach the chip after it, all of them. The Mode key does
    /// not wait.
    #[cfg(feature = "debug-cmds")]
    #[test]
    fn fwhost_dmm_keys_behind_auto_are_sent_after_its_wait() {
        let mut h = Harness::boot(drive_with(&[]));
        h.line("KEY MODE");
        h.passes(1000 / PASS_MS);
        h.s.ui.dmm_ui.frame_in(&[0x31, 0x3e, 0x9f, 0x0c, 0x01, 0x20, 0x00, 0xaa, 0x55]);
        let sent = |h: &Harness| h.s.hw.dmm.diag.tx_bytes;
        let before = sent(&h);
        // two lines and their passes end inside the wait, the third key comes in it too
        const { assert!(2 * PASSES_PER_LINE * PASS_MS + 50 < dmm::AUTO_WAIT_MS as u32) };
        h.line("KEY AUTO");
        assert_eq!(sent(&h), before + 1, "AUTO goes out at once");
        h.line("KEY MEASURE");
        assert_eq!(sent(&h), before + 1, "RANGE waits");
        h.line("KEY MEASURE");
        h.passes(200 / PASS_MS);
        assert_eq!(sent(&h), before + 3, "both RANGE presses");
        h.line("KEY AUTO");
        h.line("KEY MODE");
        assert_eq!(h.s.hw.dmm.running_plan(), dmm::leave_plan());
    }

    /// Three rounds through the modes without a wait, then an entry: the chip keeps its power
    /// throughout, no leave switches it off later, and the meter measures.
    #[cfg(feature = "debug-cmds")]
    #[test]
    fn fwhost_fast_dmm_rounds_end_powered_and_measuring() {
        let mut h = Harness::boot(drive_with(&[]));
        for _ in 0..3 {
            for _ in 0..3 {
                h.line("KEY MODE"); // SCOPE -> DMM -> GEN -> SCOPE
                assert!(h.s.hw.dmm.power(), "no power gap");
            }
        }
        h.line("KEY MODE");
        for _ in 0..2 * dmm::LEAVE_HOLD_MS / PASS_MS {
            h.passes(1);
            assert!(h.s.hw.dmm.power(), "a leave of the rounds before switched the chip off");
        }
        assert!(h.s.hw.dmm.is_open() && !h.s.hw.dmm.busy(), "entry plan done");
        h.s.ui.dmm_ui.frame_in(&[0x31, 0x3e, 0x9f, 0x0c, 0x01, 0x20, 0x00, 0xaa, 0x55]);
        assert!(matches!(h.s.ui.dmm_ui.meter(), dmm::Meter::Measuring(_)));
    }

    /// The `%DMM` record the harness's `DMM?` reply writes: link Starting after the Mode key, four
    /// kept frames, newest first: two 9-byte meter frames, a short one, an empty one. The PC
    /// decoder's selftest pins the same line.
    #[cfg(feature = "debug-cmds")]
    #[test]
    fn fwhost_dmm_query_record() {
        let mut h = Harness::boot(drive_with(&[]));
        h.line("KEY MODE");
        let d = &mut h.s.hw.dmm.diag;
        // slot i holds frame number i (keep_raw: slot = frames % RAW_KEEP)
        let frames: [(&[u8], u32); 4] = [
            (&[], 700),
            (&[0x55, 0x0a], 800),
            (&[0x31, 0x00, 0x01, 0x0c, 0x01, 0x20, 0x00, 0xaa, 0x55], 900),
            (&[0x31, 0x3e, 0x9f, 0x0c, 0x01, 0x20, 0x00, 0xaa, 0x55], 950),
        ];
        for (i, (p, ms)) in frames.into_iter().enumerate() {
            d.raw[i][..p.len()].copy_from_slice(p);
            d.raw_len[i] = p.len() as u8;
            d.raw_ms[i] = ms;
        }
        d.frames = 4;
        d.bytes = 29;
        let reply = h.line("DMM?");
        let head = "%DMM 1 1 Starting 1 1d 4 ";
        let tail =
            " 2 0 0 3b6 9 31 3e 9f c 1 20 0 aa 55 384 9 31 0 1 c 1 20 0 aa 55 320 2 55 a 2bc 0";
        // the ms of the line is the harness clock: its value is not pinned, it is one hex word
        let middle = reply
            .trim_end()
            .strip_prefix(head)
            .and_then(|rest| rest.strip_suffix(tail))
            .unwrap_or_else(|| panic!("{reply:?}"));
        assert!(!middle.is_empty() && middle.bytes().all(|b| b.is_ascii_hexdigit()), "{reply:?}");
    }

    /// The USBTMC interface's bulk endpoint, IN and OUT (the first class of `init_usb`).
    const TMC_ENDPOINT: usize = 1;

    /// `*IDN?` as the PC sends it: the message out, the request for the reply, the reply in. It
    /// equals the console's answer.
    fn usbtmc_identification(h: &mut Harness) {
        const HEADER: usize = 12;
        // USBTMC 1.0 table 1 to 4: MsgID, bTag, its inverse, 0, TransferSize, EOM
        let mut query = Vec::from([1, 1, !1, 0, 6, 0, 0, 0, 1, 0, 0, 0]);
        query.extend(b"*IDN?\n\0\0");
        assert_eq!(usb::host::send(TMC_ENDPOINT, &query), Handshake::Ack);
        h.pass();
        let request = [2, 2, !2, 0, 0, 2, 0, 0, 0, 0, 0, 0];
        assert_eq!(usb::host::send(TMC_ENDPOINT, &request), Handshake::Ack);
        let mut reply = Vec::new();
        for _ in 0..PASSES_PER_LINE {
            h.pass();
            if let Handshake::Data(packet) = usb::host::receive(TMC_ENDPOINT) {
                reply.extend(packet);
            }
        }
        let console = h.line("*IDN?");
        assert_eq!(reply[..4], [2, 2, !2, 0]);
        let length = u32::from_le_bytes([reply[4], reply[5], reply[6], reply[7]]) as usize;
        let text = core::str::from_utf8(&reply[HEADER..HEADER + length]).unwrap();
        assert!(!text.trim().is_empty() && text.trim() == console.trim(), "{text:?} {console:?}");
    }

    #[cfg(feature = "debug-cmds")]
    #[test]
    fn fwhost_a_usbtmc_query_is_answered() {
        usbtmc_identification(&mut Harness::boot(drive_with(&[])));
    }

    /// The mass-storage interface's bulk endpoint, IN and OUT (the last class of `init_usb`).
    const DRIVE_ENDPOINT: usize = 5;
    /// Passes the PC waits for a block of the drive.
    const DRIVE_PASSES_MAX: u32 = 200;

    /// READ(10) of the drive's block `lba` as the PC sends it: the command, the data, a good
    /// status.
    fn usb_drive_block(h: &mut Harness, lba: u8) -> Vec<u8> {
        const SECTOR: usize = drive_flash::SECTOR_SIZE;
        const STATUS_BYTES: usize = 13;
        // USB Mass Storage Bulk-Only 1.0: signature, tag, length, direction IN, LUN, command bytes
        let mut command = Vec::from(*b"USBC\x01\0\0\0");
        command.extend((SECTOR as u32).to_le_bytes());
        command.extend([0x80, 0, 10, 0x28, 0, 0, 0, 0, lba, 0, 0, 1, 0]);
        command.resize(31, 0);
        assert_eq!(usb::host::send(DRIVE_ENDPOINT, &command), Handshake::Ack);
        let mut reply = Vec::new();
        for _ in 0..DRIVE_PASSES_MAX {
            h.pass();
            if let Handshake::Data(packet) = usb::host::receive(DRIVE_ENDPOINT) {
                reply.extend(packet);
            }
            if reply.len() >= SECTOR + STATUS_BYTES {
                break;
            }
        }
        let status = reply.split_off(SECTOR.min(reply.len()));
        assert_eq!(status, b"USBS\x01\0\0\0\0\0\0\0\0", "after {} data bytes", reply.len());
        reply
    }

    /// The restore image has no scope function: every row but the ones that identify it reads 0 and
    /// no write takes effect. The scope still answers the PC, which gives it another image: a main
    /// loop that waits for a row of this image would leave a scope that only a power-off frees.
    #[cfg(feature = "debug-cmds")]
    #[test]
    fn fwhost_the_scope_answers_the_pc_on_the_restore_image() {
        use fpgamap::regs::{BUILD, FPGA_READY, IMAGE_ID, IMAGE_ID_V3, MAP_REV, RESTORE_MAP_REV};
        let rows = [
            (FPGA_READY.addr(), 1),
            (IMAGE_ID.addr(), IMAGE_ID_V3),
            (MAP_REV.addr(), RESTORE_MAP_REV),
            (BUILD.addr(), 0x1221),
        ];
        let mut h = Harness::boot_changed(drive_with(&[]), None, RESTORE_MAP_REV, |hw| {
            let image = RegFile::with(Answers::new(&rows));
            hw.fpga = crate::Fpga::new(HostFpga(
                image,
                Load::default(),
                None,
                None,
                #[cfg(feature = "cosim")]
                None,
            ));
        });
        h.attach();
        h.passes(PASSES_PER_LINE);
        let image = h.line("FPGA?");
        assert!(image.split_whitespace().any(|word| word == "restore"), "{image:?}");
        let error = h.line(":SYST:ERR?");
        assert_eq!(error.trim(), "-310,\"System error;FPGA image restore, build 1221\"");
        usbtmc_identification(&mut h);
        let block = usb_drive_block(&mut h, 0);
        assert!(block == drive_flash::host::image()[..drive_flash::SECTOR_SIZE], "drive block 0");
        assert_eq!(h.line("RAMLOAD 1").trim(), "RAMLOAD ok");
        // the end of the take restarts the scope: the host double of the reset panics
        let end = catch_unwind(AssertUnwindSafe(|| h.line("RAMLOADX")));
        assert_eq!(end.expect_err("no restart").downcast_ref::<&str>(), Some(&"restart"));
        assert_eq!(String::from_utf8_lossy(&h.heard).trim(), "RAMLOADX ok");
    }

    /// The second packet of a refused transfer arrives while the scope still reads the first one:
    /// it goes with its transfer, however soon the PC clears the halt.
    #[cfg(feature = "debug-cmds")]
    #[test]
    fn fwhost_a_query_after_a_refused_usbtmc_transfer_is_answered() {
        for passes_before_clear in [0, 1, 3] {
            let mut h = Harness::boot(drive_with(&[]));
            assert_eq!(usb::host::send(TMC_ENDPOINT, &[0xFF; 64]), Handshake::Ack);
            usb::host::send_repeated(TMC_ENDPOINT, &[0xFF; 64]);
            h.pass();
            assert_eq!(usb::host::send(TMC_ENDPOINT, &[0xFF; 64]), Handshake::Stall);
            h.passes(passes_before_clear);
            assert_eq!(usb::host::clear_out_halt(TMC_ENDPOINT), Handshake::Ack);
            h.pass();
            assert_eq!(usb::host::receive(0), Handshake::Data(Vec::new()));
            h.pass();
            usbtmc_identification(&mut h);
        }
    }

    /// `S1CRC?` answers a range inside the chip and refuses one that ends beyond it:
    /// a CRC over bytes the chip does not have must not look like a valid reply.
    #[test]
    fn fwhost_s1crc_refuses_a_range_past_the_chip_end() {
        let mut h = Harness::boot(drive_with(&[]));
        let zeros = crc32::crc32(0, &[0; 256]);
        assert_eq!(h.line("S1CRC? 1FFF00 100").trim(), format!("%S1CRC {zeros:x}"));
        assert_eq!(h.line("S1CRC? 200000 0").trim(), "%S1CRC 0");
        assert_eq!(h.line("S1CRC? 1FFF00 101").trim(), "ERR end > 200000");
        assert_eq!(h.line("S1CRC? 200000 1").trim(), "ERR end > 200000");
        assert_eq!(h.line("S1CRC? FFFFFFFF 2").trim(), "ERR end > 200000");
        assert_eq!(h.line("S1CRC? 0 400001").trim(), "ERR len > 400000", "the old refusal");
    }

    /// With the image state `Missing` the FPGA may be loading itself from its flash: a read by the
    /// scope would disturb that load, so both commands refuse.
    #[test]
    fn fwhost_the_fpga_flash_is_not_read_while_no_image_answers() {
        let mut h = Harness::boot(drive_with(&[]));
        assert!(h.line("S1ID?").starts_with("%S1ID "));
        assert!(h.line("S1CRC? 0 100").starts_with("%S1CRC "));
        h.s.hw.fpga.ungated().0.rows.answer(fpgamap::regs::FPGA_READY.addr(), 0);
        h.s.ui.image = fpgamap::image::Loaded::read(&mut h.s.hw.fpga);
        assert_eq!(h.s.ui.image.state(), fpgamap::image::ImageState::Missing);
        for command in ["S1ID?", "S1CRC? 0 100"] {
            assert_eq!(h.line(command).trim(), "ERR no image answers", "{command}");
        }
    }

    /// 0x4A = 0 (never lost, or an image without the row): two reads per second, no write, no
    /// reload, no note. An image of another map: 0x4A is not even read.
    #[test]
    fn fwhost_no_lost_lock_changes_nothing() {
        let lock_lost = fpgamap::regs::PLL_LOCK_LOST.addr();
        let mut h = Harness::boot(drive_with(&[]));
        // the test drive's TABLE.BIN differs: its boot note is not what is looked at here
        h.s.ui.note.clear();
        let (note, loads, _) = second(&mut h);
        assert_eq!((note, loads, h.s.hw.fpga.ungated().0.reads_of(lock_lost)), (None, 0, 2));
        h.s.ui.image = fpgamap::image::Loaded::judge(1, 0x53C3, None, None);
        set_lock_lost(&mut h, 1);
        let (note, loads, _) = second(&mut h);
        assert_eq!((note, loads, h.s.hw.fpga.ungated().0.reads_of(lock_lost)), (None, 0, 0));
    }

    /// While the PC writes files to the drive, a changed setting is not written; it is written
    /// `DEBOUNCE_MS` after the PC's last block (settings_io.rs `poll`; `quiet` runs before it in
    /// the same pass and must leave it the block count).
    #[cfg(feature = "debug-cmds")]
    #[test]
    fn fwhost_settings_save_waits_for_host_writes() {
        let mut h = Harness::boot(drive_with(&[]));
        let half_second = 500 / PASS_MS;
        h.passes(2 * crate::settings_io::DEBOUNCE_MS / PASS_MS);
        let before = h.s.files.saver.writes;
        h.line(":CH1:COUPling AC");
        for _ in 0..20 {
            h.s.usb.disk.count_host_write();
            h.passes(half_second);
            assert_eq!(h.s.files.saver.writes, before, "settings written between two host blocks");
        }
        h.passes(2 * crate::settings_io::DEBOUNCE_MS / PASS_MS);
        assert_eq!(h.s.files.saver.writes, before + 1, "settings written once the host is quiet");
    }

    /// A stored trigger qualifier is back after a power-off with an FPGA image that has it (map
    /// 4.2); with an image without it (map 4.1) the unit starts with it Off and refuses it.
    #[test]
    fn fwhost_boot_keeps_a_stored_qualifier_only_on_an_image_that_has_it() {
        const QUERY: &str = ":TRIGger:QUALifier?";
        let mut h = Harness::boot(drive_with(&[]));
        h.passes(2 * crate::settings_io::DEBOUNCE_MS / PASS_MS);
        assert!(h.line(QUERY).contains("OFF"));
        h.line(":TRIGger:QUALifier LOW");
        h.passes(2 * crate::settings_io::DEBOUNCE_MS / PASS_MS);
        let drive = drive_flash::host::image();
        for (map_rev, kept) in [(0x0402, "LOW"), (0x0401, "OFF")] {
            let mut h = Harness::boot_on(drive.clone(), map_rev);
            assert_eq!(h.s.ui.image.id_rev().map_rev, map_rev);
            let reply = h.line(QUERY);
            assert!(reply.contains(kept), "map {map_rev:#06x}: {reply}");
            h.line(":TRIGger:QUALifier HIGH");
            let (reply, set) = (h.line(QUERY), if kept == "OFF" { "OFF" } else { "HIGH" });
            assert!(reply.contains(set), "map {map_rev:#06x} after a set: {reply}");
        }
    }

    /// The harness as a console on stdin / stdout for the unit's ETS / generator script `--host`
    /// (its transport; the script's own judge code reads the replies). Drive = the typekey drive
    /// (ARB1.CSV only). Protocol: `FWHOST ready ..` once after boot; per stdin line one
    /// `FWHOST> <reply>` line (line ends inside a reply -> ` | `); `@passes <n>` = n harness passes
    /// without a line (the script's sleeps). An unrouted line panics: the script sees the end of
    /// stdout.
    #[test]
    #[ignore = "stdin-driven: run by the unit's ETS / generator script --host"]
    fn fwhost_stdio() {
        use std::io::BufRead;
        let mut h = Harness::boot(drive_with(&[("ARB1.CSV", ARB1)]));
        std::println!("FWHOST ready pass_ms {PASS_MS} passes_per_line {PASSES_PER_LINE}");
        for line in std::io::stdin().lock().lines() {
            let line = line.expect("stdin");
            let reply = match line.strip_prefix("@passes ") {
                Some(n) => {
                    h.passes(n.trim().parse().expect("@passes <n>"));
                    String::from("ok")
                }
                None => h.line(&line),
            };
            std::println!(
                "FWHOST> {}",
                reply.trim_end().replace("\r\n", " | ").replace('\n', " | ")
            );
        }
    }
}

/// The critical section of the host test binary (cortex-m's single-core impl exists on the target
/// only): one process-wide re-entrant lock. Restore state = the type cortex-m's feature selected
/// (its Default = the "outermost" value).
struct HostCs;
critical_section::set_impl!(HostCs);
// static: static-lifetime: the MutexGuard<'static> kept in CS_GUARD borrows this lock
static CS_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
std::thread_local!(static CS_DEPTH: core::cell::Cell<u32> = const { core::cell::Cell::new(0) });
std::thread_local!(static CS_GUARD: core::cell::RefCell<Option<std::sync::MutexGuard<'static, ()>>> = const { core::cell::RefCell::new(None) });
// SAFETY: acquire / release pair per thread; the outermost acquire holds the process lock until its
// release.
unsafe impl critical_section::Impl for HostCs {
    unsafe fn acquire() -> critical_section::RawRestoreState {
        if CS_DEPTH.with(|d| d.replace(d.get() + 1)) == 0 {
            let g = CS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            CS_GUARD.with(|s| *s.borrow_mut() = Some(g));
        }
        Default::default()
    }
    unsafe fn release(_: critical_section::RawRestoreState) {
        if CS_DEPTH.with(|d| {
            d.set(d.get() - 1);
            d.get()
        }) == 0
        {
            CS_GUARD.with(|s| *s.borrow_mut() = None);
        }
    }
}
