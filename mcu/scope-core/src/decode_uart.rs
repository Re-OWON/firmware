//! UART decode of one held record (UI design 3.13): pure, `no_std`, no heap, fixed RAM.
//!
//! Use, two passes over the same record in sample order (the take path reads a record in chunks: the module doc of fpgamap::take):
//!  1. `Range::add_pops` / `add_codes` over the whole record -> `Range::threshold()` = 50 % of the record's min..max
//!     with a hysteresis band (None for a flat record: nothing to decode);
//!  2. `Uart::new(cfg, threshold)`, then `feed_pops` / `feed_codes` per chunk in order into the caller's
//!     `decode_list::EntryList` (the job owns the one list), any chunk size (the result does not depend on
//!     how the record is cut); the list's `entries()` = the decoded bytes (`Kind::Data`), at most `MAX_ENTRIES`.
//!
//! Why the threshold is a caller-supplied pass and not a running min/max: the threshold must be the WHOLE record's
//! 50 % before the first bit is judged; a running min/max would judge the first frames with a threshold of the samples
//! seen so far (a record starting on the idle-high line has no low level yet), and the output would depend on where
//! the record starts. A finished min/max is also often already at hand (take::TakeStats min/max, meas_stream::Levels),
//! so `Range::from_codes` takes it without a second read.
//!
//! Line model: idle high, start bit low, data LSB first (8 or 7 bits), optional parity bit, one stop bit (high). A frame
//! starts at a falling edge seen while waiting; every bit is judged by the one sample nearest its centre (fractional
//! samples per bit in 1/256 sample); after the stop bit the decoder waits for the next falling edge, so each frame
//! re-syncs (a real UART's tolerance: a square at 5000 Hz read as 9600 baud is still 0x55 without error, see tests).
//! Errors: stop bit low = Framing (the byte as sampled is kept), parity mismatch = Parity; Framing wins when both.
//! A frame cut by the record end is not listed. Once the list is full decoding stops (a frame start is refused), so the caller may
//! stop reading the record early (`EntryList::is_full`).
//!
//! RAM: `size_of::<Uart>()` = 32 B state on the target and the host (const assert below and test `ram_size`; the
//! list is `decode_list::EntryList`), `Range` = 4 B. Code is in `.text.slow` (new decode code, off the hot path).

use crate::meas_stream::Sample;
pub use crate::decode_list::{Entry, EntryList, Fault, MAX_ENTRIES};
/// Smallest record swing (max - min, ADC codes) that is decoded; less = a flat / noise-only record.
pub const MIN_SWING_CODES: i16 = 8;
/// Hysteresis: the band is +- 1/HYST_DIV of the swing around the 50 % level (noise on a level makes no false edges).
pub const HYST_DIV: i16 = 8;
/// Fewest samples per bit accepted (below, a bit centre cannot be told from its edges).
pub const MIN_SAMPLES_PER_BIT: u32 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bits {
    Seven,
    Eight,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Parity {
    None,
    Even,
    Odd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    /// Bit rate, bit/s.
    pub baud: u32,
    pub bits: Bits,
    pub parity: Parity,
    /// Record sample rate, samples/s (the samples fed are consecutive at this rate).
    pub sample_rate: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CfgError {
    /// baud or sample rate 0.
    Zero,
    /// sample_rate / baud < MIN_SAMPLES_PER_BIT.
    TooFewSamplesPerBit,
}

/// Decision levels in 2 x code units (meas_stream::Sample::v2): low below `lo2`, high above `hi2`, else unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Threshold {
    pub lo2: i16,
    pub hi2: i16,
}

impl Threshold {
    /// The level of `v2` (2 x code) given the previous level: Schmitt band (above `hi2` high, below `lo2` low, inside
    /// it the previous level stays); the first sample (`prev` None) decides by the band's middle (the 50 % level).
    #[inline]
    pub fn level(&self, v2: i16, prev: Option<bool>) -> bool {
        if v2 > self.hi2 {
            true
        } else if v2 < self.lo2 {
            false
        } else {
            prev.unwrap_or(v2 >= (self.lo2 + self.hi2) / 2)
        }
    }
}

/// One bit at `rate` bit/s in samples x 256 at `sample_rate` samples/s (ByteSampler, decode_can `Can`); Err = a rate 0
/// or fewer than `MIN_SAMPLES_PER_BIT` samples per bit.
pub(crate) fn bit_period_q8(sample_rate: u32, rate: u32) -> Result<u32, CfgError> {
    if rate == 0 || sample_rate == 0 {
        return Err(CfgError::Zero);
    }
    if sample_rate / rate < MIN_SAMPLES_PER_BIT {
        return Err(CfgError::TooFewSamplesPerBit);
    }
    Ok((((sample_rate as u64) << 8) / rate as u64).min(u32::MAX as u64) as u32)
}

/// Min / max of a record (pass 1), in 2 x code units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range {
    min2: i16,
    max2: i16,
}

