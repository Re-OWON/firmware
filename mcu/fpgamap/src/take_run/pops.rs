//! The FIFO pops of the take-run steps (`steps`): bursts, the Math stream, decode pairs, the
//! measure states and the run means.

use super::arena::{Plain, view_mut};
use super::*;
use scope_core::channel::ChannelId;
use scope_core::window::Fmt;

mod cold;
pub(super) use cold::start_timing;
use cold::tone_cfg;

// SAFETY: bytes: any bits are valid, no padding.
unsafe impl Plain for KeptCodes {}

/// The read-0 codes of one lane.
pub(super) type KeptCodes = [u8; scope_core::take::MEASURE_MAX_POPS as usize];

/// Capture the running means of the record a run takes, into `out` (measure::Update::run_mean).
/// Read at the run's first take: a running acquisition's take freezes the newest record, whose mean
/// window (at least measure::RUN_MEAN_PS, 0.27 s on a settled input) ended up to 0.27 s
/// ago. A held record keeps the means of its first
/// take for every later run of the same record generation: the input may change after the STOP, and
/// the readings of a held record must not follow it. Whether the means are of the signal in the
/// record at all (a burst, a Normal record long after its trigger) is decided from the record
/// (`Update::run_mean_is_of_the_record`), not here. Use: once per run.
#[inline(never)]
pub(super) fn capture_run_means<B: Bus>(
    bus: &mut B,
    setup: &Setup,
    rec: RecordView,
    out: &mut Option<[i8; 2]>,
    held_record: &mut Option<super::HeldRecord>,
) {
    let gen = rec.record_gen();
    if out.is_some() {
        return; // a later take of the same run (read 1)
    }
    let held = crate::start::held(&rec, setup, bus.read_row(regs::STATUS));
    let means = match *held_record {
        Some(h) if held && h.gen == gen => h.means,
        _ => {
            let means = ChannelId::each(|ch| crate::acquire::trig_mean(bus, ch));
            if held {
                *held_record = Some(super::HeldRecord { gen, means, crossing: None });
            }
            means
        }
    };
    *out = Some(means);
}

/// One-read measure: the kept read-0 codes of `lane` = its arena half (`Lane::half`,
/// MEASURE_MAX_POPS bytes); None unless the run owns the arena and its plan keeps codes there
/// (scope_core::take::Plan::codes_in_arena). `owner` = Results::arena_owner(true). The slice
/// borrows `arena` (main loop only, inside a run: `poll`).
#[inline(always)] // a select of the half, smaller in its callers
pub(super) fn kept_codes<'r>(
    arena: &'r mut Arena,
    plan: &Plan,
    lane: Lane,
    owner: scope_core::take::Owner,
) -> Option<&'r mut [u8]> {
    const { assert!(2 * size_of::<KeptCodes>() <= scope_core::take::ARENA_BYTES) };
    if owner != scope_core::take::Owner::Run || !plan.codes_in_arena() {
        return None;
    }
    // the run owns the arena (checked above); a half is ARENA_POINTS codes of i16
    let (first, second) = arena.as_flattened_mut().split_at_mut(ARENA_POINTS);
    let half = if lane.half() == 0 { first } else { second };
    Some(view_mut::<KeptCodes>(half))
}

/// The Levels of a lane's measure read 0 of `total` pops, before its first pop.
#[cfg_attr(target_os = "none", optimize(size))] // once per read, not per sample
pub(super) fn levels_state(
    tone_uhz: Option<NonZeroU64>,
    lane: Lane,
    setup: &Setup,
    total: u32,
    rail: Rail,
) -> MeasState {
    MeasState::LevelHistogram(match lane {
        Lane::Math => LevelHistogram::of_math(),
        _ => LevelHistogram::of_channel(rail, tone_cfg(tone_uhz, setup, total)),
    })
}

/// End of a read of `lane`: its state becomes the result so far. Math's is kept in `math` too
/// (`Results::math_result`).
pub(super) fn finish_state(state: &mut MeasState, lane: Lane, math: &mut Option<LaneResult>) {
    let result = match state {
        MeasState::Idle | MeasState::MathChannels(_) => None,
        MeasState::LevelHistogram(l) => {
            l.finish().map(|levels| LaneResult { levels, timing: None })
        }
        MeasState::Timing { levels, timing } => {
            Some(LaneResult { levels: *levels, timing: Some(timing.finish()) })
        }
        MeasState::Done(r) => Some(*r), // a flat record: read 1 found no timing to start
    };
    *state = result.map_or(MeasState::Idle, MeasState::Done);
    if lane == Lane::Math {
        *math = result;
    }
}

