//! Finds the baud rate of a UART line from the lengths of its pulses: at the right rate of `BAUDS`
//! nearly every pulse is a whole number of bits and some are one bit long. Both levels count alike,
//! so the line may idle high or low. One glitch changes at most three pulses: one glitch names no
//! wrong rate. Two rates 8.5 % apart fit the same pulses: the mean length of the one-bit pulses
//! tells them apart.
//! Pure, `no_std`, within the 64 B of a decoder state.
use crate::decode::edges::Edges;
use crate::decode::job::DECODER_MAX;
use crate::decode::level::{CfgError, MIN_SAMPLES_PER_BIT, Threshold};
use crate::decode::menu::{BAUD_UNIT, BAUD_UNITS, BAUDS};

/// Why no rate is named.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotFound {
    /// Fewer than `MIN_PULSES` whole pulses.
    FewPulses,
    /// No rate fits the pulses, or none of them is one bit long.
    NoRate,
    /// Under `MIN_SAMPLES_PER_BIT` samples per bit, or too few pulses to tell two close rates
    /// apart at this sample rate.
    TooSlow,
    /// The input is not decoded: Decode off, the channel off, Peak.
    NoInput,
    /// The two records of a search did not come in time.
    NoRecords,
    /// A decode log runs: a search takes records from it, and a new rate changes its rows.
    DecodeLog,
}

