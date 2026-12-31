//! 1-Wire decode of a record (standard speed): pure, `no_std`, no heap, fixed RAM. One lane (the
//! `Input` channel, the open-drain bus as a level: idle high). Read from the low pulses: >=
//! `RESET_MIN_US` is the master's reset (followed by the device's presence pulse), shorter ones up
//! to `SLOT_MAX_US` are bit slots (low under `ONE_MAX_US` = 1), bits LSB first, 8 per byte.
//! Entries: `Reset`, `RomCommand`, `Data`, `Check` (CRC of a ROM code); no function
//! commands. Least sample rate `MIN_RATE`. Full rules: `mcu/scope-core/src/decode/README.md`,
//! section "onewire".
use crate::decode::edges::{Edge, Edges};
use crate::decode::level::{CfgError, Threshold};
use crate::decode::list::{EntryList, Fault, Kind};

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

/// ROM commands a ROM code follows: read by the master, or sent by it.
const READ_ROM: u8 = 0x33;
const MATCH_ROM: u8 = 0x55;

/// The name of a ROM command, None = `byte` is none of them.
pub const fn rom_command(byte: u8) -> Option<&'static str> {
    Some(match byte {
        READ_ROM => "READ",
        MATCH_ROM => "MATCH",
        0xCC => "SKIP",
        0xF0 => "SEARCH",
        0xEC => "ALARM",
        _ => return None,
    })
}

/// The 1-Wire CRC-8 (x^8 + x^5 + x^4 + 1, LSB first) of `byte` on top of `crc` (init 0). Over data
/// and its CRC byte it is 0.
const fn crc8(crc: u8, byte: u8) -> u8 {
    let mut crc = crc ^ byte;
    let mut k = 0;
    while k < 8 {
        crc = if crc & 1 != 0 { (crc >> 1) ^ 0x8C } else { crc >> 1 };
        k += 1;
    }
    crc
}

/// What the next byte is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Next {
    /// The first byte after a reset: a ROM command.
    Command,
    /// A byte of a ROM code: `left` = bytes to come with this one, `crc` over the bytes before it.
    Code { left: u8, crc: u8 },
    /// Any other byte.
    Data,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum St {
    /// The read starts inside the record (`OneWire::wait_reset`): no slot counts before a reset.
    NoReset,
    /// Between pulses (or none seen yet).
    Idle,
    /// A reset pulse from sample `start` ended, the line rose at `rise`: the presence pulse may
    /// follow.
    Presence { start: u32, rise: u32 },
    /// The record started in a low pulse of unknown length, which rose at `rise`.
    CutLow { rise: u32 },
}

/// The decoder state (RAM: the job's `Decoder` enum holds it; budget in decode::job).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OneWire {
    e: Edges,
    /// The presence window in samples (`Edges::run_over`): a high run this long after a reset pulse
    /// is no presence.
    presence_end: u32,
    /// The byte in progress: first sample of its first slot, last sample of its last slot's low,
    /// bits so far (LSB first) and their count.
    byte_start: u32,
    byte_end: u32,
    bits: u8,
    n: u8,
    next: Next,
    st: St,
}

impl OneWire {
    /// The decoder for a record at `sample_rate` samples/s with the input lane's threshold; Err =
    /// not decodable.
    pub fn new(sample_rate: u32, th: Threshold) -> Result<OneWire, CfgError> {
        let e = Edges::new(sample_rate, MIN_RATE, th)?;
        Ok(OneWire {
            e,
            presence_end: e.run_over(PRESENCE_WINDOW_US),
            byte_start: 0,
            byte_end: 0,
            bits: 0,
            n: 0,
            next: Next::Data,
            st: St::Idle,
        })
    }

    /// The read starts inside the record: list nothing before its first reset, as the slots before
    /// it have no known place in a byte.
    pub fn wait_reset(&mut self) {
        self.st = St::NoReset;
    }

    /// Samples fed so far.
    #[cfg(test)]
    pub fn samples(&self) -> u32 {
        self.e.samples()
    }

    /// The next samples (FIFO pops, meas_stream::code) of the window, in order, any number per
    /// call.
    pub fn feed_pops(&mut self, list: &mut EntryList, pops: &[u16]) {
        let mut pops = pops.iter();
        while let Some(edge) = self.e.next_edge(&mut pops) {
            self.edge(list, edge);
        }
        if self.e.level() == Some(true) {
            self.high(list, self.e.run());
        }
    }

    /// The line is high for `run` samples: past the presence window no presence pulse came.
    #[cfg_attr(target_os = "none", optimize(size))]
    fn high(&mut self, list: &mut EntryList, run: u32) {
        match self.st {
            St::Presence { start, rise } if run >= self.presence_end => {
                self.st = St::Idle;
                Self::reset(list, start, rise - 1, false);
            }
            _ => {}
        }
    }