/// Pops staged per meas_stream::add call (chunk-invariant, meas_stream test chunk_invariant).
pub const STAGE: usize = 64;
/// Pops per DMA piece (two on the stack = 512 B; the stack-frame check, limit 1 KB per frame).
pub(super) const DMA_STAGE: usize = 128;

/// Pops `count` elements of `fifo` in pieces of N, the burst (fw: DMA) filling the next piece while
/// `consume(offset, piece)` runs on the current one (FIFO order kept: one transfer at a time, each
/// started after the previous one ended). The burst is idle at every return (fw: the display push
/// and the debug reads find the DMA free; Dma::wait disables the channel on an error too). Ok =
/// `clock` cycles spent waiting for the burst.
// hot per-sample path, instantiated in fw (fw crate at "z")
#[cfg_attr(target_os = "none", optimize(speed))]
pub(crate) fn pop_burst<const N: usize, T: Burst>(
    io: &mut T,
    clock: StepClock,
    fifo: regs::Fifo,
    count: usize,
    mut consume: impl FnMut(usize, &[u16]),
) -> Result<u32, T::Error> {
    if count == 0 {
        return Ok(0);
    }
    let mut bufs = [[0u16; N]; 2];
    let mut wait = 0u32;
    // the first piece lands before anything is consumed
    let t0 = clock.now();
    io.read_while(fifo, &mut bufs[0][..count.min(N)], || ())?;
    wait = wait.wrapping_add(clock.now().wrapping_sub(t0));
    let (mut at, mut cur) = (0, 0);
    while at < count {
        let n = (count - at).min(N);
        let (x, y) = bufs.split_at_mut(1);
        let (now, next) = if cur == 0 { (&x[0], &mut y[0]) } else { (&y[0], &mut x[0]) };
        if at + n < count {
            // the next piece is read while the current one is consumed; the wait is what is left
            // after that
            let mut consumed = 0;
            io.read_while(fifo, &mut next[..(count - at - n).min(N)], || {
                consume(at, &now[..n]);
                consumed = clock.now();
            })?;
            wait = wait.wrapping_add(clock.now().wrapping_sub(consumed));
        } else {
            consume(at, &now[..n]);
        }
        (at, cur) = (at + n, cur ^ 1);
    }
    Ok(wait)
}

/// Takes the pieces of `pop_each`: `piece(lane, offset, points)` . The reads share one body of
/// `pop_each_to` and call the taker through its table, once per piece and never per point (an own
/// trait and not `dyn FnMut`: that table holds a second body of each closure, fast flash).
pub(super) trait LaneTake {
    /// The rail to look for in the FIFO words of the pieces; None = not looked for.
    #[inline(always)]
    fn rail(&self) -> Option<Rail> {
        None
    }

    /// The words of the next pieces reach that rail in their low, in their high bytes.
    #[inline(always)]
    fn reached(&mut self, _: [bool; 2]) {}

    /// The sums of the next pieces' codes in their low, in their high bytes (a DUAL record in which
    /// a rail is looked for).
    #[inline(always)]
    fn summed(&mut self, _: &[CodeSums; 2]) {}

    fn piece(&mut self, lane: Lane, off: usize, points: &[u16]);
}

impl<F: FnMut(Lane, usize, &[u16])> LaneTake for F {
    #[inline(always)]
    fn piece(&mut self, lane: Lane, off: usize, points: &[u16]) {
        self(lane, off, points);
    }
}

/// A taker of pieces that looks for a rail in the FIFO words on the way.
pub(super) struct RailWatch<F> {
    pub(super) take: F,
    /// None = not looked for.
    pub(super) rail: Option<Rail>,
    /// `Rail::reached_in` of the words so far.
    pub(super) reached: [bool; 2],
    /// `LaneTake::summed` so far.
    pub(super) sums: [CodeSums; 2],
}

impl<F: FnMut(Lane, usize, &[u16])> LaneTake for RailWatch<F> {
    fn rail(&self) -> Option<Rail> {
        self.rail
    }

    fn reached(&mut self, [low, high]: [bool; 2]) {
        self.reached = [self.reached[0] | low, self.reached[1] | high];
    }

