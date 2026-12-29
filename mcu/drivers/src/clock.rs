//! The clock driver: `Clock` reads the DWT cycle counter (120 MHz, wraps every 35.8 s; the time
//! base of every wait, pass statistic and the uptime) and reloads the free watchdog (`kick`; it is
//! started by `power::start_watchdog`, except under a debugger, and cannot be stopped). `Clock` is
//! a zero-size `Copy` handle; `new` consumes FWDGT. `setup_120mhz` sets 120 MHz from the external
//! crystal in the order of the GD32F30x firmware library (HXTAL / 2 x 20 into the PLL, LDO in
//! high-driver mode before the PLL switch).
//! The crystal is 12 MHz: USB enumerates on the unit, and it needs the 48 MHz this set-up
//! derives from the crystal.
use gd32f3::gd32f303 as pac;

// Bus frequencies: used by the drivers.
pub const SYSCLK_HZ: u32 = 120_000_000;
pub const APB1_HZ: u32 = SYSCLK_HZ / 2;

/// FWDGT reload key (GD32F30x manual, FWDGT_CTL CMD): restarts the countdown.
#[cfg(not(feature = "test-support"))]
const FWDGT_KEY_RELOAD: u16 = 0xAAAA;
/// Cycle counter ticks per millisecond.
pub const CYCLES_PER_MS: u32 = SYSCLK_HZ / 1000;
/// Cycle counter ticks per microsecond.
pub const CYCLES_PER_US: u32 = SYSCLK_HZ / 1_000_000;

#[derive(Clone, Copy)]
pub struct Clock(());

impl Clock {
    /// Takes the watchdog peripheral (the bootloader or `main` started it; it cannot be stopped).
    /// The cycle counter reads 0 until `start_counter`.
    #[inline]
    pub fn new(_fwdgt: pac::FWDGT) -> Clock {
        Clock(())
    }

    /// Enables the DWT cycle counter (trace on, counter on).
    #[inline]
    pub fn start_counter(&self, cp: &mut cortex_m::Peripherals) {
        cp.DCB.enable_trace();
        cp.DWT.enable_cycle_counter();
    }

    /// The cycle counter (120 MHz, wraps every 35.8 s: compare only with `wrapping_sub`).
    #[inline(always)]
    pub fn now_cycles(&self) -> u32 {
        #[cfg(not(feature = "test-support"))]
        return cortex_m::peripheral::DWT::cycle_count();
        #[cfg(feature = "test-support")]
        return host::cycles();
    }

    /// Microseconds since `start` (a `now_cycles` value; valid for spans below one wrap).
    #[inline(always)]
    pub fn us_since(&self, start: u32) -> u32 {
        self.now_cycles().wrapping_sub(start) / CYCLES_PER_US
    }

    /// Busy wait of `us` microseconds on the cycle counter (display read-back waits).
    #[inline]
    pub fn wait_us(&self, us: u32) {
        let start = self.now_cycles();
        let cycles = us * CYCLES_PER_US;
        while self.now_cycles().wrapping_sub(start) < cycles {}
    }

    /// The cycle counter as a plain function (for code that must not depend on the fw:
    /// `fpgamap::take_run::TakeRunner`).
    #[inline]
    pub fn now_cycles_fn(&self) -> fn() -> u32 {
        #[cfg(not(feature = "test-support"))]
        return cortex_m::peripheral::DWT::cycle_count;
        #[cfg(feature = "test-support")]
        return host::cycles;
    }

    /// Reloads the watchdog: every app loop and wait must call this at least once per ~19 s.
    #[inline(always)]
    pub fn kick(&self) {
        // SAFETY: FWDGT_CTL is write-only; a reload key write has no other effect and cannot race a
        // read-modify-write.
        #[cfg(not(feature = "test-support"))]
        unsafe {
            (*pac::FWDGT::ptr()).ctl.write(|w| w.cmd().bits(FWDGT_KEY_RELOAD));
        };
    }
}

const SCS_IRC8M: u8 = 0b00;
const SCS_PLL: u8 = 0b10;
const AHB_DIV1: u8 = 0b0000;
const AHB_DIV2: u8 = 0b1000;
const APB_DIV1: u8 = 0b000;
const APB_DIV2: u8 = 0b100;
/// PLLMF = 0b10011 = x20 (GD32F30x: 0b10000 = x17 upwards); split over three CFG0 fields.
const PLLMF_LOW4: u8 = 0b0011;
const PLLMF_BIT4: bool = true;
const PLLMF_BIT5: bool = false;
const LDO_VOLTAGE_HIGH: u8 = 0b11;