    fn edge(&mut self, list: &mut EntryList, Edge { rising, at, from }: Edge) {
        if !rising {
            // the pulse that starts here is judged by its length at its end
            return self.high(list, at - from);
        }
        let low_us = self.e.us(at - from);
        if self.st == St::NoReset && low_us < RESET_MIN_US {
            return;
        }
        let st = core::mem::replace(&mut self.st, St::Idle);
        // a presence pulse starts at most 60 us after its reset, the first slot 180 us or more
        // after a presence pulse, the next slot of a byte at once: the limit lies between, half the
        // window, 150 us
        let near = self.presence_end / 2;
        if (self.n, self.bits) == (1, 0) && self.byte_start < near && from - self.byte_end > near {
            self.n = 0; // the record's first pulse: the presence pulse of a reset before it
        }
        if let St::Presence { start, rise } = st {
            // the presence pulse is the low pulse that just ended: it started inside the window,
            // else `high` had ended the wait
            if low_us < RESET_MIN_US {
                return Self::reset(list, start, at - 1, true);
            }
            Self::reset(list, start, rise - 1, false);
        }
        if low_us >= RESET_MIN_US {
            self.cut(list);
            self.next = Next::Command;
            self.st = St::Presence { start: from, rise: at };
        } else if from == 0 {
            // the record starts inside this low pulse: its length, so its meaning, is not known
            self.st = St::CutLow { rise: at };
        } else if low_us <= SLOT_MAX_US {
            let zero = low_us >= ONE_MAX_US;
            if zero && matches!(st, St::CutLow { rise } if from - rise < near) {
                return;
            }
            if self.n == 0 {
                self.byte_start = from;
            }
            self.bits |= u8::from(!zero) << self.n;
            self.n += 1;
            self.byte_end = at - 1;
            if self.n == 8 {
                self.byte(list);
            }
        } else {
            self.cut(list);
        }
    }

    /// The entry of a reset, samples `start` to `end`: `present` = a presence pulse was seen.
    fn reset(list: &mut EntryList, start: u32, end: u32, present: bool) {
        list.add(
            Kind::Reset,
            start,
            end,
            u32::from(present),
            if present { Fault::None } else { Fault::NoAck },
        );
    }

    /// The eighth slot of a byte ended.
    fn byte(&mut self, list: &mut EntryList) {
        let (kind, fault, next) = match self.next {
            Next::Command if rom_command(self.bits).is_some() => {
                let code = matches!(self.bits, READ_ROM | MATCH_ROM);
                let next = if code { Next::Code { left: 8, crc: 0 } } else { Next::Data };
                (Kind::RomCommand, Fault::None, next)
            }
            Next::Code { left, crc } => match (left, crc8(crc, self.bits)) {
                (1, 0) => (Kind::Check, Fault::None, Next::Data),
                (1, _) => (Kind::Check, Fault::Crc, Next::Data),
                (_, crc) => (Kind::Data, Fault::None, Next::Code { left: left - 1, crc }),
            },
            Next::Command | Next::Data => (Kind::Data, Fault::None, Next::Data),
        };
        let value = u32::from(self.bits);
        list.add(kind, self.byte_start, self.byte_end, value, fault);
        self.next = next;
        self.bits = 0;
        self.n = 0;
    }