impl Default for Range {
    fn default() -> Self {
        Self::new()
    }
}

impl Range {
    pub const fn new() -> Self {
        Range { min2: i16::MAX, max2: i16::MIN }
    }

    /// From a min / max already known (e.g. take::TakeStats).
    pub fn from_codes(min: i8, max: i8) -> Self {
        Range { min2: min as i16 * 2, max2: max as i16 * 2 }
    }

    #[inline(always)]
    fn add<S: Sample>(&mut self, chunk: &[S]) {
        for &s in chunk {
            let v = s.v2();
            self.min2 = self.min2.min(v);
            self.max2 = self.max2.max(v);
        }
    }

    /// FIFO pops (meas_stream::code).
    pub fn add_pops(&mut self, chunk: &[u16]) {
        self.add(chunk)
    }

    /// One FIFO pop (a lane of a two-lane pair, decode_job).
    pub fn add_pop(&mut self, pop: u16) {
        self.add(core::slice::from_ref(&pop))
    }

    /// Signed codes as u8 (the arena / replay form).
    pub fn add_codes(&mut self, chunk: &[u8]) {
        self.add(chunk)
    }

    /// 50 % of min..max +- swing / HYST_DIV; None for no samples or a swing < MIN_SWING_CODES.
    pub fn threshold(&self) -> Option<Threshold> {
        let swing2 = self.max2.checked_sub(self.min2)?;
        if swing2 < MIN_SWING_CODES * 2 {
            return None;
        }
        let mid2 = self.min2 + swing2 / 2;
        let h2 = swing2 / (2 * HYST_DIV);
        Some(Threshold { lo2: mid2 - h2, hi2: mid2 + h2 })
    }
}

/// One frame the byte sampler read: first / last sample (as `Entry::uart`), the byte, the parity check, the stop bit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RawFrame {
    pub start: u32,
    pub end: u32,
    pub byte: u8,
    /// Parity as configured matches (always true for `Parity::None`).
    pub parity_ok: bool,
    /// The stop bit read high.
    pub stop: bool,
}

/// The byte sampler shared by the UART and the LIN decoder (decode_lin): the Schmitt level, the falling-edge frame start
/// and the per-bit centre sampling. A user feeds `step` one sample at a time and reads the finished frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ByteSampler {
    th: Threshold,
    /// Samples per bit, x 256.
    period_q8: u32,
    /// Index of the next sample fed.
    idx: u32,
    /// Sample index of the current bit's centre.
    next: u32,
    /// Frame start, x 256 (half a sample before the first low sample: the crossing lies between the two).
    start_q8: u64,
    shift: u16,
    data_bits: u8,
    parity: Parity,
    /// Bits per frame: start + data + parity + stop.
    frame_bits: u8,
    /// Line level after the last sample (Schmitt), None before the first sample.
    level: Option<bool>,
    /// In a frame: the bit being read (0 = start bit), else 0xFF.
    bit: u8,
    /// Frames are given (`step`); false after `wait_idle` until the line was idle long enough (DECODE-LIVE-PREROLL).
    synced: bool,
}

const IDLE: u8 = 0xFF;

// RAM bound, checked for the build target too (fw build): the state, no heap, no list (decode_list::EntryList).
const _: () = assert!(core::mem::size_of::<ByteSampler>() <= 32);

impl ByteSampler {
    pub(crate) fn new(cfg: Config, th: Threshold) -> Result<ByteSampler, CfgError> {
        let period_q8 = bit_period_q8(cfg.sample_rate, cfg.baud)?;
        let data_bits = match cfg.bits {
            Bits::Seven => 7,
            Bits::Eight => 8,
        };
        let frame_bits = 1 + data_bits + (cfg.parity != Parity::None) as u8 + 1;
        Ok(ByteSampler {
            th,
            period_q8,
            idx: 0,
            next: 0,
            start_q8: 0,
            shift: 0,
            data_bits,
            parity: cfg.parity,
            frame_bits,
            level: None,
            bit: IDLE,
            synced: true,
        })
    }

    pub(crate) const fn empty() -> ByteSampler {
        ByteSampler {
            th: Threshold { lo2: 0, hi2: 0 },
            period_q8: 256 * MIN_SAMPLES_PER_BIT,
            idx: 0,
            next: 0,
            start_q8: 0,
            shift: 0,
            data_bits: 8,
            parity: Parity::None,
            frame_bits: 10,
            level: None,
            bit: IDLE,
            synced: true,
        }
    }