/// Bounded wait: when the crystal does not start we give up and stay on IRC8M, so the app keeps
/// running (watchdog kicked, power held) and can report it.
const STARTUP_POLLS: u32 = 0x1_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClockError {
    CrystalDidNotStart,
    /// Or its lock flag stayed set after the PLL was switched off.
    PllDidNotLock,
    HighDriverNotReady,
    Irc8mDidNotStart,
    SwitchToIrc8mFailed,
    SwitchToPllFailed,
}

#[inline]
fn wait_until(mut ready: impl FnMut() -> bool) -> bool {
    for _ in 0..STARTUP_POLLS {
        if ready() {
            return true;
        }
    }
    false
}

/// Switch to 120 MHz. On error after the IRC8M switch the system runs on IRC8M (8 MHz) with AHB /1;
/// on Irc8mDidNotStart / SwitchToIrc8mFailed the previous clock source stays (AHB may be /2).
#[inline]
pub fn setup_120mhz(rcu: &pac::RCU, pmu: &pac::PMU) -> Result<(), ClockError> {
    // The bootloader may already run on the PLL: go back to IRC8M before touching the PLL.
    // AHB /2 first (library order: avoids a supply dip when the clock steps down and up).
    rcu.ctl.modify(|_, w| w.irc8men().set_bit());
    if !wait_until(|| rcu.ctl.read().irc8mstb().bit_is_set()) {
        return Err(ClockError::Irc8mDidNotStart);
    }
    // SAFETY: `bits` writes a raw field value: AHB_DIV2 = 0b1000 is a constant of this file and
    // fits the 4-bit AHBPSC field.
    rcu.cfg0.modify(|_, w| unsafe { w.ahbpsc().bits(AHB_DIV2) });
    // SAFETY: SCS_IRC8M = 0b00 is a constant of this file and fits the 2-bit SCS field.
    rcu.cfg0.modify(|_, w| unsafe { w.scs().bits(SCS_IRC8M) });
    if !wait_until(|| rcu.cfg0.read().scss().bits() == SCS_IRC8M) {
        return Err(ClockError::SwitchToIrc8mFailed);
    }
    // SAFETY: AHB_DIV1 = 0b0000 is a constant of this file and fits the 4-bit AHBPSC field.
    rcu.cfg0.modify(|_, w| unsafe { w.ahbpsc().bits(AHB_DIV1) });
    rcu.ctl.modify(|_, w| w.pllen().clear_bit());
    // Until the flag of the old lock is gone, the lock wait below would take it for the new one.
    if !wait_until(|| rcu.ctl.read().pllstb().bit_is_clear()) {
        return Err(ClockError::PllDidNotLock);
    }

    rcu.ctl.modify(|_, w| w.hxtalen().set_bit());
    if !wait_until(|| rcu.ctl.read().hxtalstb().bit_is_set()) {
        return Err(ClockError::CrystalDidNotStart);
    }

    rcu.apb1en.modify(|_, w| w.pmuen().set_bit());
    // SAFETY: LDO_VOLTAGE_HIGH = 0b11 is a constant of this file and fits the 2-bit LDOVS field.
    pmu.ctl.modify(|_, w| unsafe { w.ldovs().bits(LDO_VOLTAGE_HIGH) });

    // SAFETY: every value is a constant of this file within the width of its field (AHB_DIV1,
    // APB_DIV1, APB_DIV2, PLLMF_LOW4).
    rcu.cfg0.modify(|_, w| unsafe {
        w.ahbpsc()
            .bits(AHB_DIV1)
            .apb2psc()
            .bits(APB_DIV1)
            .apb1psc()
            .bits(APB_DIV2)
            .pllsel()
            .set_bit() // PLL source = HXTAL
            .predv0()
            .set_bit() // HXTAL / 2 into the PLL
            .pllmf_3_0()
            .bits(PLLMF_LOW4)
            .pllmf_4()
            .bit(PLLMF_BIT4)
            .pllmf_5()
            .bit(PLLMF_BIT5)
    });
    rcu.ctl.modify(|_, w| w.pllen().set_bit());
    if !wait_until(|| rcu.ctl.read().pllstb().bit_is_set()) {
        return Err(ClockError::PllDidNotLock);
    }

    // 120 MHz needs the high-driver mode of the core supply.
    pmu.ctl.modify(|_, w| w.hden().set_bit());
    if !wait_until(|| pmu.cs.read().hdrf().bit_is_set()) {
        return Err(ClockError::HighDriverNotReady);
    }
    pmu.ctl.modify(|_, w| w.hds().set_bit());
    if !wait_until(|| pmu.cs.read().hdsrf().bit_is_set()) {
        return Err(ClockError::HighDriverNotReady);
    }

    // SAFETY: SCS_PLL = 0b10 is a constant of this file and fits the 2-bit SCS field; the PLL is
    // locked (waited for above).
    rcu.cfg0.modify(|_, w| unsafe { w.scs().bits(SCS_PLL) });
    if !wait_until(|| rcu.cfg0.read().scss().bits() == SCS_PLL) {
        return Err(ClockError::SwitchToPllFailed);
    }
    Ok(())
}

