//! SPI1 bus gate: the MCU cannot
//! reset, hold or tri-state the FPGA, and an FPGA without a configured image (reg 0x49 != 1) may still drive the
//! configuration flash bus (PB12 CS, PB13 SCK, PB15 MOSI). So no erase/program starts unless
//! - reg 0x49 reads 1 for READY_READS (= image::STABLE = 20) reads in a row (a configured image leaves SPI1 alone), or
//! - the bus, sampled with the pins as floating inputs for at least QUIET_MS, shows PB12 high on every sample (no
//!   PB12 edge) and zero PB13 edges.
//! Otherwise `write_gate` returns `Busy` (console `S1E ERR bus busy ...` / `S1W ERR bus busy ...`).
//! Pure logic: the fw (spi1_flash.rs) supplies
//! the time source (DWT cycles), the pin levels (GPIOB ISTAT) and the 0x49 reads.
//! Sampled counts are lower bounds: an SCK faster than half the sample rate aliases, but a running clock still shows
//! edges (n = samples, so the rate is n / ms).

use core::fmt;

/// The bus pins of the gate. The value is the pin's bit in the level word handed to `sample` and its
/// place in `BusStats::pins` and in the reply text.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Pin {
    Cs,
    Sck,
    Mosi,
}

impl Pin {
    pub const ALL: [Pin; 3] = [Pin::Cs, Pin::Sck, Pin::Mosi];

    /// The level word with this pin at `high`, the others low.
    #[inline(always)] // the sample loop of the fw reads the pins through it
    pub const fn level(self, high: bool) -> u8 {
        (high as u8) << self as u8
    }

    #[inline(always)] // in the sample loop
    const fn is_high(self, levels: u8) -> bool {
        levels & self.level(true) != 0
    }

    /// The pin name in the reply text.
    const fn name(self) -> &'static str {
        match self {
            Pin::Cs => "PB12",
            Pin::Sck => "PB13",
            Pin::Mosi => "PB15",
        }
    }
}

/// Consecutive 0x49 == 1 reads that clear a write (the image-up count of `image::reload`).
pub const READY_READS: u32 = crate::image::STABLE;
/// Shortest quiet sample that clears a write when 0x49 is not 1.
pub const QUIET_MS: u32 = 50;

/// One pin over a sample run. (Debug only in tests: a derived Debug landed in the fast-flash zone of the fw.)
#[derive(Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(test, derive(Debug))]
pub struct PinStats {
    /// Level at the first / last sample.
    pub first: bool,
    pub last: bool,
    /// Level changes between two consecutive samples.
    pub edges: u32,
}

/// The result of one sample run.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(test, derive(Debug))]
pub struct BusStats {
    /// In the order of `Pin` (`pin`).
    pub pins: [PinStats; 3],
    pub samples: u32,
    /// Time from the first to the last sample (ticks).
    pub ticks: u32,
    /// Longest idle gap (ticks): the longest stretch of samples with PB12 high and no PB13 edge.
    pub gap: u32,
    pub ticks_per_ms: u32,
}

impl BusStats {
    pub const fn pin(&self, pin: Pin) -> &PinStats {
        &self.pins[pin as usize]
    }

    /// Quiet verdict: sampled >= QUIET_MS, PB12 high on every sample, no PB13 edge.
    // Cold (console S1E / S1W only): own section, out of the fast-flash hot zone (fw memory.x).
    #[inline(never)]
    pub fn quiet(&self) -> bool {
        let cs = self.pin(Pin::Cs);
        self.samples > 0
            && self.ticks >= QUIET_MS.saturating_mul(self.ticks_per_ms)
            && cs.first
            && cs.edges == 0
            && self.pin(Pin::Sck).edges == 0
    }

    fn us(&self, ticks: u32) -> u32 {
        let per_us = (self.ticks_per_ms / 1000).max(1);
        ticks / per_us
    }
}

