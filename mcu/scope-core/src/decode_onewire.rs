//! 1-Wire decode of a held record (Dallas / Maxim, standard speed): pure, `no_std`, no heap, fixed RAM. One lane (the
//! `Input` channel, the open-drain bus as a level: idle high); the API the job calls (decode_job module doc "Decoder
//! API"): `new` once the input lane's threshold is known, then `feed_pops`.
//!
//! Timing (standard speed, read from the low pulses): a low pulse of >= `RESET_MIN_US` (480 us; 400 accepted) is the
//! master's reset; the device answers with the presence pulse, a second low pulse starting within `PRESENCE_WINDOW_US`
//! (300 us) after the reset ends. Every other low pulse of <= `SLOT_MAX_US` starts a bit slot: low for less than
//! `ONE_MAX_US` (15 us) = bit 1, longer = bit 0 (the line level the master samples 15 us after the falling edge: a
//! write-1 or a read-1 slot, and a write-0 or a read-0 slot, look the same on the wire). Bits come LSB first, eight make a
//! byte. A low pulse between `SLOT_MAX_US` and `RESET_MIN_US` is none of them and drops the byte in progress.
//!
//! Entries (start / end = first / last sample): `Reset` (value 1 = presence pulse seen, 0 = none: fault `NoAck`; spans the
//! reset pulse through the presence pulse), `Data` (a byte; fault `Partial` = a reset or an odd pulse cut it: value =
//! the bits so far, listed with the cut). ROM / function command meaning is not decoded: the bytes are shown as sent.
//! A record that ends inside a byte does not list it. The sample rate must be at least 200 kS/s (3 samples in the 15 us
//! bit threshold) (`CfgError` below: no list).
use crate::decode_edges::{Edge, Edges};
use crate::decode_list::{Entry, EntryList, Fault, Kind};
use crate::decode_uart::{CfgError, Threshold};
use crate::meas_stream::Sample;

/// Shortest low pulse taken as a reset, us.
pub const RESET_MIN_US: u64 = 400;
/// The presence pulse starts at most this long after the reset pulse ends, us.
pub const PRESENCE_WINDOW_US: u64 = 300;
/// Longest low pulse of a bit slot, us.
pub const SLOT_MAX_US: u64 = 200;
/// A slot's low pulse shorter than this is a 1, us.
pub const ONE_MAX_US: u64 = 15;
/// Least sample rate, samples/s (15 us = 3 samples).
pub const MIN_RATE: u32 = 200_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum St {
    /// Between pulses (or none seen yet).
    Idle,
    /// A reset pulse ended: the presence pulse may follow (`reset_*`).
    Presence,
}

/// The decoder state (RAM: the job's `Decoder` enum holds it; budget in decode_job).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OneWire {
    e: Edges,
    /// The reset pulse: first sample, and the sample the line rose.
    reset_start: u32,
    reset_rise: u32,
    /// The byte in progress: first sample of its first slot, bits so far (LSB first) and their count.
    byte_start: u32,
    bits: u8,
    n: u8,
    st: St,
}

impl OneWire {
    /// The decoder for a record at `sample_rate` samples/s with the input lane's threshold; Err = not decodable.
    pub fn new(sample_rate: u32, th: Threshold) -> Result<OneWire, CfgError> {
        Ok(OneWire { e: Edges::new(sample_rate, MIN_RATE, th)?, ..OneWire::empty() })
    }

    /// A decoder with no config (a static's initial value: decode_job::DecodeJob::new; `new` replaces it).
    pub const fn empty() -> OneWire {
        OneWire { e: Edges::empty(), reset_start: 0, reset_rise: 0, byte_start: 0, bits: 0, n: 0, st: St::Idle }
    }

    /// Samples fed so far.
    #[cfg(test)]
    pub fn samples(&self) -> u32 {
        self.e.samples()
    }