    fn summed(&mut self, [low, high]: &[CodeSums; 2]) {
        self.sums[0].add(low);
        self.sums[1].add(high);
    }

    #[inline(always)]
    fn piece(&mut self, lane: Lane, off: usize, points: &[u16]) {
        (self.take)(lane, off, points);
    }
}

/// What `pop_each` tells of its points.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Popped {
    /// Clock cycles spent waiting for the burst.
    pub(super) wait: u32,
    /// `chan_math::PairStream::clipped` of the Math points; false without them.
    pub(super) math_clipped: bool,
}

/// How `pop_each` hands on the FIFO words.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Layout {
    /// One point of both channels per word, split into the two places.
    Dual,
    /// Two points of the one channel per word, both places get them.
    Single,
    /// The words of a DUAL record as they are, in pieces of DMA_STAGE and not split: for CH1 alone
    /// (every taker of points reads the low byte, meas_stream::code, and that is the CH1 code; the
    /// 16K FFT pops 32768 words a run) and for the decode pairs (a word is the pair).
    Words(Lane),
}

/// The points of the FIFO words `words`: a word is one point of both channels (CH1 low byte, CH2
/// high byte), or in a SINGLE record (`single`) two points of the one channel, which both places
/// get. The words of a DUAL record are held against the rail of `take` and summed in the same loop.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(speed))] // hot per-sample path
#[expect(
    clippy::chunks_exact_to_as_chunks,
    reason = "the chunk size is the record layout of the data (words / pairs on the wire or in the arena)"
)]
fn split_words(
    single: bool,
    words: &[u16],
    [a, b]: &mut [[u16; STAGE]; 2],
    take: &mut dyn LaneTake,
) {
    if single {
        for ((a, b), &w) in
            a.as_chunks_mut::<2>().0.iter_mut().zip(b.chunks_exact_mut(2)).zip(words)
        {
            (a[0], a[1]) = (w & 0xFF, w >> 8);
            (b[0], b[1]) = (w & 0xFF, w >> 8);
        }
    } else if let Some(rail) = take.rail() {
        let (mut bits, mut sums) = (0, [CodeSums::NONE; 2]);
        split_dual(words, a, b, |w| {
            bits |= rail.reach(w);
            CodeSums::add_words(&mut sums, w);
        });
        take.reached(Rail::reached_bytes(bits));
        take.summed(&sums);
    } else {
        split_dual(words, a, b, |_| {});
    }
}

/// `split_words` of a DUAL record; `see` gets the words, two at a time, a last odd one twice.
#[inline(always)] // a loop of its own for each `see`
fn split_dual(words: &[u16], a: &mut [u16; STAGE], b: &mut [u16; STAGE], mut see: impl FnMut(u32)) {
    // two words per step: one 32-bit load, two 32-bit stores
    let (pairs, last) = words.as_chunks::<2>();
    for ((a, b), w) in a.as_chunks_mut::<2>().0.iter_mut().zip(b.as_chunks_mut::<2>().0).zip(pairs)
    {
        let w = u32::from(w[0]) | u32::from(w[1]) << 16;
        see(w);
        // SAFETY: `a` and `b` are arrays of two u16 = 4 bytes each, the write needs no
        // alignment; the low half of the value is the first element (little endian, host and
        // M4). As two u16 stores the CH2 half stays split.
        unsafe {
            a.as_mut_ptr().cast::<u32>().write_unaligned(w & 0x00FF_00FF);
            b.as_mut_ptr().cast::<u32>().write_unaligned(w >> 8 & 0x00FF_00FF);
        }
    }
    if let [w] = *last {
        see(u32::from(w) * 0x1_0001);
        let k = words.len() - 1;
        (a[k], b[k]) = (w & 0xFF, w >> 8);
    }
}

/// Pops `count` points of the plan lanes `lanes` in one pass: `consume(lane, offset, points)` per
/// piece and lane, one code per u16 (low byte). A channel gets its own points, `Lane::Math` the
/// math codes of both, in a PEAK record (`fmt`) the bounds of each pair
/// (chan_math::PairStream::lane_b_pops; `math` None = the caller's error,
/// checked before), `Lane::DecodePairs` the FIFO words (`word_pairs`). Pieces of <= STAGE points,
/// of `Layout::Words` <= DMA_STAGE.
#[inline(always)]
pub(super) fn pop_each<T: Burst>(
    io: &mut T,
    clock: StepClock,
    fmt: Fmt,
    lanes: [Option<Lane>; 2],
    math: Option<MathRead>,
    count: usize,
    mut consume: impl FnMut(Lane, usize, &[u16]),
) -> Result<Popped, T::Error> {
    pop_each_to(io, clock, fmt, lanes, math, count, &mut consume)
}