    /// The read starts inside the record (decode_job: a live window read whose pre-roll does not reach the record's
    /// first sample): its first falling edges may be data bits of a frame cut by the read start (decode_uart test
    /// `window_start_in_burst_misframes`: up to 3 mis-framed bytes). No frame is given until a falling edge follows a
    /// high run of at least `frame_bits` - 1 bit times seen while idle (`idle_run_ok`): inside a frame the longest
    /// high run before a data bit's falling edge is `frame_bits` - 3 bits (after the start bit or a low data bit, up
    /// to the last data / parity bit), so that edge is a true start bit (2 bits of margin for the baud tolerance).
    pub(crate) fn wait_idle(&mut self) {
        self.synced = false;
    }

    /// The high run before the falling edge at `idx` (from `next`, its first sample seen while idle; a run cut by the
    /// read start or by the decoder's own frame counts only its seen part: never too long) is at least
    /// `frame_bits` - 1 bit times.
    fn idle_run_ok(&self) -> bool {
        ((self.idx.saturating_sub(self.next) as u64) << 8) >= self.period_q8 as u64 * (self.frame_bits as u64 - 1)
    }

    /// Samples per bit, x 256.
    pub(crate) fn period_q8(&self) -> u32 {
        self.period_q8
    }

    /// Line level after the last sample fed (None before the first).
    pub(crate) fn level(&self) -> Option<bool> {
        self.level
    }

    /// A byte frame is being read (the line fell and its stop bit has not been sampled yet).
    pub(crate) fn in_frame(&self) -> bool {
        self.bit != IDLE
    }

    /// Samples fed so far (= the index of the next sample).
    pub(crate) fn samples(&self) -> u32 {
        self.idx
    }

    /// Sample index of bit `k`'s centre of the frame starting at start_q8.
    fn centre(&self, k: u8) -> u32 {
        let q = self.start_q8 + (self.period_q8 as u64 * (2 * k as u64 + 1)) / 2;
        // first sample at or after the centre
        (q.div_ceil(256)).min(u32::MAX as u64) as u32
    }

    /// One sample (`Sample::v2`); `armed` false = a falling edge starts no frame (the caller's list is full). Returns
    /// the frame finished at this sample.
    #[inline(always)]
    pub(crate) fn step(&mut self, v: i16, armed: bool) -> Option<RawFrame> {
        let prev = self.level;
        let level = self.th.level(v, prev);
        self.level = Some(level);
        if self.bit == IDLE && prev == Some(true) && !level {
            if armed {
                // while idle `next` = the high run's first sample (read before it becomes the start bit's centre)
                self.synced |= self.idle_run_ok();
                self.start_q8 = ((self.idx as u64) << 8).saturating_sub(128);
                self.bit = 0;
                self.shift = 0;
                self.next = self.centre(0);
            }
        } else if self.bit == IDLE && !level {
            // low while idle: the next high run starts after this sample
            self.next = self.idx.wrapping_add(1);
        }
        let mut done = None;
        if self.bit != IDLE && self.idx >= self.next {
            done = self.bit_sample(level);
        }
        self.idx = self.idx.wrapping_add(1);
        done
    }

    fn bit_sample(&mut self, level: bool) -> Option<RawFrame> {
        let k = self.bit;
        if k == 0 {
            if level {
                // start bit high at its centre: a glitch, wait for the next falling edge (the high run counts from here)
                (self.bit, self.next) = (IDLE, self.idx);
                return None;
            }
        } else if k + 1 < self.frame_bits {
            // data bits, then the parity bit, LSB first
            self.shift |= (level as u16) << (k - 1);
        } else {
            // the stop bit's centre: a high run counts from here (from the next sample when it reads low); a frame
            // before the idle run of `wait_idle` is not given
            (self.bit, self.next) = (IDLE, self.idx.wrapping_add(!level as u32));
            return self.synced.then(|| self.finish_frame(level));
        }
        self.bit = k + 1;
        self.next = self.centre(self.bit);
        None
    }

