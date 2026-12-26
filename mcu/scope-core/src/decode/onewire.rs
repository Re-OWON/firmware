//! 1-Wire decode of a held record (Dallas / Maxim, standard speed): pure, `no_std`, no heap, fixed
//! RAM. One lane (the `Input` channel, the open-drain bus as a level: idle high); the API the job
//! calls (decode::job module doc "Decoder API"): `new` once the input lane's threshold is known,
//! then `feed_pops`.
//!
//! Timing (standard speed, read from the low pulses): a low pulse of >= `RESET_MIN_US` (480 us; 400
//! accepted) is the master's reset; the device answers with the presence pulse, a second low pulse
//! starting within `PRESENCE_WINDOW_US` (300 us) after the reset ends. Every other low pulse of <=
//! `SLOT_MAX_US` starts a bit slot: low for less than `ONE_MAX_US` (15 us) = bit 1, longer = bit 0
//! (the line level the master samples 15 us after the falling edge: a write-1 or a read-1 slot, and
//! a write-0 or a read-0 slot, look the same on the wire). Bits come LSB first, eight make a byte.
//! A low pulse between `SLOT_MAX_US` and `RESET_MIN_US` is none of them and drops the byte in
//! progress.
//!
//! Entries (start / end = first / last sample): `Reset` (value 1 = presence pulse seen, 0 = none:
//! fault `NoAck`; spans the reset pulse through the presence pulse), `Data` (a byte; fault
//! `Partial` = a reset or an odd pulse cut it: value = the bits so far, spans their slots). A low
//! pulse the record start cuts is no slot; it may be a reset, so the presence pulse after it is
//! none either; nor is a first pulse near the record start with the recovery time of a presence
//! pulse after it (a master that pauses 150 us after a first 0 loses that bit). ROM and function
//! commands are not decoded: the bytes are shown as sent. A record that ends inside a byte does not
//! list it. The sample rate must be at least `MIN_RATE` (`CfgError` below: no list).
use crate::decode::edges::{Edge, Edges};
use crate::decode::level::{CfgError, Threshold};
use crate::decode::list::{Entry, EntryList, Fault, Kind};
use crate::meas_stream::{code, v2};

/// Shortest low pulse taken as a reset, us.
pub const RESET_MIN_US: u64 = 400;
/// The presence pulse starts at most this long after the reset pulse ends, us.
pub const PRESENCE_WINDOW_US: u64 = 300;
/// Longest low pulse of a bit slot, us.
pub const SLOT_MAX_US: u64 = 200;
/// A slot's low pulse shorter than this is a 1, us.
pub const ONE_MAX_US: u64 = 15;
/// Least sample rate, samples/s: a master may hold a write-1 or read slot low for 1 us only, and
/// one sample must fall into it (a missed slot shifts every later bit).
pub const MIN_RATE: u32 = 1_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum St {
    /// Between pulses (or none seen yet).
    Idle,
    /// A reset pulse ended: the presence pulse may follow (`reset_*`).
    Presence,
    /// The record started in a low pulse of unknown length, which rose at `reset_rise`.
    CutLow,
}

/// The decoder state (RAM: the job's `Decoder` enum holds it; budget in decode::job).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OneWire {
    e: Edges,
    /// The presence window in samples (`Edges::run_over`): a high run this long after a reset pulse
    /// is no presence.
    presence_end: u32,
    /// The reset pulse: first sample, and the sample the line rose.
    reset_start: u32,
    reset_rise: u32,
    /// The byte in progress: first sample of its first slot, last sample of its last slot's low,
    /// bits so far (LSB first) and their count.
    byte_start: u32,
    byte_end: u32,
    bits: u8,
    n: u8,
    st: St,
}

impl OneWire {
    /// The decoder for a record at `sample_rate` samples/s with the input lane's threshold; Err =
    /// not decodable.
    pub fn new(sample_rate: u32, th: Threshold) -> Result<OneWire, CfgError> {
        let e = Edges::new(sample_rate, MIN_RATE, th)?;
        Ok(OneWire { e, presence_end: e.run_over(PRESENCE_WINDOW_US), ..OneWire::empty() })
    }

    /// A decoder with no config (a static's initial value: decode::job::DecodeJob::new; `new`
    /// replaces it).
    const fn empty() -> OneWire {
        OneWire {
            e: Edges::empty(),
            presence_end: 0,
            reset_start: 0,
            reset_rise: 0,
            byte_start: 0,
            byte_end: 0,
            bits: 0,
            n: 0,
            st: St::Idle,
        }
    }

    /// Samples fed so far.
    #[cfg(test)]
    pub fn samples(&self) -> u32 {
        self.e.samples()
    }