/// `us <n> n <samples> PB12 <first>><last> e <edges> PB13 ... PB15 ... gap_us <n>` (the body of the `bus busy` reply).
impl fmt::Display for BusStats {
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "us {} n {}", self.us(self.ticks), self.samples)?;
        for (pin, p) in Pin::ALL.iter().zip(self.pins.iter()) {
            write!(
                f,
                " {} {}>{} e {}",
                pin.name(),
                u32::from(p.first),
                u32::from(p.last),
                p.edges
            )?;
        }
        write!(f, " gap_us {}", self.us(self.gap))
    }
}

/// Sample the levels for `ms` milliseconds. `now` = a free-running u32 tick counter (wraps; `ticks_per_ms` ticks per
/// ms), `levels` = the level word (`Pin::level`), `kick` is called about once per ms (watchdog). At
/// least one sample is taken; the run ends at the first sample at or after `ms`.
// Cold (console S1E / S1W only): own section, out of the fast-flash hot zone (fw memory.x).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn sample(
    ms: u32,
    ticks_per_ms: u32,
    mut now: impl FnMut() -> u32,
    mut levels: impl FnMut() -> u8,
    mut kick: impl FnMut(),
) -> BusStats {
    let duration = ms.saturating_mul(ticks_per_ms);
    let start = now();
    let mut prev = levels();
    let mut s = BusStats { samples: 1, ticks_per_ms, ..BusStats::default() };
    for (pin, p) in Pin::ALL.iter().zip(s.pins.iter_mut()) {
        p.first = pin.is_high(prev);
    }
    // start of the current idle stretch (ticks since `start`), None while PB12 is low
    let mut idle_from = Pin::Cs.is_high(prev).then_some(0u32);
    let mut next_kick = ticks_per_ms;
    loop {
        let t = now().wrapping_sub(start);
        let l = levels();
        s.samples += 1;
        let changed = l ^ prev;
        for (pin, p) in Pin::ALL.iter().zip(s.pins.iter_mut()) {
            p.edges += u32::from(pin.is_high(changed));
        }
        let cs_high = Pin::Cs.is_high(l);
        let sck_edge = Pin::Sck.is_high(changed);
        idle_from = match (cs_high, sck_edge, idle_from) {
            (false, _, _) => None,
            (true, false, Some(from)) => {
                s.gap = s.gap.max(t - from);
                Some(from)
            }
            (true, _, _) => Some(t),
        };
        prev = l;
        s.ticks = t;
        if t >= next_kick {
            kick();
            next_kick = t.saturating_add(ticks_per_ms);
        }
        if t >= duration {
            break;
        }
    }
    for (pin, p) in Pin::ALL.iter().zip(s.pins.iter_mut()) {
        p.last = pin.is_high(prev);
    }
    s
}

/// What cleared a write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clear {
    /// 0x49 == 1 for READY_READS reads in a row (no sample taken).
    Ready,
    /// 0x49 was not stable, the QUIET_MS sample was quiet.
    Quiet,
}

/// A refused write: how far the 0x49 check got and the sample that was not quiet. Debug = the Display text (the fw
/// error enums print with `{:?}`).
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Busy {
    /// 0x49 == 1 reads before the first other value.
    pub ready_reads: u32,
    /// That other value.
    pub ready_word: u16,
    pub bus: BusStats,
}

/// `bus busy 49 <hex4> ready <k>/20 <BusStats>` (the S1E / S1W ERR body).
impl fmt::Display for Busy {
    #[inline(never)]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "bus busy 49 {:04x} ready {}/{} {}",
            self.ready_word, self.ready_reads, READY_READS, self.bus
        )
    }
}