    fn finish_frame(&self, stop: bool) -> RawFrame {
        let mask = (1u16 << self.data_bits) - 1;
        let parity_ok = match self.parity {
            Parity::None => true,
            p => {
                let ones = (self.shift & (mask | (1 << self.data_bits))).count_ones();
                (ones % 2 == 0) == (p == Parity::Even)
            }
        };
        let end_q8 = self.start_q8 + self.period_q8 as u64 * self.frame_bits as u64;
        let end = ((end_q8 / 256).saturating_sub(1)).min(u32::MAX as u64) as u32;
        let start = (self.start_q8.div_ceil(256)).min(u32::MAX as u64) as u32;
        RawFrame { start, end, byte: (self.shift & mask) as u8, parity_ok, stop }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Uart {
    s: ByteSampler,
}

// RAM bound (unchanged by the sampler split): the UART is the sampler.
const _: () = assert!(core::mem::size_of::<Uart>() <= 32);

impl Uart {
    pub fn new(cfg: Config, th: Threshold) -> Result<Uart, CfgError> {
        Ok(Uart { s: ByteSampler::new(cfg, th)? })
    }

    /// A decoder with no config (a static's initial value: decode_job::DecodeJob::new; `new` replaces it).
    pub const fn empty() -> Uart {
        Uart { s: ByteSampler::empty() }
    }

    /// The read starts inside the record: no byte until the line was idle (`ByteSampler::wait_idle`).
    pub fn wait_idle(&mut self) {
        self.s.wait_idle()
    }

    /// Samples fed so far.
    #[cfg(test)]
    pub fn samples(&self) -> u32 {
        self.s.samples()
    }

    /// FIFO pops of the source lane (meas_stream::code), the next chunk of the record; bytes into `list`.
    pub fn feed_pops(&mut self, list: &mut EntryList, chunk: &[u16]) {
        self.feed(list, chunk)
    }

    /// Signed codes as u8 (the arena / replay form), the next chunk of the record; bytes into `list`.
    pub fn feed_codes(&mut self, list: &mut EntryList, chunk: &[u8]) {
        self.feed(list, chunk)
    }

    #[inline(always)]
    fn feed<S: Sample>(&mut self, list: &mut EntryList, chunk: &[S]) {
        for &s in chunk {
            if let Some(f) = self.s.step(s.v2(), !list.is_full()) {
                let fault = Fault::of(f.stop, f.parity_ok, Fault::Parity);
                list.push(Entry::uart(f.start, f.end, f.byte, fault));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HI: i8 = 50;
    const LO: i8 = -40;

    /// Samples of a line given as a bit string ('1' / '0'; spaces ignored), `rate` samples/s, `baud` bit/s; a small
    /// deterministic noise of +- 3 codes on each level.
    fn line(bits: &str, rate: u32, baud: u32) -> Vec<u8> {
        let b: Vec<bool> = bits.chars().filter(|c| !c.is_whitespace()).map(|c| c == '1').collect();
        let n = (b.len() as u64 * rate as u64 / baud as u64) as usize;
        (0..n)
            .map(|i| {
                let k = (i as u64 * baud as u64 / rate as u64) as usize;
                let noise = ((i * 7919) % 7) as i8 - 3;
                ((if b[k] { HI } else { LO }) + noise) as u8
            })
            .collect()
    }

    /// Square wave of `freq` Hz, `n` samples at `rate`, starting `phase` samples into a high half.
    fn square(freq: f64, rate: u32, n: usize, phase: f64) -> Vec<u8> {
        (0..n)
            .map(|i| {
                let t = (i as f64 + phase) * freq / rate as f64;
                (if t.fract() < 0.5 { HI } else { LO }) as u8
            })
            .collect()
    }

    fn cfg(baud: u32, bits: Bits, parity: Parity, rate: u32) -> Config {
        Config { baud, bits, parity, sample_rate: rate }
    }

    fn decode_chunked(c: Config, rec: &[u8], chunk: usize) -> (Vec<Entry>, bool) {
        let mut r = Range::new();
        for ch in rec.chunks(chunk) {
            r.add_codes(ch);
        }
        let mut u = Uart::new(c, r.threshold().unwrap()).unwrap();
        let mut l = EntryList::new();
        for ch in rec.chunks(chunk) {
            u.feed_codes(&mut l, ch);
        }
        (l.entries().to_vec(), l.is_full())
    }

    fn decode(c: Config, rec: &[u8]) -> Vec<Entry> {
        decode_chunked(c, rec, rec.len()).0
    }

    fn summary(e: &[Entry]) -> Vec<(u8, Fault)> {
        e.iter().map(|e| (e.byte(), e.fault)).collect()
    }

    const RATE: u32 = 1_000_000; // 104.17 samples per bit at 9600: a fractional bit period
    const BAUD: u32 = 9600;

    // Vector 1: 8N1 'A' = 0x41, LSB first 1000 0010, then 'z' = 0x7A, LSB first 0101 1110.
    const V1: &str = "1111 0 10000010 1 11 0 01011110 1 1111";
    // Vector 2: 8E1 0x03 (two ones -> parity 0) and 0x07 (three ones -> parity 1).
    const V2: &str = "1111 0 11000000 0 1 111 0 11100000 1 1 111";
    // Vector 3: 8O1 0x03 with parity bit 0 (odd needs 1) -> Parity; then 0x01 with parity bit 0 (one 1: ok).
    const V3: &str = "1111 0 11000000 0 1 111 0 10000000 0 1 111";
    // Vector 4: 7N1 'z' = 0x7A, 7 bits LSB first 0101 111; then 7E1 is not mixed: 'K' = 0x4B, 1101 001.
    const V4: &str = "1111 0 0101111 1 11 0 1101001 1 1111";

    /// UART-IDLE-LOW: an idle-low (RS-232 level) line carrying 55 A7 (8N1, every level swapped) read through CH Invert
    /// On. fe.rs `Channel::invert` negates the ADC samples (every reader of the record sees the negated trace) and
    /// the decoder holds no polarity of its own (a record of codes, 50 % threshold), so the negated codes decode as
    /// the normal line and the un-negated record (Invert Off) does not give 55 A7.
    #[test]
    fn idle_low_line_decodes_with_the_negated_record_only() {
        let normal = "1111 1111 0 10101010 1 0 11100101 1 1111 1111"; // 0x55 then 0xA7, LSB first
        let swapped: String = normal.chars().map(|c| match c { '0' => '1', '1' => '0', c => c }).collect();
        let raw = line(&swapped, RATE, BAUD);
        let negated: Vec<u8> = raw.iter().map(|&c| (c as i8).wrapping_neg() as u8).collect();
        let c = cfg(BAUD, Bits::Eight, Parity::None, RATE);
        assert_eq!(summary(&decode(c, &negated)), vec![(0x55, Fault::None), (0xA7, Fault::None)], "Invert On");
        let off = summary(&decode(c, &raw));
        assert_ne!(off.iter().map(|e| e.0).collect::<Vec<_>>(), vec![0x55, 0xA7], "Invert Off: {off:?}");
    }
    // Vector 5: 8N1 0x55 with the stop bit low (framing), line back high, then 0xA5 = LSB first 1010 0101 clean.
    const V5: &str = "1111 0 10101010 0 0 1111 0 10100101 1 1111";

    #[test]
    fn vector_8n1() {
        let e = decode(cfg(BAUD, Bits::Eight, Parity::None, RATE), &line(V1, RATE, BAUD));
        assert_eq!(summary(&e), vec![(0x41, Fault::None), (0x7A, Fault::None)]);
        // first start edge at bit 4 = sample 416.67 -> the first low sample 417
        assert_eq!(e[0].start, 417);
        // frame = 10 bits = 1041.7 samples
        assert!((e[0].end() as i64 - (417 + 1041)).abs() <= 1, "{:?}", e[0]);
    }

    /// UART-BAUD-HI: ARB UART 55 A7 at 230400 and 921600 baud (menu Baud indexes 8 and 12, bit 14 of the options word):
    /// the decoder config of the menu word decodes both bytes, and the bus label names the baud.
    #[test]
    fn menu_high_bauds_decode_55_a7() {
        use crate::decode_menu::{self as dm, DecodeItem, Protocol};
        const V: &str = "1111 0 10101010 1 11 0 11100101 1 1111"; // 0x55 then 0xA7, LSB first, 8N1
        let on = |p| dm::with_protocol(DecodeItem::OnOff.put(dm::DEFAULT, 1), p);
        for (index, baud) in [(8u8, 230_400u32), (12, 921_600), (15, 2_000_000)] {
            for p in [Protocol::Uart, Protocol::Modbus] {
                let o = DecodeItem::Baud.put(on(p), index);
                assert_eq!(dm::config(o, 16 * baud).baud, baud);
                let e = decode(dm::config(o, 16 * baud), &line(V, 16 * baud, baud));
                assert_eq!(summary(&e), vec![(0x55, Fault::None), (0xA7, Fault::None)], "{p:?} {baud}");
                assert_eq!(dm::bus_rate(o), baud);
            }
            let mut label = String::new();
            dm::label(&mut label, DecodeItem::Baud.put(on(Protocol::Uart), index)).unwrap();
            assert_eq!(label, std::format!("UART {baud} 8N1"));
        }
    }

    #[test]
    fn vector_8e1() {
        let e = decode(cfg(BAUD, Bits::Eight, Parity::Even, RATE), &line(V2, RATE, BAUD));
        assert_eq!(summary(&e), vec![(0x03, Fault::None), (0x07, Fault::None)]);
    }

    #[test]
    fn vector_8o1_parity_error() {
        let e = decode(cfg(BAUD, Bits::Eight, Parity::Odd, RATE), &line(V3, RATE, BAUD));
        assert_eq!(summary(&e), vec![(0x03, Fault::Parity), (0x01, Fault::None)]);
    }

    #[test]
    fn vector_7n1() {
        let e = decode(cfg(BAUD, Bits::Seven, Parity::None, RATE), &line(V4, RATE, BAUD));
        assert_eq!(summary(&e), vec![(0x7A, Fault::None), (0x4B, Fault::None)]);
    }

    #[test]
    fn vector_framing_error() {
        let e = decode(cfg(BAUD, Bits::Eight, Parity::None, RATE), &line(V5, RATE, BAUD));
        assert_eq!(summary(&e), vec![(0x55, Fault::Framing), (0xA5, Fault::None)]);
    }

    #[test]
    fn cut_frame_not_listed() {
        let rec = line(V1, RATE, BAUD);
        // cut in the second frame's data bits
        let e = decode(cfg(BAUD, Bits::Eight, Parity::None, RATE), &rec[..rec.len() - 800]);
        assert_eq!(summary(&e), vec![(0x41, Fault::None)]);
    }

    /// GEN square at baud/2 (uart55: 4800 Hz, 9600 8N1): every half period is one bit, 0x55 with 0 errors.
    #[test]
    fn square_55_at_half_baud() {
        for (rate, phase) in [(RATE, 30.0), (250_000, 0.0), (2_500_000, 77.3)] {
            let n = 60 * 10 * rate as usize / BAUD as usize; // ~60 frames
            let e = decode(cfg(BAUD, Bits::Eight, Parity::None, rate), &square(4800.0, rate, n, phase));
            assert!(e.len() >= 55, "rate {rate}: {} entries", e.len());
            assert!(e.iter().all(|e| e.byte() == 0x55 && e.fault == Fault::None), "rate {rate}: {e:?}");
            // consecutive frames: one start every 10 bits
            for w in e.windows(2) {
                let d = (w[1].start - w[0].start) as i64;
                let f = 10 * rate as i64 / BAUD as i64;
                assert!((d - f).abs() <= 2, "{w:?}");
            }
        }
    }

    /// A square too far from baud/2 for the stop bit: >= 1 framing error. Stop centre at 9.5 bits lands in a low
    /// half when floor(9.5 / r) is even, r = baud / (2 f): f in ~5053..5558 Hz or ~4042..4547 Hz at 9600.
    #[test]
    fn square_wrong_baud_framing() {
        for f in [5333.0, 4300.0] {
            let n = 30 * 10 * RATE as usize / BAUD as usize;
            let e = decode(cfg(BAUD, Bits::Eight, Parity::None, RATE), &square(f, RATE, n, 0.0));
            let framing = e.iter().filter(|e| e.fault == Fault::Framing).count();
            assert!(framing >= 1, "{f} Hz: {e:?}");
        }
    }

    /// Note for uartbad: 5000 Hz read as 9600 8N1 is within the re-syncing UART's tolerance (stop centre at 9.9
    /// half periods = high): 0x55, no error. A unit row expecting an error needs e.g. 5300 Hz.
    #[test]
    fn square_5000_hz_within_tolerance() {
        let n = 30 * 10 * RATE as usize / BAUD as usize;
        let e = decode(cfg(BAUD, Bits::Eight, Parity::None, RATE), &square(5000.0, RATE, n, 0.0));
        assert!(!e.is_empty());
        assert!(e.iter().all(|e| e.byte() == 0x55 && e.fault == Fault::None), "{e:?}");
    }

    #[test]
    fn chunk_sizes_equal() {
        let recs: Vec<(Config, Vec<u8>)> = vec![
            (cfg(BAUD, Bits::Eight, Parity::None, RATE), line(V1, RATE, BAUD)),
            (cfg(BAUD, Bits::Eight, Parity::Even, RATE), line(V2, RATE, BAUD)),
            (cfg(BAUD, Bits::Eight, Parity::Odd, RATE), line(V3, RATE, BAUD)),
            (cfg(BAUD, Bits::Seven, Parity::None, RATE), line(V4, RATE, BAUD)),
            (cfg(BAUD, Bits::Eight, Parity::None, RATE), line(V5, RATE, BAUD)),
            (cfg(BAUD, Bits::Eight, Parity::None, RATE), square(4800.0, RATE, 80_000, 11.0)),
            (cfg(BAUD, Bits::Eight, Parity::None, RATE), square(5333.0, RATE, 40_000, 0.0)),
        ];
        for (i, (c, rec)) in recs.iter().enumerate() {
            let whole = decode_chunked(*c, rec, rec.len());
            assert!(!whole.0.is_empty(), "record {i}");
            assert_eq!(decode_chunked(*c, rec, 1), whole, "record {i} chunk 1");
            assert_eq!(decode_chunked(*c, rec, 7), whole, "record {i} chunk 7");
            assert_eq!(decode_chunked(*c, rec, 2048), whole, "record {i} chunk 2048");
        }
    }

    /// FIFO pops (sign-extended codes) decode like the u8 codes.
    #[test]
    fn pops_equal_codes() {
        let rec = line(V1, RATE, BAUD);
        let pops: Vec<u16> = rec.iter().map(|&c| c as i8 as i16 as u16).collect();
        let mut r = Range::new();
        r.add_pops(&pops);
        let th = r.threshold().unwrap();
        let mut u = Uart::new(cfg(BAUD, Bits::Eight, Parity::None, RATE), th).unwrap();
        let mut l = EntryList::new();
        for ch in pops.chunks(5) {
            u.feed_pops(&mut l, ch);
        }
        assert_eq!(l.entries(), decode(cfg(BAUD, Bits::Eight, Parity::None, RATE), &rec).as_slice());
        assert_eq!(u.samples(), rec.len() as u32);
    }

    #[test]
    fn list_full_overflow() {
        let (e, ovf) = decode_chunked(cfg(BAUD, Bits::Eight, Parity::None, RATE), &square(4800.0, RATE, 80_000, 0.0), 2048);
        assert_eq!(e.len(), MAX_ENTRIES);
        assert!(ovf);
        let (e, ovf) = decode_chunked(cfg(BAUD, Bits::Eight, Parity::None, RATE), &line(V1, RATE, BAUD), 2048);
        assert_eq!(e.len(), 2);
        assert!(!ovf);
    }

    #[test]
    fn threshold_rules() {
        let mut r = Range::new();
        assert_eq!(r.threshold(), None);
        r.add_codes(&[3u8, 5, 2, 9]);
        assert_eq!(r.threshold(), None, "swing 7 codes < MIN_SWING_CODES");
        let t = Range::from_codes(-40, 50).threshold().unwrap();
        // mid = 5 codes = 10 in v2; swing 90 codes = 180 v2; band +- 180 / 16 = 11
        assert_eq!(t, Threshold { lo2: -1, hi2: 21 });
    }

    #[test]
    fn config_errors() {
        let t = Threshold { lo2: 0, hi2: 10 };
        assert!(matches!(Uart::new(cfg(0, Bits::Eight, Parity::None, RATE), t), Err(CfgError::Zero)));
        assert!(matches!(
            Uart::new(cfg(500_000, Bits::Eight, Parity::None, RATE), t),
            Err(CfgError::TooFewSamplesPerBit)
        ));
    }

    /// The generator's UART test stimulus (decode_patterns::PATTERNS[0], GEN BITS0: 16 idle bits, 55 A7 3C E1 back to
    /// back, idle to 96 bits, repeating at 9600 baud) sampled at `rate` from line time `t0_bits` (in bits) on: the
    /// window of a held record whose first sample lands `t0_bits` into the pattern.
    fn gen_uart(rate: u32, t0_bits: f64, n: usize) -> Vec<u8> {
        let p = &crate::decode_patterns::PATTERNS[0];
        (0..n)
            .map(|i| {
                let t = t0_bits + i as f64 * BAUD as f64 / rate as f64;
                let k = (t.floor() as usize) % p.nbits as usize;
                let noise = ((i * 7919) % 7) as i8 - 3;
                ((if p.level(k) { HI } else { LO }) + noise) as u8
            })
            .collect()
    }

    /// Leading entries of a window decode that are not a true frame (start within half a bit of a pattern frame
    /// start and the byte that frame carries), window start `t0_bits` into the pattern.
    fn misframed_leading(rate: u32, t0_bits: f64) -> (usize, Vec<u8>) {
        misframed_leading_w(rate, t0_bits, false).0
    }

    /// `misframed_leading` of a decoder that waits for the idle run (`wait`, `Uart::wait_idle`), and the entries.
    fn misframed_leading_w(rate: u32, t0_bits: f64, wait: bool) -> ((usize, Vec<u8>), Vec<Entry>) {
        let p = &crate::decode_patterns::PATTERNS[0];
        let rec = gen_uart(rate, t0_bits, 30_000);
        let c = cfg(BAUD, Bits::Eight, Parity::None, rate);
        let mut u = Uart::new(c, Range::from_codes(LO, HI).threshold().unwrap()).unwrap();
        if wait {
            u.wait_idle();
        }
        let mut l = EntryList::new();
        u.feed_codes(&mut l, &rec);
        let spb = rate as f64 / BAUD as f64;
        let good = |e: &Entry| {
            let t = t0_bits + e.start as f64 / spb; // line time of the entry start, bits
            let m = (t / p.nbits as f64).floor();
            (0..4).any(|k| {
                let fs = m * p.nbits as f64 + p.start_bit as f64 + 10.0 * k as f64;
                (t - fs).abs() <= 0.5 + 1.0 / spb && e.byte() == p.data[k] && e.fault == Fault::None
            })
        };
        let e = l.entries();
        let n = e.iter().take_while(|e| !good(e)).count();
        assert!(e[n..].iter().all(good), "t0 {t0_bits}: a mis-framed entry after the first good one");
        ((n, e[..n].iter().map(|e| e.byte()).collect()), e.to_vec())
    }

    /// DECODE-LIVE-PREROLL: the same starts with `wait_idle` list no mis-framed byte; the first entry is the first
    /// frame after the burst's idle gap (pattern bit 96 + 16), every later frame is listed.
    #[test]
    fn wait_idle_drops_the_misframed_bytes() {
        let p = &crate::decode_patterns::PATTERNS[0];
        for rate in [50_000u32, RATE] {
            let spb = rate as f64 / BAUD as f64;
            for k in 0..4 {
                for b in 0..10 {
                    for frac in [0.25, 0.75] {
                        let t0 = 16.0 + 10.0 * k as f64 + b as f64 + frac;
                        let ((n, bytes), e) = misframed_leading_w(rate, t0, true);
                        assert_eq!(n, 0, "rate {rate} t0 {t0}: {bytes:02X?}");
                        let first = t0 + e[0].start as f64 / spb;
                        assert!((first - (p.nbits as f64 + 16.0)).abs() <= 0.5 + 1.0 / spb, "rate {rate} t0 {t0}: first at bit {first}");
                    }
                }
            }
            // a start on idle line long enough (bit 0 of the pattern: 16 idle bits) lists the burst from its first frame
            let ((n, _), e) = misframed_leading_w(rate, 0.0, true);
            assert_eq!((n, e[0].byte()), (0, 0x55), "rate {rate}");
            assert!((e[0].start as f64 / spb - 16.0).abs() <= 0.5 + 1.0 / spb);
            // without the wait the same decoder lists the same frames there (wait_idle changes only the leading rows)
            assert_eq!(misframed_leading_w(rate, 0.0, false).1, e, "rate {rate}");
        }
    }

    /// DECODE-SCPI-UNIT window edge (S9 exit run, window 55 1A 0A 55 A7 ..): a decode STARTING at a sample inside a
    /// frame of the back-to-back burst locks on a data bit's falling edge and mis-frames until the burst's idle gap:
    /// up to 3 bytes (start in bit 0..1 of the first frame: 55 1A 0A, the unit's bytes). Prints the mis-framed leading
    /// bytes per start bit (0..9 of frames 0..3). The held window decode does not start there (decode_job pre-roll,
    /// test `held_window_cut_inside_a_frame_keeps_the_record_framing`).
    #[test]
    fn window_start_in_burst_misframes() {
        for rate in [50_000u32, RATE] {
            let mut worst = 0;
            for k in 0..4 {
                for b in 0..10 {
                    for frac in [0.25, 0.75] {
                        let t0 = 16.0 + 10.0 * k as f64 + b as f64 + frac;
                        let (n, bytes) = misframed_leading(rate, t0);
                        println!("rate {rate} frame {k} bit {b}+{frac}: {n} misframed {bytes:02X?}");
                        worst = worst.max(n);
                    }
                }
            }
            println!("rate {rate}: worst {worst}");
            assert_eq!(worst, 3, "rate {rate}");
            assert_eq!(misframed_leading(rate, 16.5), (3, vec![0x55, 0x1A, 0x0A]), "rate {rate}: the unit's window");
        }
    }

    /// RAM bound (host = 64-bit; the target layout is the same: no pointers, u64 aligned to 8 on both; the const assert
    /// beside `IDLE` checks the target build).
    #[test]
    fn ram_size() {
        assert_eq!(core::mem::size_of::<Entry>(), 12);
        // The 64-entry list moved to decode_list::EntryList (772 B, owned by the job): was 808 = list + state
        assert_eq!(core::mem::size_of::<Uart>(), 32);
        assert_eq!(core::mem::size_of::<Range>(), 4);
    }
}