/// Fewest pulses that name a rate: under it a chance fit is likely.
const MIN_PULSES: u8 = 8;
/// The counts are halved here, so a miss (2 at most per pulse) never overflows its byte.
const HALVE_AT: u8 = 120;
/// 1 bit, and the longest pulse inside a frame (start, 8 data, parity) with half a bit of margin; a
/// longer one is a pause and says nothing.
const BIT_Q16: u32 = 1 << 16;
const LONGEST_Q16: u32 = 10 * BIT_Q16 + BIT_Q16 / 2;
/// The rates of `BAUDS` that come in pairs 8.5 % apart (230400 and 250000, and twice and four times
/// these): the first one, and how many pairs follow it.
const CLOSE_FIRST: usize = 8;
const CLOSE_PAIRS: usize = 3;
const _: () = {
    let mut k = CLOSE_FIRST;
    while k < CLOSE_FIRST + 2 * CLOSE_PAIRS {
        assert!(BAUDS[k + 1] < BAUDS[k] / 10 * 11);
        k += 2;
    }
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
struct Tally {
    /// Pulses of one bit.
    singles: u8,
    /// Pulses that are no whole number of bits. One shorter than a bit counts twice: a pause after
    /// a stop bit can have any length, but none under one bit.
    misses: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BaudFind {
    edges: Edges,
    /// Per rate of `BAUDS`.
    tally: [Tally; BAUDS.len()],
    pulses: u8,
    /// Per pair of close rates and level (low, high): how much longer than one bit the one-bit
    /// pulses are, summed over both rates, in 1/32 bit. Per level: a stop bit with a short pause
    /// lengthens the pulses of the idle level only.
    excess: [[i8; 2]; CLOSE_PAIRS],
}
const _: () = assert!(core::mem::size_of::<BaudFind>() <= DECODER_MAX);

impl BaudFind {
    pub fn new(sample_rate: u32, th: Threshold) -> Result<BaudFind, CfgError> {
        let edges = Edges::new(sample_rate, 0, th)?;
        let tally = [Tally::default(); BAUDS.len()];
        Ok(BaudFind { edges, tally, pulses: 0, excess: [[0; 2]; CLOSE_PAIRS] })
    }

    /// The next samples (FIFO pops) of the record, in order, any number per call.
    pub fn feed_pops(&mut self, pops: &[u16]) {
        let mut pops = pops.iter();
        while let Some(e) = self.edges.next_edge(&mut pops) {
            // the first pulse began before the record
            if e.from != 0 {
                self.add(e.at - e.from, !e.rising);
            }
        }
    }

    /// A pulse of `n` samples; `high` = its level.
    fn add(&mut self, n: u32, high: bool) {
        // bits at BAUD_UNIT, x 2^32; a pulse too long for the slowest rate is a pause for all
        let unit_bits = (u64::from(n) << 32) * u64::from(BAUD_UNIT) / u64::from(self.edges.rate());
        if (unit_bits * u64::from(BAUD_UNITS[0])) >> 16 > u64::from(LONGEST_Q16) {
            return;
        }
        if self.pulses == HALVE_AT {
            self.pulses /= 2;
            for t in &mut self.tally {
                *t = Tally { singles: t.singles / 2, misses: t.misses / 2 };
            }
            self.excess = self.excess.map(|levels| levels.map(|e| e / 2));
        }
        self.pulses += 1;
        for (k, (t, unit)) in self.tally.iter_mut().zip(BAUD_UNITS).enumerate() {
            let bits_q16 = ((unit_bits * u64::from(unit)) >> 16) as u32;
            if bits_q16 > LONGEST_Q16 {
                continue;
            }
            let whole = ((bits_q16 + BIT_Q16 / 2) >> 16).max(1);
            // the edges fall between samples, rise and fall differ, the sender's clock is off
            let slack = bits_q16 / n * 2 / 3 + BIT_Q16 / 16 + whole * (BIT_Q16 / 50);
            let off = bits_q16 as i32 - (whole * BIT_Q16) as i32;
            if off.unsigned_abs() > slack {
                t.misses += if bits_q16 < BIT_Q16 { 2 } else { 1 };
            } else if whole == 1 {
                t.singles += 1;
            }
            // a one-bit pulse of the other rate of the pair counts too, or the sum leans to one
            let pair = k.wrapping_sub(CLOSE_FIRST) / 2;
            let one_bit = whole == 1 && off.unsigned_abs() <= slack + BIT_Q16 / 10;
            if let Some(levels) = self.excess.get_mut(pair).filter(|_| one_bit) {
                let e = &mut levels[usize::from(high)];
                *e = e.saturating_add(((off + (1 << 10)) >> 11) as i8);
            }
        }
    }

    /// The index in `BAUDS` of the rate of the pulses fed.
    pub fn found(&self) -> Result<u8, NotFound> {
        if self.pulses < MIN_PULSES {
            return Err(NotFound::FewPulses);
        }
        let share = self.pulses / 4;
        let (index, best) = (0u8..)
            .zip(self.tally)
            .filter(|(_, t)| t.singles > share)
            .min_by_key(|(_, t)| t.misses)
            .filter(|(_, t)| t.misses <= share)
            .ok_or(NotFound::NoRate)?;
        let per_bit_q4 = (u64::from(self.edges.rate()) << 4) / u64::from(BAUDS[usize::from(index)]);
        if per_bit_q4 < u64::from(MIN_SAMPLES_PER_BIT) << 4 {
            return Err(NotFound::TooSlow);
        }
        let pair = usize::from(index).wrapping_sub(CLOSE_FIRST) / 2;
        let Some(&[low, high]) = self.excess.get(pair) else { return Ok(index) };
        // A pulse is off by up to a sample, the sum of n of them by about 0.4 x root n: under
        // root n samples the sum may have the wrong sign.
        let sum = i16::from(low) + i16::from(high);
        let samples_q4 = u64::from(sum.unsigned_abs()) * per_bit_q4 / (2 * 32);
        let clear = samples_q4 * samples_q4 > u64::from(best.singles) << 8;
        if !clear || low.signum() != high.signum() {
            return Err(NotFound::TooSlow);
        }
        Ok((CLOSE_FIRST + 2 * pair) as u8 + u8::from(sum < 0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::level::Range;
    extern crate std;
    use std::{vec, vec::Vec};

    /// The line levels of `bytes` in 8N1, idle high, each followed by `pause` bits of idle.
    fn frames(bytes: &[u8], pause: f64) -> Vec<(bool, f64)> {
        let mut line = vec![(true, 25.3)];
        for b in bytes {
            line.push((false, 1.0));
            line.extend((0..8).map(|i| (b >> i & 1 == 1, 1.0)));
            line.push((true, 1.0 + pause));
        }
        line.push((true, 25.0));
        line
    }

    /// The samples of `line` at `rate` samples/s, +-50 codes.
    fn sampled(line: &[(bool, f64)], baud: u32, rate: u32) -> Vec<i8> {
        let per_bit = f64::from(rate) / f64::from(baud);
        let (mut out, mut end) = (Vec::new(), 0.0);
        for &(high, bits) in line {
            end += bits * per_bit;
            out.resize(end as usize, if high { 50 } else { -50 });
        }
        out
    }

    fn find(samples: &[i8], rate: u32) -> Result<u32, NotFound> {
        let pops: Vec<u16> = samples.iter().map(|&c| i16::from(c) as u16).collect();
        let mut range = Range::new();
        range.add_pops(&pops);
        let mut f = BaudFind::new(rate, range.threshold().unwrap()).unwrap();
        pops.chunks(64).for_each(|p| f.feed_pops(p));
        f.found().map(|k| BAUDS[usize::from(k)])
    }

    /// The record of a line that idles low.
    fn negated(rec: &[i8]) -> Vec<i8> {
        rec.iter().map(|c| -c).collect()
    }

    const TEXT: [u8; 4] = [0x55, 0xA7, 0x3C, 0xE1];

    /// The two lowest rates of the 1 / 2.5 / 5 ladder with at least `per_bit` samples per bit.
    fn sample_rates(baud: u32, per_bit: u32) -> impl Iterator<Item = u32> {
        (3..9)
            .flat_map(|e| [10, 25, 50].map(|m| m * 10u32.pow(e - 1)))
            .filter(move |&r| r / baud >= per_bit)
            .take(2)
    }

    /// The bus row would show wrong bytes after Find.
    #[test]
    fn every_rate_is_found() {
        for baud in BAUDS {
            for rate in sample_rates(baud, 10) {
                let rec = sampled(&frames(&TEXT.repeat(2), 0.0), baud, rate);
                assert_eq!(find(&rec, rate), Ok(baud), "at {rate}");
            }
        }
    }

    /// A slow sender pauses for any time after a byte.
    #[test]
    fn pauses_between_the_bytes_do_not_hide_the_rate() {
        for pause in [0.4, 1.5, 3.3, 7.45, 40.0] {
            let rec = sampled(&frames(&TEXT.repeat(4), pause), 115_200, 2_500_000);
            assert_eq!(find(&rec, 2_500_000), Ok(115_200), "{pause}");
        }
    }

    /// One glitch anywhere, 1 sample to 1 bit long, gives the right rate or none.
    #[test]
    fn one_glitch_names_no_wrong_rate() {
        let rec = sampled(&frames(&TEXT, 0.0), 9600, 250_000);
        for (at, len) in (1..rec.len() - 30).flat_map(|at| [1, 2, 5, 9, 13, 26].map(|l| (at, l))) {
            let mut hit = rec.clone();
            hit[at..at + len].iter_mut().for_each(|c| *c = -*c);
            let got = find(&hit, 250_000);
            assert!(matches!(got, Ok(9600) | Err(_)), "{at} {len} {got:?}");
        }
        let mut idle = vec![50; 5000];
        idle[2000..2005].fill(-50);
        assert_eq!(find(&idle, 250_000), Err(NotFound::FewPulses));
    }

    /// '<' has pulses of 3, 4 and 2 bits only: half the rate must not be named.
    #[test]
    fn a_text_without_a_single_bit_pulse_names_no_rate() {
        for baud in BAUDS {
            let rate = baud * 20;
            let rec = sampled(&frames(&[b'<'; 12], 20.0), baud, rate);
            assert_eq!(find(&rec, rate), Err(NotFound::NoRate), "{baud}");
        }
    }

    /// Any byte sent again and again: never a wrong rate, unless its pulses are those of a slower
    /// line (all of them multiples of 2 or more bits).
    #[test]
    fn a_repeated_byte_names_no_wrong_rate() {
        for (byte, pause) in (0..=255u8).flat_map(|b| [0.0, 0.5, 20.0].map(|p| (b, p))) {
            let line = frames(&[byte; 12], pause);
            let mut runs: Vec<u32> = Vec::new();
            let mut last = true;
            for &(high, _) in &line[1..11] {
                if high == last && !runs.is_empty() {
                    *runs.last_mut().unwrap() += 1;
                } else {
                    runs.push(1);
                }
                last = high;
            }
            if pause != 0.0 {
                runs.pop();
            }
            let slower_line = (2..10).any(|m| runs.iter().all(|r| r % m == 0));
            for baud in [38_400, 57_600, 115_200, 230_400, 1_000_000] {
                let rec = sampled(&line, baud, baud * 12);
                for got in [&rec, &negated(&rec)].map(|r| find(r, baud * 12)) {
                    let right = slower_line || got == Ok(baud) || got.is_err();
                    assert!(right, "{byte:#x} {pause} {got:?}");
                }
            }
        }
    }

    /// 230400 and 250000 at the instrument's own sample rates, the sender's clock up to 1.5 % off:
    /// told apart from 10 samples per bit on over 80 bytes, never mixed up with less.
    #[test]
    fn two_close_rates_are_not_mixed_up() {
        for baud in [230_400, 250_000, 460_800, 500_000, 921_600, 1_000_000] {
            for (rate, off, texts) in [1u32, 5, 25, 50, 125]
                .into_iter()
                .flat_map(|m| [100_000, 500_000, 1_000_000].map(|r| m * r))
                .flat_map(|r| [-15i32, 0, 15].map(|o| (r, o)))
                .flat_map(|(r, o)| [1, 2, 3, 20].map(|t| (r, o, t)))
            {
                let sent = (baud as i32 + baud as i32 / 1000 * off) as u32;
                let rec = sampled(&frames(&TEXT.repeat(texts), 0.0), sent, rate);
                let got = find(&rec, rate);
                let told = got == Ok(baud) || got.is_err() && (rate / baud < 10 || texts < 20);
                assert!(told, "{baud} {off} at {rate}, {texts} texts: {got:?}");
                let low = find(&negated(&rec), rate);
                assert!(
                    low == Ok(baud) || low.is_err(),
                    "idle low, {baud} {off} at {rate}: {low:?}"
                );
            }
        }
    }

    /// Noise without a signal, a line at a rate that is not in the list, and 2 samples per bit.
    #[test]
    fn what_fits_no_rate_names_none() {
        let mut x = 1u32;
        let noise: Vec<i8> = (0..8192)
            .map(|_| {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (x >> 27) as i8 - 16
            })
            .collect();
        for rate in [10_000, 1_000_000, 25_000_000] {
            assert!(find(&noise, rate).is_err(), "{rate}");
        }
        for baud in [2000, 7200, 28_800, 31_250] {
            assert!(find(&sampled(&frames(&TEXT, 0.0), baud, 500_000), 500_000).is_err(), "{baud}");
        }
        for baud in BAUDS {
            let rec = sampled(&frames(&TEXT.repeat(8), 0.0), baud, baud * 2);
            assert!(find(&rec, baud * 2).is_err(), "{baud}");
        }
    }
}