    /// The next samples (FIFO pops, meas_stream::code) of the window, in order, any number per call.
    #[cfg_attr(target_os = "none", optimize(size))] // flash-600: cold, slow zone
    #[inline(never)]
    pub fn feed_pops(&mut self, list: &mut EntryList, pops: &[u16]) {
        for &p in pops {
            if let Some(edge) = self.e.step(p.v2()) {
                self.edge(list, edge);
            }
            // no presence pulse came: the window has run out while the line stayed high
            if self.st == St::Presence && self.e.level() == Some(true) && self.e.us(self.e.run()) > PRESENCE_WINDOW_US {
                self.reset(list, false, self.reset_rise - 1);
            }
        }
    }

    fn edge(&mut self, list: &mut EntryList, edge: Edge) {
        let Edge { rising, at, from } = edge;
        if !rising {
            return; // a pulse is judged by its length at its end
        }
        let low_us = self.e.us(at - from);
        if self.st == St::Presence {
            self.st = St::Idle;
            // the presence pulse is the low pulse that just ended, if it started inside the window
            let gap_us = self.e.us(from - self.reset_rise);
            if gap_us <= PRESENCE_WINDOW_US && low_us < RESET_MIN_US {
                self.reset(list, true, at - 1);
                return;
            }
            self.reset(list, false, self.reset_rise - 1);
        }
        if low_us >= RESET_MIN_US {
            self.cut(list);
            self.reset_start = from;
            self.reset_rise = at;
            self.st = St::Presence;
        } else if low_us <= SLOT_MAX_US {
            if self.n == 0 {
                self.byte_start = from;
            }
            self.bits |= ((low_us < ONE_MAX_US) as u8) << self.n;
            self.n += 1;
            if self.n == 8 {
                list.push(Entry::new(Kind::Data, self.byte_start, at - 1, self.bits as u32, Fault::None));
                self.bits = 0;
                self.n = 0;
            }
        } else {
            self.cut(list);
        }
    }

    /// The reset closes: `present` = a presence pulse was seen; it ends at `end`.
    fn reset(&mut self, list: &mut EntryList, present: bool, end: u32) {
        self.st = St::Idle;
        list.push(Entry::new(Kind::Reset, self.reset_start, end, present as u32, if present { Fault::None } else { Fault::NoAck }));
    }