impl fmt::Debug for Busy {
    #[inline(never)]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// May an erase/program start? `read_ready` reads reg 0x49 once per call; `sample_quiet` samples the bus for
/// QUIET_MS (called only when 0x49 was not 1 READY_READS times in a row).
// Cold (console S1E / S1W only): own section, out of the fast-flash hot zone (fw memory.x).
#[inline(never)]
pub fn write_gate(
    mut read_ready: impl FnMut() -> u16,
    sample_quiet: impl FnOnce() -> BusStats,
) -> Result<Clear, Busy> {
    let mut ready_reads = 0;
    let mut ready_word = 1;
    while ready_reads < READY_READS {
        ready_word = read_ready();
        if ready_word != 1 {
            break;
        }
        ready_reads += 1;
    }
    if ready_reads == READY_READS {
        return Ok(Clear::Ready);
    }
    let bus = sample_quiet();
    if bus.quiet() { Ok(Clear::Quiet) } else { Err(Busy { ready_reads, ready_word, bus }) }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use core::cell::Cell;
    use std::string::ToString;

    /// 1 tick = 1 us here (ticks_per_ms = 1000); `wave(t)` = the level word at tick t; every sample advances `step` ticks.
    fn run(ms: u32, step: u32, wave: impl Fn(u32) -> u8) -> (BusStats, u32) {
        let clock = Cell::new(0x_FFFF_F000u32); // starts just before the u32 wrap
        let t0 = clock.get();
        let kicks = Cell::new(0u32);
        let s = sample(
            ms,
            1000,
            || clock.get(),
            || {
                let l = wave(clock.get().wrapping_sub(t0));
                clock.set(clock.get().wrapping_add(step));
                l
            },
            || kicks.set(kicks.get() + 1),
        );
        (s, kicks.get())
    }

    const CS_HIGH: u8 = Pin::Cs.level(true);

    /// An idle bus (CS high, SCK and MOSI low) for 50 ms: quiet, no edges, the whole run is one gap; kicked each ms.
    #[test]
    fn idle_bus_is_quiet() {
        let (s, kicks) = run(QUIET_MS, 10, |_| CS_HIGH);
        assert!(s.quiet(), "{s:?}");
        assert_eq!(s.pins.map(|p| p.edges), [0, 0, 0]);
        assert!(
            s.pin(Pin::Cs).first
                && s.pin(Pin::Cs).last
                && !s.pin(Pin::Sck).first
                && !s.pin(Pin::Mosi).last
        );
        assert!(s.ticks >= 50_000 && s.ticks < 50_030, "{}", s.ticks);
        assert_eq!(s.gap, s.ticks);
        assert!((49..=51).contains(&kicks), "{kicks}");
    }

    /// Stats: edges per pin, levels first/last, the longest idle gap (PB12 high, no PB13 edge).
    #[test]
    fn edges_levels_and_longest_gap() {
        // CS low 10..20 ms; SCK toggles every 10 us during 30..31 ms; MOSI toggles once at 40 ms
        let wave = |t: u32| {
            let cs = !(10_000..20_000).contains(&t);
            let sck = (30_000..31_000).contains(&t) && (t / 10) % 2 == 1;
            let mosi = t >= 40_000;
            Pin::Cs.level(cs) | Pin::Sck.level(sck) | Pin::Mosi.level(mosi)
        };
        let (s, _) = run(60, 10, wave);
        assert!(!s.quiet());
        assert_eq!(s.pin(Pin::Cs).edges, 2);
        assert_eq!(s.pin(Pin::Sck).edges, 100);
        assert_eq!(s.pin(Pin::Mosi).edges, 1);
        assert!(
            s.pin(Pin::Cs).first
                && s.pin(Pin::Cs).last
                && !s.pin(Pin::Mosi).first
                && s.pin(Pin::Mosi).last
        );
        // longest idle: the last SCK edge (31 000 us) to the end (60 000 us); 0..10 ms and 20..30 ms are shorter
        assert_eq!(s.gap, 60_000 - 31_000);
        assert_eq!(s.samples, 6001);
    }

    /// A short run is never quiet (QUIET_MS bound), however idle.
    #[test]
    fn short_sample_is_not_quiet() {
        let (s, _) = run(QUIET_MS - 1, 10, |_| CS_HIGH);
        assert!(!s.quiet());
    }

    fn ready_reads(words: &[u16]) -> impl FnMut() -> u16 + '_ {
        let mut i = 0;
        move || {
            let w = words.get(i).copied().unwrap_or(*words.last().unwrap());
            i += 1;
            w
        }
    }

    /// Clear 1: 0x49 == 1 for 20 reads clears without sampling.
    #[test]
    fn gate_ready_clears_without_sample() {
        let r = write_gate(ready_reads(&[1]), || panic!("sampled although 0x49 was stable"));
        assert_eq!(r, Ok(Clear::Ready));
    }