    /// A byte in progress is cut by a reset or an odd pulse: the bytes after it have no known
    /// place in a ROM code.
    #[cfg_attr(target_os = "none", optimize(size))]
    fn cut(&mut self, list: &mut EntryList) {
        if self.n != 0 {
            list.add(
                Kind::Data,
                self.byte_start,
                self.byte_end,
                u32::from(self.bits),
                Fault::Partial,
            );
        }
        self.next = Next::Data;
        self.bits = 0;
        self.n = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::level::Range;
    use crate::decode::list::Entry;
    use crate::decode::test_support::{HI, LO, pops};

    const RATE: u32 = 1_000_000; // 1 sample per us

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
        let p = pops(runs, 1);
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
                (Kind::RomCommand, 0xCC, Fault::None),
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
        assert_eq!(
            vals(&e),
            vec![(Kind::Reset, 0, Fault::NoAck), (Kind::RomCommand, 0x33, Fault::None)]
        );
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
        let good = [(Kind::Reset, 1, Fault::None), (Kind::RomCommand, 0xCC, Fault::None)];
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

    /// A ROM code and its CRC byte, the example of the 1-Wire CRC application note.
    const ROM: [u8; 8] = [0x02, 0x1C, 0xB8, 0x01, 0x00, 0x00, 0x00, 0xA2];

    /// The entries of a reset with its presence pulse and `bytes` after it.
    fn after_reset(bytes: &[u8]) -> Vec<(Kind, u32, Fault)> {
        let mut r = vec![(true, 100)];
        reset(&mut r, Some(30));
        bytes.iter().for_each(|&b| byte(&mut r, b));
        r.push((true, 50));
        vals(&run(&r, 64))
    }

    /// A reset, the ROM command `command`, `ROM` with its last byte `crc` marked `fault`, and the
    /// byte 0x44.
    fn rom_entries(command: u8, crc: u8, fault: Fault) -> Vec<(Kind, u32, Fault)> {
        let mut want = vec![
            (Kind::Reset, 1, Fault::None),
            (Kind::RomCommand, u32::from(command), Fault::None),
        ];
        want.extend(ROM[..7].iter().map(|&b| (Kind::Data, u32::from(b), Fault::None)));
        want.extend([(Kind::Check, u32::from(crc), fault), (Kind::Data, 0x44, Fault::None)]);
        want
    }

    /// Fault: a good ROM code shown red, or a byte after it taken for a part of it.
    #[test]
    fn the_eighth_byte_of_a_rom_code_is_its_check() {
        for command in [0x33, 0x55] {
            let sent = [&[command], &ROM[..], &[0x44]].concat();
            assert_eq!(after_reset(&sent), rom_entries(command, 0xA2, Fault::None));
        }
    }

    /// Fault: a misread ROM code (two devices answer READ at once) shown as a good one.
    #[test]
    fn a_wrong_rom_crc_is_flagged() {
        let sent = [&[0x33], &ROM[..7], &[0xA3, 0x44]].concat();
        assert_eq!(after_reset(&sent), rom_entries(0x33, 0xA3, Fault::Crc));
        // nobody answers: every read slot is a 1
        assert_eq!(
            after_reset(&[&[0x33][..], &[0xFF; 8]].concat())[9],
            (Kind::Check, 0xFF, Fault::Crc)
        );
    }

    /// Fault: the bytes of a ROM code cut by a reset counted into the next one, a red box on a good
    /// code.
    #[test]
    fn a_reset_ends_the_rom_code() {
        let (at_a_byte, in_a_byte) = (0, 3);
        for slots in [at_a_byte, in_a_byte] {
            let mut r = vec![(true, 100)];
            reset(&mut r, Some(30));
            [0x33, 0x02, 0x1C].iter().for_each(|&b| byte(&mut r, b));
            (0..slots).for_each(|_| slot(&mut r, true));
            reset(&mut r, Some(30));
            byte(&mut r, 0x33);
            ROM.iter().for_each(|&b| byte(&mut r, b));
            byte(&mut r, 0x44);
            r.push((true, 50));
            let got = vals(&run(&r, 64));
            let cut = usize::from(slots != 0);
            assert!(got[2..4 + cut].iter().all(|e| e.0 == Kind::Data), "{got:?}");
            assert_eq!(got[4 + cut..], rom_entries(0x33, 0xA2, Fault::None), "{slots} slots");
        }
    }

    /// Fault: a byte that is no ROM command (a resume, A5h, or the function command of a sender
    /// that skips the ROM layer) named as one, or the bytes after it checked as a ROM code.
    #[test]
    fn an_unknown_first_byte_and_all_after_it_are_data() {
        let sent = [&[0xA5], &ROM[..7], &[0x33]].concat();
        let got = after_reset(&sent);
        assert_eq!(got.len(), 10);
        assert!(got[1..].iter().all(|e| (e.0, e.2) == (Kind::Data, Fault::None)), "{got:?}");
    }

    /// Fault: the slots of a search checked as a ROM code (red boxes on a good search), or the
    /// function command after it out of step with the boxes.
    #[test]
    fn a_search_is_listed_as_its_slots() {
        for command in [0xF0, 0xEC] {
            let mut r = vec![(true, 100)];
            reset(&mut r, Some(30));
            byte(&mut r, command);
            for k in 0..64 {
                let bit = ROM[k / 8] >> (k % 8) & 1 != 0;
                [bit, !bit, bit].iter().for_each(|&b| slot(&mut r, b));
            }
            byte(&mut r, 0x44);
            r.push((true, 50));
            let got = vals(&run(&r, 64));
            assert_eq!(got[1], (Kind::RomCommand, u32::from(command), Fault::None));
            assert!(got[2..].iter().all(|e| (e.0, e.2) == (Kind::Data, Fault::None)), "{got:?}");
            // 192 slots are 24 entries
            assert_eq!((got.len(), got[26].1), (27, 0x44));
        }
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

    /// Bytes with write-1 lows of `low_us` sampled at `rate`: the sampling phases (of 20 per sample
    /// period) at which a byte is wrong or missing.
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
                l.entries().iter().filter(|e| e.kind != Kind::Reset).map(|e| e.value).collect();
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