/// USBDPSC[2:0] = 0b010: PLL clock / 2.5 (120 MHz -> 48 MHz).
const USBDPSC_DIV2_5_LOW_BITS: u8 = 0b10;

/// The USBD clock prescaler must be set while the USBD clock is still off, then the clock is
/// enabled and the block reset. Read-modify-writes of the RCU: the caller keeps interrupt handlers
/// that touch it away (app: a critical section; the bootloader enables none).
pub fn enable_usb_clock() {
    // SAFETY: a shared reference to the fixed RCU register block, always valid (single core).
    let rcu = unsafe { &*pac::RCU::ptr() };
    // SAFETY: USBDPSC_DIV2_5_LOW_BITS fits the 2-bit USBDPSC[1:0] field.
    rcu.cfg0.modify(|_, w| unsafe {
        w.usbdpsc_1_0().bits(USBDPSC_DIV2_5_LOW_BITS).usbdpsc_2().clear_bit()
    });
    rcu.apb1en.modify(|_, w| w.usbden().set_bit());
    rcu.apb1rst.modify(|_, w| w.usbdrst().set_bit());
    rcu.apb1rst.modify(|_, w| w.usbdrst().clear_bit());
}

/// Analog transceiver start-up time after the power-down bit is cleared (>= 1 us; 2 us are used).
pub fn usb_startup_delay() {
    cortex_m::asm::delay(2 * CYCLES_PER_US);
}

/// Host test double (console_cmd/host_harness.rs): the DWT counter is a per-thread value the
/// harness sets (`set_ms`); every read advances it by 1 us so a busy wait ends; the watchdog kick
/// does nothing. After `follow` the time is that of a simulation: the reads and `set_ms` move it.
#[cfg(feature = "test-support")]
pub mod host {
    use std::cell::Cell;
    /// A simulation that holds the time: ns since its start, and a wait.
    #[derive(Clone, Copy)]
    pub struct Source {
        pub now_ns: fn() -> u64,
        pub advance_ns: fn(u64),
    }
    impl Source {
        /// 120 cycles = 1000 ns; the counter wraps as the DWT does.
        fn cycles(self) -> u32 {
            ((self.now_ns)() * u64::from(super::CYCLES_PER_US) / 1000) as u32
        }
    }
    std::thread_local! {
        static CYCLES: Cell<u32> = const { Cell::new(0) };
        static SOURCE: Cell<Option<Source>> = const { Cell::new(None) };
    }
    /// From now on the time of this thread is `source`'s.
    pub fn follow(source: Source) {
        SOURCE.set(Some(source));
    }
    pub fn cycles() -> u32 {
        if let Some(source) = SOURCE.get() {
            let v = source.cycles();
            (source.advance_ns)(1000);
            return v;
        }
        CYCLES.with(|c| {
            let v = c.get();
            c.set(v.wrapping_add(super::CYCLES_PER_US));
            v
        })
    }
    /// The counter without the step of a read.
    pub fn peek() -> u32 {
        SOURCE.get().map_or_else(|| CYCLES.with(Cell::get), Source::cycles)
    }
    /// A followed simulation runs up to `ms` after its start; it never goes back.
    pub fn set_ms(ms: u32) {
        if let Some(source) = SOURCE.get() {
            let end_ns = u64::from(ms) * 1_000_000;
            (source.advance_ns)(end_ns.saturating_sub((source.now_ns)()));
        }
        CYCLES.with(|c| c.set(ms.wrapping_mul(super::CYCLES_PER_MS)));
    }
    pub fn clock() -> super::Clock {
        super::Clock(())
    }
}