    /// Clear 2: 0x49 not stable (dead FPGA reads 0xFFFF) but the floating bus is quiet for 50 ms.
    #[test]
    fn gate_quiet_bus_clears_when_not_ready() {
        let r = write_gate(ready_reads(&[0xFFFF]), || run(QUIET_MS, 10, |_| CS_HIGH).0);
        assert_eq!(r, Ok(Clear::Quiet));
    }

    /// Refusal 1: 0x49 drops at read 7 (19 ones are not enough either) and PB13 toggles: bus busy.
    #[test]
    fn gate_refuses_sck_edges_when_not_ready() {
        let sck = |t: u32| CS_HIGH | Pin::Sck.level((t / 100) % 2 == 1);
        let r = write_gate(ready_reads(&[1, 1, 1, 1, 1, 1, 0, 1]), || run(QUIET_MS, 10, sck).0);
        let busy = r.unwrap_err();
        assert_eq!((busy.ready_reads, busy.ready_word), (6, 0));
        assert!(busy.bus.pin(Pin::Sck).edges > 0 && busy.bus.pin(Pin::Cs).edges == 0);
        let mut nineteen = [1u16; 20];
        nineteen[19] = 0x5A5A;
        let busy = write_gate(ready_reads(&nineteen), || run(QUIET_MS, 10, sck).0).unwrap_err();
        assert_eq!((busy.ready_reads, busy.ready_word), (19, 0x5A5A));
    }

    /// Refusal 2: 0x49 != 1 and PB12 low (held low, or pulsed low once) without any PB13 edge: bus busy.
    #[test]
    fn gate_refuses_cs_low_when_not_ready() {
        let busy = write_gate(ready_reads(&[0]), || run(QUIET_MS, 10, |_| 0).0).unwrap_err();
        assert!(!busy.bus.pin(Pin::Cs).first && busy.bus.pin(Pin::Sck).edges == 0);
        let pulse = |t: u32| if (20_000..20_050).contains(&t) { 0 } else { CS_HIGH };
        let busy = write_gate(ready_reads(&[0]), || run(QUIET_MS, 10, pulse).0).unwrap_err();
        assert_eq!(busy.bus.pin(Pin::Cs).edges, 2);
        // a too short sample refuses as well
        assert!(write_gate(ready_reads(&[0]), || run(QUIET_MS - 1, 10, |_| CS_HIGH).0).is_err());
    }

    /// Worst-case reply lines (fw main.rs prefixes, all fields at their maximum) fit console::LINE_CAP (336 incl. CRLF).
    #[test]
    fn worst_reply_fits_a_line() {
        let p = PinStats { first: true, last: true, edges: u32::MAX };
        let s = BusStats {
            pins: [p; 3],
            samples: u32::MAX,
            ticks: u32::MAX,
            gap: u32::MAX,
            ticks_per_ms: 1000,
        };
        let b = Busy { ready_reads: READY_READS - 1, ready_word: 0xFFFF, bus: s };
        assert!(std::format!("S1W ERR {b}\r\n").len() <= 320);
    }

    /// The reply body of `bus busy`, exact text.
    #[test]
    fn reply_text() {
        let s = BusStats {
            pins: [
                PinStats { first: true, last: true, edges: 0 },
                PinStats { first: false, last: true, edges: 37 },
                PinStats::default(),
            ],
            samples: 4_000_000,
            ticks: 60_000_000,
            gap: 1_200_000,
            ticks_per_ms: 120_000,
        };
        assert_eq!(
            s.to_string(),
            "us 500000 n 4000000 PB12 1>1 e 0 PB13 0>1 e 37 PB15 0>0 e 0 gap_us 10000"
        );
        let b = Busy { ready_reads: 3, ready_word: 0xFFFF, bus: s };
        assert_eq!(
            b.to_string(),
            "bus busy 49 ffff ready 3/20 us 500000 n 4000000 PB12 1>1 e 0 PB13 0>1 e 37 PB15 0>0 e 0 gap_us 10000"
        );
    }
}