/// The one body of `pop_each`, the one read loop of the take run but for the display's.
#[inline(never)]
// hot per-sample path, instantiated in fw (fw crate at "z")
#[cfg_attr(target_os = "none", optimize(speed))]
pub(super) fn pop_each_to<T: Burst>(
    io: &mut T,
    clock: StepClock,
    fmt: Fmt,
    lanes: [Option<Lane>; 2],
    math: Option<MathRead>,
    count: usize,
    take: &mut dyn LaneTake,
) -> Result<Popped, T::Error> {
    use scope_core::chan_math::{PairStream, STAGE_POPS};
    const { assert!(STAGE <= STAGE_POPS) };
    let math = math.filter(|_| lanes[0] == Some(Lane::Math));
    // the stream reads both channels, a SINGLE record holds one
    debug_assert!(math.is_none() || fmt != Fmt::Single, "Math of a SINGLE record");
    let mut ps = math.as_ref().map(|m| PairStream::resume(*m.math, fmt == Fmt::Peak, *m.filter));
    let layout = match lanes {
        [Some(Lane::DecodePairs), _] => Layout::Words(Lane::DecodePairs),
        _ if fmt == Fmt::Single => Layout::Single,
        [Some(Lane::Ch1), None] => Layout::Words(Lane::Ch1),
        _ => Layout::Dual,
    };
    let per_word = if layout == Layout::Single { 2 } else { 1 };
    let mut split = [[0u16; STAGE]; 2];
    let wait = pop_burst::<DMA_STAGE, T>(
        io,
        clock,
        regs::RECORD_FIFO,
        count.div_ceil(per_word),
        |off, words| {
            // the words of a DUAL layout are looked at where they are split
            if let (false, Some(rail)) = (layout == Layout::Dual, take.rail()) {
                take.reached(rail.reached_in(words));
            }
            if let Layout::Words(lane) = layout {
                return take.piece(lane, off, words);
            }
            for (i, piece) in words.chunks(STAGE / per_word).enumerate() {
                let at = off * per_word + i * STAGE;
                split_words(per_word == 2, piece, &mut split, take);
                // an odd `count` of a SINGLE record drops the high byte of the last word
                let n = (piece.len() * per_word).min(count - at).min(STAGE);
                let [a, b] = &mut split;
                let (a, b) = (&a[..n], &mut b[..n]);
                if let Some(ps) = ps.as_mut() {
                    ps.lane_a(a);
                    let n = ps.lane_b_pops(b);
                    take.piece(Lane::Math, at, &b[..n]);
                    continue;
                }
                for lane in lanes.into_iter().flatten() {
                    take.piece(lane, at, if lane == Lane::Ch2 { &*b } else { a });
                }
            }
        },
    )?;
    if let (Some(m), Some(ps)) = (math, &ps) {
        *m.filter = ps.filter_state();
    }
    Ok(Popped { wait, math_clipped: ps.as_ref().is_some_and(PairStream::clipped) })
}

/// The Math stream of one read, which goes over several `pop_each` calls.
pub(super) struct MathRead<'a> {
    pub(super) math: &'a scope_core::chan_math::Math,
    /// The low-pass after the calls so far ([None; 2] before the first one).
    pub(super) filter: &'a mut scope_core::chan_math::LpfState,
}

/// The FIFO words of a `Lane::DecodePairs` piece as sample pairs (CH1[k], CH2[k]), in order.
#[inline(never)]
// hot per-sample path, instantiated in fw (fw crate at "z")
#[cfg_attr(target_os = "none", optimize(speed))]
pub(super) fn word_pairs(words: &[u16], sink: &mut impl DecodeSink) {
    let mut pairs = [[0u16; 2]; STAGE];
    for piece in words.chunks(STAGE) {
        for (p, &w) in pairs.iter_mut().zip(piece) {
            *p = [w & 0xFF, w >> 8];
        }
        sink.pairs(&pairs[..piece.len()]);
    }
}