    /// The next samples (FIFO pops, meas_stream::code) of the window, in order, any number per
    /// call.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow flash: rule at `job::Decoder::feed`
    pub fn feed_pops(&mut self, list: &mut EntryList, pops: &[u16]) {
        for &p in pops {
            if let Some(edge) = self.e.step(v2(code(p))) {
                self.edge(list, edge);
            }
            // no presence pulse came: the window has run out while the line stayed high
            if self.st == St::Presence
                && self.e.level() == Some(true)
                && self.e.run() >= self.presence_end
            {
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
        let st = core::mem::replace(&mut self.st, St::Idle);
        // a presence pulse starts at most 60 us after its reset, the first slot 180 us or more
        // after a presence pulse, the next slot of a byte at once: the limit lies between, half
        // the window, 150 us
        let near = self.presence_end / 2;
        if (self.n, self.bits) == (1, 0) && self.byte_start < near && from - self.byte_end > near {
            self.n = 0; // the record's first pulse: the presence pulse of a reset before it
        }
        if st == St::Presence {
            // the presence pulse is the low pulse that just ended: it started inside the window,
            // else `feed_pops` had ended the wait
            if low_us < RESET_MIN_US {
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
        } else if from == 0 {
            // the record starts inside this low pulse: its length, so its meaning, is not known
            self.reset_rise = at;
            self.st = St::CutLow;
        } else if low_us <= SLOT_MAX_US {
            let zero = low_us >= ONE_MAX_US;
            if st == St::CutLow && zero && from - self.reset_rise < near {
                return;
            }
            if self.n == 0 {
                self.byte_start = from;
            }
            self.bits |= u8::from(!zero) << self.n;
            self.n += 1;
            self.byte_end = at - 1;
            if self.n == 8 {
                list.push(Entry::new(
                    Kind::Data,
                    self.byte_start,
                    self.byte_end,
                    u32::from(self.bits),
                    Fault::None,
                ));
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
        list.push(Entry::new(
            Kind::Reset,
            self.reset_start,
            end,
            u32::from(present),
            if present { Fault::None } else { Fault::NoAck },
        ));
    }

    /// A byte in progress is cut by a reset or an odd pulse.
    fn cut(&mut self, list: &mut EntryList) {
        if self.n != 0 {
            list.push(Entry::new(
                Kind::Data,
                self.byte_start,
                self.byte_end,
                u32::from(self.bits),
                Fault::Partial,
            ));
        }
        self.bits = 0;
        self.n = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::level::Range;

    const HI: i8 = 50;
    const LO: i8 = -40;
    const RATE: u32 = 1_000_000; // 1 sample per us

    /// A bus as (level, microseconds) runs at RATE, with a little deterministic noise.
    fn pops(runs: &[(bool, u32)]) -> Vec<u16> {
        let mut out = Vec::new();
        for &(lvl, us) in runs {
            for _ in 0..us {
                let noise = ((out.len() * 7919) % 7) as i8 - 3;
                out.push(i16::from(if lvl { HI } else { LO } + noise) as u16);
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

    /// Reset: low 500 us, presence after `gap` us for 120 us (none when `gap` is None), then
    /// recovery.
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
            vec![
                (Kind::Reset, 1, Fault::None),
                (Kind::Data, 0xCC, Fault::None),
                (Kind::Data, 0x44, Fault::None)
            ]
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
        // the master reads a scratchpad byte 0xA5: read slots look like write slots, a 0 = the
        // device holds the line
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
        assert_eq!(
            vals(&e),
            vec![(Kind::Data, 0b10101, Fault::Partial), (Kind::Reset, 1, Fault::None)]
        );
    }

    /// The box of a cut byte spans the slots that were read.
    #[test]
    fn a_cut_byte_spans_its_slots() {
        // a reset, and a low pulse that is neither a slot nor a reset
        for cut in [500, 300] {
            let mut r = vec![(true, 30)];
            for k in 0..5 {
                slot(&mut r, k % 2 == 0);
            }
            r.extend([(false, cut), (true, 600)]);
            let e = run(&r, 128);
            assert_eq!(vals(&e)[0], (Kind::Data, 0b10101, Fault::Partial));
            // slots 75 us apart, the fifth 6 us low
            assert_eq!((e[0].start, e[0].end()), (30, 30 + 4 * 75 + 6 - 1), "{cut}");
        }
    }

    /// A low pulse the record start cuts has no known length: it is no bit slot. A slot that starts
    /// one sample into the record is one.
    #[test]
    fn a_low_cut_by_the_record_start_is_no_bit() {
        let good = [(Kind::Reset, 1, Fault::None), (Kind::Data, 0xCC, Fault::None)];
        for low in [1, 14, 60, 200, 399] {
            let mut r = vec![(false, low), (true, 400)];
            reset(&mut r, Some(30));
            byte(&mut r, 0xCC);
            assert_eq!(vals(&run(&r, 128)), good, "{low} us visible");
        }
        // enough of a reset is visible
        let mut r = vec![(false, RESET_MIN_US as u32), (true, 30), (false, 120), (true, 300)];
        byte(&mut r, 0xCC);
        assert_eq!(vals(&run(&r, 128)), good);
        let mut r = vec![(true, 1)];
        byte(&mut r, 0xCC);
        assert_eq!(vals(&run(&r, 128)), [(Kind::Data, 0xCC, Fault::None)]);
        let mut r = vec![(true, 1)];
        slot(&mut r, true);
        reset(&mut r, Some(30));
        assert_eq!(vals(&run(&r, 128))[0], (Kind::Data, 1, Fault::Partial), "a cut byte");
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

    /// Bytes with write-1 lows of `low_us` sampled at `rate`: the sampling phases (of 20 per
    /// sample period) at which a byte is wrong or missing.
    fn wrong_phases(low_us: u32, rate: u32) -> usize {
        let bytes = [0x55u8, 0xF0, 0xFF, 0x01];
        let mut r = vec![(true, 100)];
        reset(&mut r, Some(30));
        for k in 0..32 {
            let low = if bytes[k / 8] >> (k % 8) & 1 != 0 { low_us } else { 60 };
            r.extend([(false, low), (true, 75 - low)]);
        }
        r.push((true, 100));
        let line: Vec<bool> =
            r.iter().flat_map(|&(l, us)| std::iter::repeat_n(l, us as usize)).collect();
        let (period, end) = (1e6 / f64::from(rate), line.len() as f64);
        let wrong = |phase: &u32| {
            let t0 = f64::from(*phase) * period / 20.0;
            let p: Vec<u16> = (0..)
                .map(|n| t0 + f64::from(n) * period)
                .take_while(|&t| t < end)
                .map(|t| i16::from(if line[t as usize] { HI } else { LO }) as u16)
                .collect();
            let mut d = OneWire::new(rate, Range::from_codes(LO, HI).threshold().unwrap()).unwrap();
            let mut l = EntryList::new();
            d.feed_pops(&mut l, &p);
            let got: Vec<u32> =
                l.entries().iter().filter(|e| e.kind == Kind::Data).map(|e| e.value).collect();
            got != bytes.map(u32::from)
        };
        (0..20).filter(wrong).count()
    }

    /// A master may hold a write-1 or read slot low for 1 us only: at the least rate one sample
    /// falls into it at every sampling phase.
    #[test]
    fn lows_of_1_to_5_us_decode_at_the_least_rate() {
        for low_us in 1..=5 {
            assert_eq!(wrong_phases(low_us, MIN_RATE), 0, "{low_us} us low");
        }
    }

    #[test]
    fn slow_sample_rate_refused() {
        let th = Threshold { lo2: 0, hi2: 20 };
        assert_eq!(OneWire::new(500_000, th), Err(CfgError::TooFewSamplesPerBit));
        assert!(OneWire::new(1_000_000, th).is_ok());
    }

    /// A reset the record start cuts below the shortest reset length is not told from a cut slot:
    /// the presence pulse after it is no bit, whatever part of the reset is visible.
    #[test]
    fn the_presence_pulse_after_a_cut_reset_is_no_bit() {
        for visible in [1, 30, 100, 199, 201, 300, 399] {
            for (gap, presence) in [(15, 60), (30, 120), (60, 199)] {
                let mut r = vec![(false, visible), (true, gap), (false, presence), (true, 300)];
                byte(&mut r, 0xCC);
                byte(&mut r, 0x44);
                r.push((true, 50));
                assert_eq!(
                    vals(&run(&r, 64)),
                    [(Kind::Data, 0xCC, Fault::None), (Kind::Data, 0x44, Fault::None)],
                    "{visible} us visible, presence {presence} us after {gap} us"
                );
            }
        }
    }

    /// A record that starts in the short high between a reset and its presence pulse: the pulse is
    /// told from a 0 by the recovery time after it. A first 0 with its next slot close behind is a
    /// bit, also when the next byte comes late.
    #[test]
    fn a_presence_pulse_first_in_the_record_is_no_bit() {
        for gap in [1, 14, 60] {
            for (presence, recovery) in [(60, 360), (120, 300), (199, 180)] {
                let mut r = vec![(true, gap), (false, presence), (true, recovery)];
                byte(&mut r, 0xCC);
                byte(&mut r, 0x44);
                r.push((true, 50));
                assert_eq!(
                    vals(&run(&r, 64)),
                    [(Kind::Data, 0xCC, Fault::None), (Kind::Data, 0x44, Fault::None)],
                    "{gap} us visible, presence {presence} us"
                );
            }
            let mut r = vec![(true, gap)];
            byte(&mut r, 0xCC);
            r.push((true, 500));
            byte(&mut r, 0x44);
            let want = [(Kind::Data, 0xCC, Fault::None), (Kind::Data, 0x44, Fault::None)];
            assert_eq!(vals(&run(&r, 64)), want, "a byte {gap} us into the record");
        }
    }

    /// A cut presence pulse is followed by the first slot, 180 us later or more: that one is a bit,
    /// and so is a 1 right after any cut pulse.
    #[test]
    fn the_first_slot_after_a_cut_presence_pulse_is_a_bit() {
        for (gap, value) in [(180, 0xCC), (400, 0xCC), (20, 0x33)] {
            let mut r = vec![(false, 100), (true, gap)];
            byte(&mut r, value);
            r.push((true, 50));
            let want = [(Kind::Data, u32::from(value), Fault::None)];
            assert_eq!(vals(&run(&r, 64)), want, "slot after {gap} us");
        }
    }
}