    /// A byte in progress is cut by a reset or an odd pulse.
    fn cut(&mut self, list: &mut EntryList) {
        if self.n != 0 {
            list.push(Entry::new(Kind::Data, self.byte_start, self.byte_start, self.bits as u32, Fault::Partial));
        }
        self.bits = 0;
        self.n = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode_uart::Range;

    const HI: i8 = 50;
    const LO: i8 = -40;
    const RATE: u32 = 1_000_000; // 1 sample per us

    /// A bus as (level, microseconds) runs at RATE, with a little deterministic noise.
    fn pops(runs: &[(bool, u32)]) -> Vec<u16> {
        let mut out = Vec::new();
        for &(lvl, us) in runs {
            for _ in 0..us {
                let noise = ((out.len() * 7919) % 7) as i8 - 3;
                out.push((if lvl { HI } else { LO } + noise) as i8 as i16 as u16);
            }
        }
        out
    }

    /// Master write / read slot of `bit`: low 6 us (1) or 60 us (0), high to 70 us in all.
    fn slot(out: &mut Vec<(bool, u32)>, bit: bool) {
        let low = if bit { 6 } else { 60 };
        out.push((false, low));
        out.push((true, 70 - low + 5));
    }

    fn byte(out: &mut Vec<(bool, u32)>, b: u8) {
        for k in 0..8 {
            slot(out, b >> k & 1 != 0);
        }
    }

    /// Reset: low 500 us, presence after `gap` us for 120 us (none when `gap` is None), then recovery.
    fn reset(out: &mut Vec<(bool, u32)>, gap: Option<u32>) {
        out.push((false, 500));
        match gap {
            Some(g) => {
                out.push((true, g));
                out.push((false, 120));
                out.push((true, 300));
            }
            None => out.push((true, 600)),
        }
    }

    fn run(runs: &[(bool, u32)], chunk: usize) -> Vec<Entry> {
        let p = pops(runs);
        let mut r = Range::new();
        r.add_pops(&p);
        let mut d = OneWire::new(RATE, r.threshold().unwrap()).unwrap();
        let mut l = EntryList::new();
        for c in p.chunks(chunk) {
            d.feed_pops(&mut l, c);
        }
        assert_eq!(d.samples(), p.len() as u32);
        l.entries().to_vec()
    }

    fn vals(e: &[Entry]) -> Vec<(Kind, u32, Fault)> {
        e.iter().map(|e| (e.kind, e.value, e.fault)).collect()
    }

    #[test]
    fn reset_presence_then_rom_command_bytes() {
        let mut r = vec![(true, 100)];
        reset(&mut r, Some(30));
        byte(&mut r, 0xCC); // skip ROM
        byte(&mut r, 0x44); // convert T
        r.push((true, 50));
        let e = run(&r, 4096);
        assert_eq!(
            vals(&e),
            vec![(Kind::Reset, 1, Fault::None), (Kind::Data, 0xCC, Fault::None), (Kind::Data, 0x44, Fault::None)]
        );
        // the reset entry spans the reset pulse (from sample 100) to the end of the presence pulse
        assert_eq!((e[0].start, e[0].end()), (100, 100 + 500 + 30 + 120 - 1));
        // the byte spans its eight slots
        assert_eq!(e[1].end() - e[1].start + 1, 7 * 75 + 6);
    }

    #[test]
    fn no_presence_is_flagged() {
        let mut r = vec![(true, 50)];
        reset(&mut r, None);
        byte(&mut r, 0x33);
        let e = run(&r, 100);
        assert_eq!(vals(&e), vec![(Kind::Reset, 0, Fault::NoAck), (Kind::Data, 0x33, Fault::None)]);
        // a presence pulse starting later than the window is no presence either
        let mut r = vec![(true, 50)];
        reset(&mut r, Some(400));
        let e = run(&r, 100);
        assert_eq!(e[0].fault, Fault::NoAck);
    }

    #[test]
    fn read_slots_after_a_command() {
        // the master reads a scratchpad byte 0xA5: read slots look like write slots, a 0 = the device holds the line
        let mut r = vec![(true, 30)];
        reset(&mut r, Some(25));
        byte(&mut r, 0xBE);
        byte(&mut r, 0xA5);
        r.push((true, 40));
        let e = run(&r, 7);
        assert_eq!(vals(&e).iter().map(|v| v.1).collect::<Vec<_>>(), vec![1, 0xBE, 0xA5]);
    }

    #[test]
    fn partial_byte_cut_by_reset() {
        let mut r = vec![(true, 30)];
        for k in 0..5 {
            slot(&mut r, k % 2 == 0);
        }
        reset(&mut r, Some(30));
        let e = run(&r, 128);
        assert_eq!(vals(&e), vec![(Kind::Data, 0b10101, Fault::Partial), (Kind::Reset, 1, Fault::None)]);
    }

    #[test]
    fn chunking_does_not_matter() {
        let mut r = vec![(true, 30)];
        reset(&mut r, Some(20));
        for b in [0x55u8, 0xF0, 0x01] {
            byte(&mut r, b);
        }
        let whole = run(&r, 1 << 20);
        assert_eq!(whole.len(), 4);
        for c in [1, 13, 999] {
            assert_eq!(run(&r, c), whole, "chunk {c}");
        }
    }

    #[test]
    fn slow_sample_rate_refused() {
        let th = Threshold { lo2: 0, hi2: 20 };
        assert!(OneWire::new(100_000, th).is_err());
        assert!(OneWire::new(200_000, th).is_ok());
    }
}