/// Timing of a measure read (FIFO read 1 or the FFT-input-codes replay): `codes` as their low bytes
/// `low(c)` (the u8 code), staged STAGE at a time. Timing runs on u8 codes only in fw (one
/// Timing::add instance; fast flash).
// hot per-sample path, instantiated in fw (fw crate at "z")
#[cfg_attr(target_os = "none", optimize(speed))]
pub(super) fn feed_timing<C: Copy>(t: &mut Timing, codes: &[C], low: impl Fn(C) -> u8) {
    let mut stage = [0u8; STAGE];
    for c in codes.chunks(STAGE) {
        for (d, &v) in stage.iter_mut().zip(c) {
            *d = low(v);
        }
        t.add(&stage[..c.len()]);
    }
}

/// Where `TakeRunner::poll` puts the samples of the run's decode read
/// (scope_core::take::Config::decode): the fw's decode job; `()` = no decode (a run without a
/// decode read never calls it). A read that fails or is aborted after `begin` gets no `end`: the
/// next `begin` starts over (the sink drops the partial read).
pub trait DecodeSink {
    /// The decode read's first Pop step: `take` = the run's scope_core::take::Config::decode,
    /// `skip` = as `end`'s (the decode job's held pre-roll drops the entries before the window).
    fn begin(&mut self, take: scope_core::take::DecodeTake, skip: u32);
    /// One-lane samples, in order: the code is the low byte of each (meas_stream::code), the high
    /// byte is not zero for CH1 of a DUAL record (`Layout::Words`).
    fn pops(&mut self, pops: &[u16]);
    /// Two-lane sample pairs (lane A, lane B), in order.
    fn pairs(&mut self, pairs: &[[u16; 2]]);
    /// The decode read's last Pop step ended (all `len` samples fed); `skip` = window samples
    /// before the read's first sample (scope_core::take::Plan::decode_skip, final since the display
    /// take's READY).
    fn end(&mut self, skip: u32);
}

impl DecodeSink for () {
    fn begin(&mut self, _: scope_core::take::DecodeTake, _: u32) {}
    fn pops(&mut self, _: &[u16]) {}
    fn pairs(&mut self, _: &[[u16; 2]]) {}
    fn end(&mut self, _: u32) {}
}

impl DecodeSink for scope_core::decode::job::DecodeJob {
    #[inline(never)] // once per read: not a part of the per-sample `decode_pop`
    fn begin(&mut self, take: scope_core::take::DecodeTake, skip: u32) {
        self.run_begin(take, skip);
    }
    fn pops(&mut self, pops: &[u16]) {
        self.feed(pops);
    }
    fn pairs(&mut self, pairs: &[[u16; 2]]) {
        self.feed_pairs(pairs);
    }
    #[inline(never)] // once per read
    fn end(&mut self, skip: u32) {
        self.run_end(self.record_ready_ms(), skip);
    }
}

/// The gain rows the ETS bins and placement use for the record (`EtsRun::gain`): the rows in force
/// (`RecordView::gain`), except the identity 1024 where the stored codes are not of the form
/// floor(n x gain / 1024 + 1/2): with the acquisition low-pass or high resolution (averaged codes),
/// in a GND input (the position replaces the sample) and in the interleaved SINGLE read (its two
/// points per word come from alternating ADC groups with gain and gain + skew).
/// `trig_align::code64` of 1024 is `code << 6`, so those reads pass unchanged.
pub(super) fn ets_gain_of(
    s: &Setup,
    acq: &scope_core::acq::Acq,
    single: bool,
    rows: [i16; 2],
) -> [i16; 2] {
    if acq.lp != 0 || acq.mode == scope_core::acq::AcqMode::HiRes || single {
        return [1024; 2];
    }
    [0, 1].map(|c| if s.ch[c].coupling == scope_core::fe::Coupling::Gnd { 1024 } else { rows[c] })
}

#[cfg(test)]
mod tests {
    use super::*;
    use scope_core::timebase::Tb;

    /// A record FIFO: word k = CH1 code k (low byte), CH2 code !k (high byte); counts its words.
    struct Fifo(usize);

    impl Burst for Fifo {
        type Error = ();
        fn read_while<R>(
            &mut self,
            _: regs::Fifo,
            buf: &mut [u16],
            during: impl FnOnce() -> R,
        ) -> Result<R, ()> {
            for w in buf {
                *w = u16::from_le_bytes([self.0 as u8, !self.0 as u8]);
                self.0 += 1;
            }
            Ok(during())
        }
    }

    /// The tone bin and the rate behind it do not depend on where the trigger sits in the record.
    /// For every timebase, depth, mode, channel set and sweep: `record_acq` at any split and
    /// `Setup::acq` at any h_pos derive the rate and the PEAK state of the centred record, and
    /// `tone_cfg` (one per read 0) is the same at every h_pos.
    #[test]
    fn tone_cfg_rate_and_peak_do_not_depend_on_the_split() {
        use scope_core::acq::{AcqMode, Depth, Sweep};
        let depths = [Depth::K4, Depth::K8, Depth::S8K, Depth::S16K, Depth::K32, Depth::K64];
        let modes = [AcqMode::Sample, AcqMode::Peak, AcqMode::HiRes];
        let chs = [[true, false], [false, true], [true, true]];
        let splits = [i16::MIN, -32767, -4097, -2, -1, 0, 1, 2, 4097, 32767, i16::MAX];
        let h_pos = [i64::MIN / 4, -50_000_000_000, -1, 0, 1, 50_000_000_000, i64::MAX / 4];
        let mut settings = Vec::new();
        for (tb, depth, mode) in iproduct3(&depths, &modes) {
            for (on, sweep) in chs.into_iter().flat_map(|c| [(c, Sweep::Auto), (c, Sweep::Single)])
            {
                let mut s = Setup { tb, depth, mode, sweep, ..Setup::default() };
                s.ch[0].on = on[0];
                s.ch[1].on = on[1];
                settings.push((format!("tb {tb:?} {depth:?} {mode:?} {on:?} {sweep:?}"), s));
            }
        }
        let tone = |s: &Setup| tone_cfg(NonZeroU64::new(1_000_000), s, 4096);
        let (mut cases, mut peaks) = (0, 0);
        for (name, s) in &settings {
            let (c, t0) = (s.record_acq(0).derive(), tone(s));
            peaks += usize::from(c.peak_active());
            for split in splits {
                let r = s.record_acq(split).derive();
                assert_eq!(r.rate_milli_sps(), c.rate_milli_sps(), "rate, {name} split {split}");
                assert_eq!(r.peak_active(), c.peak_active(), "peak, {name} split {split}");
            }
            for h in h_pos {
                let g = Setup { h_pos_ps: h, ..*s };
                let a = g.acq().derive();
                assert_eq!(a.rate_milli_sps(), c.rate_milli_sps(), "rate, {name} h_pos {h}");
                assert_eq!(a.peak_active(), c.peak_active(), "peak, {name} h_pos {h}");
                assert_eq!(tone(&g), t0, "tone_cfg, {name} h_pos {h}");
            }
            cases += splits.len() + h_pos.len();
        }
        // the sweep covers PEAK records and not only Sample ones
        assert!(peaks > 0 && cases > 10_000, "{peaks} PEAK settings in {cases} cases");
    }

    /// Every (timebase, depth, mode) of all timebases (`Tb::ALL`).
    fn iproduct3<'a, D: Copy, M: Copy>(
        depths: &'a [D],
        modes: &'a [M],
    ) -> impl Iterator<Item = (Tb, D, M)> + 'a {
        Tb::ALL.into_iter().flat_map(move |tb| {
            depths.iter().flat_map(move |&d| modes.iter().map(move |&m| (tb, d, m)))
        })
    }

    /// The gain rows reach the ETS read only where the codes are of the gain stage's form; the
    /// acquisition low-pass, high resolution, a GND input and the interleaved SINGLE read give the
    /// identity 1024.
    #[test]
    fn ets_gain_is_the_identity_where_the_codes_are_not_of_the_gain_stage_form() {
        use scope_core::acq::{Acq, AcqMode};
        let rows = [963, -955];
        let (s, acq) = (Setup::default(), Setup::default().acq());
        assert_eq!(acq.lp, 0);
        assert_ne!(acq.mode, AcqMode::HiRes);
        assert_eq!(ets_gain_of(&s, &acq, false, rows), rows, "plain Sample, two channels");
        assert_eq!(ets_gain_of(&s, &Acq { lp: 1, ..acq }, false, rows), [1024; 2], "low-pass");
        assert_eq!(ets_gain_of(&s, &Acq { lp: 4, ..acq }, false, rows), [1024; 2], "low-pass 4");
        assert_eq!(
            ets_gain_of(&s, &Acq { mode: AcqMode::HiRes, ..acq }, false, rows),
            [1024; 2],
            "high resolution"
        );
        assert_eq!(ets_gain_of(&s, &acq, true, rows), [1024; 2], "interleaved SINGLE");
        let mut g = s;
        g.ch[1].coupling = scope_core::fe::Coupling::Gnd;
        assert_eq!(ets_gain_of(&g, &acq, false, rows), [963, 1024], "GND on CH2 only");
    }

    /// Every lane choice gets its codes in order, also an odd count, for one FIFO word per point. A
    /// read of CH1 only (the FFT, 32768 points a run at 16K) hands on the DMA pieces themselves:
    /// split into STAGE points would slow the 16K FFT view.
    #[test]
    fn pop_each_hands_on_each_lane_for_one_word_per_point() {
        for count in [1usize, 63, 64, 129, 1000, 1024] {
            for (lanes, stage) in [
                ([Some(Lane::Ch1), None], DMA_STAGE),
                ([Some(Lane::Ch2), None], STAGE),
                ([Some(Lane::Ch1), Some(Lane::Ch2)], STAGE),
            ] {
                let (mut io, mut got, mut pieces) = (Fifo(0), [vec![], vec![]], 0);
                let r = pop_each(
                    &mut io,
                    StepClock::new(|| 0),
                    Fmt::Dual,
                    lanes,
                    None,
                    count,
                    |lane, at, p| {
                        assert_eq!(at, got[lane.slot()].len());
                        got[lane.slot()].extend(p.iter().map(|&w| w as u8));
                        pieces += 1;
                    },
                );
                assert_eq!((r, io.0), (Ok(Popped { wait: 0, math_clipped: false }), count));
                let n = lanes.iter().flatten().count();
                assert_eq!(pieces, n * count.div_ceil(stage), "{lanes:?} {count}");
                for lane in lanes.into_iter().flatten() {
                    let want: Vec<u8> = (0..count)
                        .map(|k| if lane == Lane::Ch1 { k as u8 } else { !k as u8 })
                        .collect();
                    assert_eq!(got[lane.slot()], want, "{lane:?} of {lanes:?}, {count} points");
                }
            }
        }
    }

    /// The decode read of both channels is a lane of its own: with a Math op on, neither its plan
    /// step nor `pop_each` takes it for the Math stream.
    #[test]
    fn a_pop_of_decode_pairs_is_not_read_as_math() {
        use scope_core::take::{Config, DecodeTake};
        use scope_core::window::{Mode, Window};
        let mut setup = Setup::default();
        (setup.ch[0].on, setup.ch[1].on) = (true, true);
        let math = scope_core::chan_math::of_setup(1, &setup, [1; 2]);
        assert!(math.is_some());
        let decode = Some(DecodeTake { first: 0, len: 256, lane: Lane::DecodePairs, live: false });
        let mut plan = Plan::new(Config {
            display: Window::new(Mode::Pass, 0, 300),
            depth: 8192,
            ch_on: [true, true],
            measure: true,
            measure_math: true,
            fft: None,
            defer_compute: false,
            arena_busy: false,
            decode,
            meas_age: None,
        })
        .unwrap();
        let mut steps = Vec::new();
        while plan.current() != Step::Done {
            if let Step::Pop { purpose, lanes, .. } = plan.current() {
                steps.push((purpose, lanes));
            }
            plan.done();
        }
        let lanes_of = |purpose| steps.iter().find(|s| s.0 == purpose).expect("a pop step").1;
        let (pairs, stream) = (lanes_of(Purpose::Decode), lanes_of(Purpose::Measure));
        let codes = |lanes| {
            let (mut out, mut filter) = (Vec::new(), [None; 2]);
            pop_each(
                &mut Fifo(0),
                StepClock::new(|| 0),
                Fmt::Dual,
                lanes,
                math.as_ref().map(|math| MathRead { math, filter: &mut filter }),
                256,
                |_, _, points| out.extend_from_slice(points),
            )
            .unwrap();
            out
        };
        assert!(codes(pairs) != codes(stream), "the pairs come out as Math codes");
        assert_ne!(pairs, stream, "one lane for two reads");
    }
}
