//! Clock model of the trigger (`fpga/scope`, trigger module), register for register:
//! the six stages (samples, zones, qualifier, wait, merge, event), the restart and settle time of a
//! settings write, a threshold write, the consumed timeout and the holdoff. A port of the RTL,
//! not independent evidence for it; the test replays the vectors of the reference model in
//! `fpga/scope/verify/trigger` (generated, 15 MB, not published) and must give exactly its events.
//! Scope: level mode absolute, sweep normal, force input = the registered 0x30 strobe. Not
//! modelled: running means, auto tick, wait status, serial type (no event), pattern engine.
//! Every `clock` is one posedge: next values come from the register values and inputs before it.

use core::num::NonZeroU32;

/// Clocks from a raw beat to its event (Trigger.LATENCY): the event after the posedge of clock
/// `b + LATENCY - 1` names beat `b`.
pub const LATENCY: u32 = 6;
/// The restart beat, the first one judged by the new settings alone, enters this many clocks after
/// a settings write (Trigger.SETTLE). It and the beats after the write before it are no event and
/// start no time. After a threshold write only the beat this many clocks later is no event.
pub const SETTLE: u32 = 2;

/// The trigger row written in the clock before: the pulse of the facade, high in the first clock of
/// the new value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowWrite {
    None,
    /// `thresholds_written`: one of `trig_hi_ch1/2`, `trig_lo_ch1/2`. The holdoff and every running
    /// time go on.
    Threshold,
    /// `trigger_restart`: any other row (type, time, holdoff, source, slope, the serial rows; not
    /// the channel enable row and not a command).
    Restart,
}

/// What the two samples of a beat are (docs/developer/32-frontend.md, Contract).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum BeatFormat {
    /// Both slots = the source lane.
    #[default]
    Dual,
    /// SINGLE at 250 MSa/s: slot 0 = lane a, slot 1 = lane b.
    Single,
    /// SINGLE at a divider: the record holds lane a at the ends of two intervals per element, so
    /// both slots = lane a and the event's `lane` = the interval of its beat. The first element
    /// starts with beat 0.
    Packed { interval_clocks: NonZeroU32 },
}

/// The trigger rows the model reads (a test maps `TrigRegs` onto them): 0x3F type [2:0] + condition
/// [3], 0x39/0x3A time and 0x3B/0x3C holdoff in 8 ns clocks, 0x31 source, 0x32 slope, thresholds
/// 0x35..0x38 per channel, and the beat format.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct TrigSettings {
    /// Type 0..7 (6 = serial, 7 = reserved: both without an event in this model).
    pub kind: u8,
    /// Condition bit: true = shorter ("<"; counts for types 1 / 4 only).
    pub shorter: bool,
    pub time: u32,
    pub holdoff: u32,
    /// 0 = CH1 (lane a), 1 = CH2 (lane b).
    pub source: u8,
    /// true = falling.
    pub falling: bool,
    /// Thresholds [CH1, CH2] in signed ADC codes.
    pub hi: [i8; 2],
    pub lo: [i8; 2],
    pub format: BeatFormat,
}

impl TrigSettings {
    /// The type word as written to 0x3F.
    pub fn type_word(&self) -> u16 {
        u16::from(self.kind & 7) | u16::from(self.shorter) << 3
    }

    /// From the row words the firmware writes (`rows`) and the beat format: `single` = SINGLE at
    /// 250 MSa/s, else DUAL.
    pub fn from_rows(rows: TrigRows, single: bool) -> Self {
        let TrigRows { type_word, time, holdoff, source, slope, hi, lo } = rows;
        TrigSettings {
            kind: (type_word & 7) as u8,
            shorter: type_word & 8 != 0,
            time,
            holdoff,
            source: (source & 1) as u8,
            falling: slope & 1 == 1,
            hi: hi.map(|v| v as u8 as i8),
            lo: lo.map(|v| v as u8 as i8),
            format: if single { BeatFormat::Single } else { BeatFormat::Dual },
        }
    }
}

/// The trigger row words as the firmware writes them (0x3F type word, time and holdoff in clocks,
/// source, slope, thresholds [CH1, CH2] as u16 words).
#[derive(Clone, Copy, Debug)]
pub struct TrigRows {
    pub type_word: u16,
    pub time: u32,
    pub holdoff: u32,
    pub source: u16,
    pub slope: u16,
    pub hi: [u16; 2],
    pub lo: [u16; 2],
}

/// A trigger event (the recorder port after the posedge): beat idx, lane (SINGLE: slot 1; packed
/// SINGLE: the second interval of the element), forced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrigEvent {
    pub idx: u32,
    pub lane: bool,
    pub forced: bool,
}

/// Runt depth: the mid stay must reach this many codes past the idle-side threshold (rising:
/// thr_lo + 4; falling: thr_hi - 4; runt-neg). Window: the inside state sets at a sample in
/// [thr_lo + 4, thr_hi - 4].
pub const RUNT_DEPTH: i16 = 4;

/// The inner threshold registers: `v` saturated to -128..127.
fn sat8(v: i16) -> i8 {
    v.clamp(-128, 127) as i8
}

const TOP: u64 = 1 << 32;
const MASK33: u64 = (1 << 33) - 1;
/// Beat index width (iface IDX_BITS).
pub const IDX_BITS: u32 = 17;

/// The four zone bits of one sample (stage 2): at / above hi, at / below lo (and not hi), at /
/// above the inner low threshold, at / below the inner high threshold.
#[derive(Clone, Copy, Debug, Default)]
struct Zone {
    hi: bool,
    lo: bool,
    from_lo: bool,
    to_hi: bool,
}

/// The type and slope of the rows, decoded; one register behind the rows (the qualifier's view of
/// the settings).
#[derive(Clone, Copy, Debug, Default)]
struct Decoded {
    edge: bool,
    pulse: bool,
    timeout: bool,
    runt: bool,
    slope: bool,
    window: bool,
    shorter: bool,
    falling: bool,
    zero_ok: bool,
}

impl Decoded {
    fn of(s: &TrigSettings) -> Self {
        let ty = s.kind & 7;
        let shorter = s.shorter && (ty == 1 || ty == 4);
        Decoded {
            edge: ty == 0,
            pulse: ty == 1,
            timeout: ty == 2,
            runt: ty == 3,
            slope: ty == 4,
            window: ty == 5,
            shorter,
            falling: s.falling,
            zero_ok: shorter && s.time != 0,
        }
    }
}

/// The register state (names as in the FPGA trigger module).
#[derive(Clone, Debug)]
pub struct TrigModel {
    /// Clocks since power-up (the beat idx = t mod 2^IDX_BITS).
    pub t: u64,
    /// The restart input 1 .. 4 clocks ago; any of them blanks the qualifier, [3] is there with the
    /// restart beat.
    restarts: [bool; 4],
    /// The same for the writes of a threshold: [3] is there with the first beat judged by it, whose
    /// state can change by the write alone.
    threshold_writes: [bool; 4],
    // thresholds of the source channel: level (1 clock after the rows), sum (2), final and inner
    // (3)
    level_hi: i8,
    level_lo: i8,
    sum_hi: i8,
    sum_lo: i8,
    thr_hi: i8,
    thr_lo: i8,
    thr_in_lo: i8,
    thr_in_hi: i8,
    // stage 1 and 2
    slot: [i8; 2],
    zone: [Zone; 2],
    /// The rows' decode, one clock behind them.
    decoded: Decoded,
    /// The qualifier's time limit: one clock behind the rows.
    limit: u64,
    // stage 3: state after the last sample of the previous beat
    above: bool,
    zone_hi: bool,
    zone_lo: bool,
    inside: bool,
    deep: bool,
    count: u64,
    timed: bool,
    idle_stay: bool,
    q_event: bool,
    q_lane: bool,
    /// Valid with `q_event`: it can come from the write of a threshold alone.
    event_by_write: bool,
    // stages 4 and 5
    waited: bool,
    waited_lane: bool,
    merged: bool,
    merged_lane: bool,
    // stage 6
    force: bool,
    holdoff_cnt: u64,
    idx_d: [u32; 5],
    second_d: [bool; 5],
    armed_before: bool,
    fired: bool,
    consumed: bool,
    pub event: bool,
    pub idx: u32,
    pub lane: bool,
    pub forced: bool,
}

impl Default for TrigModel {
    fn default() -> Self {
        Self::new()
    }
}

impl TrigModel {
    /// Power-up state (init values of the FPGA trigger module: every register 0, both counters
    /// expired).
    pub fn new() -> Self {
        TrigModel {
            t: 0,
            restarts: [false; 4],
            threshold_writes: [false; 4],
            level_hi: 0,
            level_lo: 0,
            sum_hi: 0,
            sum_lo: 0,
            thr_hi: 0,
            thr_lo: 0,
            thr_in_lo: 0,
            thr_in_hi: 0,
            slot: [0; 2],
            zone: [Zone::default(); 2],
            decoded: Decoded::default(),
            limit: 0,
            above: false,
            zone_hi: false,
            zone_lo: false,
            inside: false,
            deep: false,
            count: TOP,
            timed: false,
            idle_stay: false,
            q_event: false,
            q_lane: false,
            event_by_write: false,
            waited: false,
            waited_lane: false,
            merged: false,
            merged_lane: false,
            force: false,
            holdoff_cnt: TOP,
            idx_d: [0; 5],
            second_d: [false; 5],
            armed_before: false,
            fired: false,
            consumed: false,
            event: false,
            idx: 0,
            lane: false,
            forced: false,
        }
    }

    /// One clock: settings `s`, beat lanes `la` / `lb` (beat idx = t mod 2^17), recorder `arm`,
    /// `force` strobe (the registered 0x30 command: the event can follow one clock later),
    /// `written`: the row whose new value is in `s` for the first clock.
    /// Returns the event after this posedge, for the beat `LATENCY - 1` clocks back.
    pub fn clock(
        &mut self,
        s: &TrigSettings,
        la: i8,
        lb: i8,
        arm: bool,
        force: bool,
        written: RowWrite,
    ) -> Option<TrigEvent> {
        let r = self.clone(); // register values before the posedge
        let dec = Decoded::of(s);

        let after = |now, [a, b, c, _]: [bool; 4]| [now, a, b, c];
        self.restarts = after(written == RowWrite::Restart, r.restarts);
        self.threshold_writes = after(written == RowWrite::Threshold, r.threshold_writes);

        // the rows: decode (1 clock), time limit (1 clock), thresholds (3 clocks); the holdoff is
        // used as it is
        self.decoded = dec;
        self.limit = (if dec.runt { 1 } else { u64::from(s.time) })
            .wrapping_sub(1 + u64::from(dec.shorter))
            & MASK33;
        let ch = (s.source & 1) as usize;
        self.level_hi = s.hi[ch];
        self.level_lo = s.lo[ch];
        self.sum_hi = r.level_hi; // the sums add the mean in relative mode; absolute: unchanged
        self.sum_lo = r.level_lo;
        self.thr_hi = r.sum_hi;
        self.thr_lo = r.sum_lo;
        self.thr_in_lo = sat8(i16::from(r.sum_lo) + RUNT_DEPTH);
        self.thr_in_hi = sat8(i16::from(r.sum_hi) - RUNT_DEPTH);

        // stage 1: the two samples of the source channel (DUAL, packed SINGLE: the same one twice)
        self.slot = match s.format {
            BeatFormat::Dual => [if s.source & 1 == 1 { lb } else { la }; 2],
            BeatFormat::Single => [la, lb],
            BeatFormat::Packed { .. } => [la; 2],
        };
        let second = match s.format {
            BeatFormat::Packed { interval_clocks } => {
                self.t / u64::from(interval_clocks.get()) % 2 == 1
            }
            BeatFormat::Dual | BeatFormat::Single => false,
        };
        self.second_d = [second, r.second_d[0], r.second_d[1], r.second_d[2], r.second_d[3]];
        self.idx_d = [
            (self.t & ((1 << IDX_BITS) - 1)) as u32,
            r.idx_d[0],
            r.idx_d[1],
            r.idx_d[2],
            r.idx_d[3],
        ];

        // stage 2: zones (high inclusive, low exclusive of the high zone)
        for n in 0..2 {
            let x = r.slot[n];
            self.zone[n] = Zone {
                hi: x >= r.thr_hi,
                lo: x <= r.thr_lo && x < r.thr_hi,
                from_lo: x >= r.thr_in_lo,
                to_hi: x <= r.thr_in_hi,
            };
        }

        self.qualify(&r);
        self.pipeline_end(&r, s, arm, force)
    }

    /// Stage 3 of `clock`: the qualifier walks over the two samples of the beat; `r` = the
    /// registers before the posedge.
    fn qualify(&mut self, r: &Self) {
        let d = r.decoded;
        let settling = r.restarts.contains(&true);
        let moved = r.threshold_writes[3];
        let by_zone = d.runt || d.slope;
        let over = r.count & TOP != 0;
        let in_time = (over ^ d.shorter) && r.timed;
        let (mut state, mut was_hi, mut was_lo, mut was_inside, mut was_deep) =
            (r.above, r.zone_hi, r.zone_lo, r.inside, r.deep);
        let (mut started, mut changed, mut start) = (false, false, false);
        let mut hits = [false; 2];
        for (n, z) in r.zone.iter().enumerate() {
            let now = z.hi || (state && !z.lo);
            let (on, was_on) = (now != d.falling, state != d.falling);
            let (idle, was_idle) = if d.falling { (z.hi, was_hi) } else { (z.lo, was_lo) };
            let (between, was_between) = (!z.hi && !z.lo, !was_hi && !was_lo);
            let (turn_on, turn_off) = (on && !was_on, was_on && !on);
            let now_inside = (z.from_lo && z.to_hi && between) || (between && was_inside);
            let (leave, enter) = (was_inside && !now_inside, now_inside && !was_inside);
            let time_ok = if started || (d.slope && was_idle) { d.zero_ok } else { in_time };
            hits[n] = (d.edge && turn_on)
                || (d.pulse && turn_off && time_ok)
                || (d.runt && was_between && idle && !was_on && was_deep && time_ok)
                || (d.slope && turn_on && time_ok)
                || (d.window && if d.falling { enter } else { leave });
            started = if by_zone { z.hi != was_hi || z.lo != was_lo } else { now != state };
            start |= started;
            changed |= now != state;
            was_deep = !idle && (was_deep || if d.falling { z.to_hi } else { z.from_lo });
            (state, was_hi, was_lo, was_inside) = (now, z.hi, z.lo, now_inside);
        }
        // timeout: due from the end of the time to the next edge, until an event of it was fired
        // (`consumed`)
        let due = r.idle_stay && over && !changed;
        self.above = state;
        self.zone_hi = was_hi;
        self.zone_lo = was_lo;
        self.inside = was_inside;
        self.deep = was_deep;
        self.count = if start || settling {
            r.limit
        } else if over {
            r.count
        } else {
            r.count.wrapping_sub(1) & MASK33
        };
        self.timed = !settling && if start { !moved } else { r.timed };
        self.idle_stay = if settling || changed {
            state == d.falling
        } else {
            r.idle_stay && !(r.consumed && due)
        };
        self.q_event = !settling && (hits[0] || hits[1] || (d.timeout && due && !r.consumed));
        self.q_lane = hits[1] && !hits[0];
        // a due timeout cannot come from the write: the line is idle by the old and new thresholds
        self.event_by_write = moved && !d.timeout;
    }

    /// Stages 4 to 6 of `clock`: the beat's way to the event; returns what `clock` returns.
    fn pipeline_end(
        &mut self,
        r: &Self,
        s: &TrigSettings,
        arm: bool,
        force: bool,
    ) -> Option<TrigEvent> {
        let d = r.decoded;
        // stages 4 and 5: a consumed timeout also removes its later beats that are on the way here
        // (no serial engine)
        self.waited = r.q_event && !r.event_by_write && !r.consumed;
        self.waited_lane = r.q_lane;
        self.merged = r.waited && !r.consumed;
        self.merged_lane = r.waited_lane;

        // stage 6: the first real or forced event after a rise of `arm`; the holdoff starts at a
        // real event and a write of a row other than a threshold ends it
        let real = r.merged && r.holdoff_cnt & TOP != 0;
        let arm_rise = arm && !r.armed_before;
        let fire = arm && (!r.fired || arm_rise) && (real || r.force);
        self.force = force; // sweep normal: the force strobe, registered
        self.armed_before = arm;
        self.event = fire;
        self.fired = fire || (r.fired && !arm_rise);
        self.holdoff_cnt = if r.restarts[3] {
            TOP
        } else if fire && real {
            u64::from(s.holdoff)
        } else if r.holdoff_cnt & TOP != 0 {
            r.holdoff_cnt
        } else {
            r.holdoff_cnt.wrapping_sub(1) & MASK33
        };
        self.consumed = d.timeout && fire && real;
        if fire {
            self.idx = r.idx_d[4];
            self.lane = real && (r.merged_lane || r.second_d[4]);
            self.forced = !real;
        }
        self.t += 1;
        fire.then_some(TrigEvent { idx: self.idx, lane: self.lane, forced: self.forced })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VECTORS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../testdata/trigger_vectors.txt");

    /// Replay every vector of the reference model in order from power-up; the events must equal its
    /// `E` lines (count, clock, idx, lane, forced). The failure names the first differing clock.
    /// The file (15 MB) is made by the reference model; the command stands in mcu/README.md,
    /// "Build, test".
    #[recorded::recorded("testdata/trigger_vectors.txt")]
    #[test]
    fn replays_the_reference_vectors() {
        let text = std::fs::read_to_string(VECTORS).expect("trigger vectors file");
        let (mut m, mut s) = (TrigModel::new(), TrigSettings::default());
        let (mut want, mut got) = (Vec::new(), Vec::new());
        let (mut clock, mut vectors, mut v_at, mut written) = (0u64, 0, 0u64, RowWrite::None);
        for line in text.lines().filter(|l| !l.is_empty() && !l.starts_with('#')) {
            let w: Vec<i64> = line
                .split_whitespace()
                .skip(usize::from(line.starts_with(['V', 'E'])))
                .map(|x| x.parse().unwrap())
                .collect();
            match line.as_bytes()[0] {
                b'V' => {
                    assert_eq!(
                        w[1] as u64, clock,
                        "V {} starts at clock {} (replayed {clock})",
                        w[0], w[1]
                    );
                    s = TrigSettings {
                        kind: w[2] as u8,
                        shorter: w[3] == 1,
                        time: w[4] as u32,
                        holdoff: w[5] as u32,
                        source: w[6] as u8,
                        falling: w[7] == 1,
                        hi: [w[8] as i8, w[10] as i8],
                        lo: [w[9] as i8, w[11] as i8],
                        format: if w[12] == 1 { BeatFormat::Single } else { BeatFormat::Dual },
                    };
                    vectors += 1;
                    v_at = clock;
                    // a V line is a write of more rows than the thresholds
                    written = RowWrite::Restart;
                }
                b'E' => want.push((w[0] as u64, w[1] as u32, w[2] == 1, w[3] == 1)),
                _ => {
                    let at = clock;
                    let pulse = std::mem::replace(&mut written, RowWrite::None);
                    if let Some(e) =
                        m.clock(&s, w[0] as i8, w[1] as i8, w[2] == 1, w[3] == 1, pulse)
                    {
                        got.push((at, e.idx, e.lane, e.forced, vectors - 1, at - v_at));
                    }
                    clock += 1;
                }
            }
        }
        assert_eq!(
            vectors, 1415,
            "vectors in the file (72 random + 19 directed runt depth + 2 directed timeout + 8 directed window dither + 48 directed boundary + 8 directed cfg change (4 pairs) + 1200 random settings writes while armed + 50 restart / apply rows (25 pairs) + 8 long)"
        );
        let n = want.len().min(got.len());
        for i in 0..n {
            let (g, w) = (got[i], want[i]);
            assert!(
                (g.0, g.1, g.2, g.3) == w,
                "event {i}: model {:?} (vector {}, clock {} of it) != reference E {:?}; first differing clock {}",
                (g.0, g.1, g.2, g.3),
                g.4,
                g.5,
                w,
                g.0.min(w.0)
            );
        }
        assert_eq!(
            got.len(),
            want.len(),
            "event count; first extra / missing at clock {:?}",
            got.get(n).map(|g| g.0).or(want.get(n).map(|w| w.0))
        );
        assert!(want.len() > 400);
        println!(
            "replay: {vectors} vectors / {} events, {} different",
            got.len(),
            got.iter().zip(&want).filter(|(g, w)| (g.0, g.1, g.2, g.3) != **w).count()
        );
        // Reference model, directed timeout vectors: real events at these vector-relative clocks
        // (the event clock of beat b is b + EV)
        let ev = u64::from(LATENCY - 1);
        let real_at =
            |v: usize| got.iter().filter(|g| g.4 == v && !g.3).map(|g| g.5).collect::<Vec<_>>();
        assert_eq!(real_at(91), [34 + ev], "tmo_late_arm: once, at the first armed clock");
        assert_eq!(
            real_at(92),
            [29 + ev, 71 + ev],
            "tmo_in_holdoff: the held timeout once, when the holdoff ends"
        );
    }

    /// The settings are written in the first clock of a test.
    fn first(clock: bool) -> RowWrite {
        if clock { RowWrite::Restart } else { RowWrite::None }
    }

    /// The beats of the events of `s` on lane a, `runs` = (level, clocks), re-armed after each; the
    /// thresholds change to 30 / 0 at beat `at` and to 30 / -10 ten beats later.
    fn events_over_writes(mut s: TrigSettings, at: usize, runs: &[(i8, usize)]) -> Vec<u32> {
        let mut m = TrigModel::new();
        let (mut events, mut arm) = (Vec::new(), true);
        let tail = [(runs[runs.len() - 1].0, LATENCY as usize)];
        let line = runs.iter().chain(&tail).flat_map(|&(x, n)| std::iter::repeat_n(x, n));
        for (k, x) in line.enumerate() {
            let mut written = first(k == 0);
            if k == at {
                (s.hi[0], written) = (30, RowWrite::Threshold);
            } else if k == at + 10 {
                (s.lo[0], written) = (-10, RowWrite::Threshold);
            }
            let event = m.clock(&s, x, 0, arm, false, written);
            arm = event.is_none();
            events.extend(event.map(|e| e.idx));
        }
        events
    }

    /// The firmware moves the thresholds while the trigger is armed: with a restart the holdoff
    /// would end early and a pulse or an idle time longer than the distance of two writes would
    /// never trigger.
    #[test]
    fn a_threshold_write_keeps_the_holdoff_and_the_running_times() {
        const L: i8 = -60;
        const H: i8 = 60;
        let s = TrigSettings { hi: [20; 2], lo: [0; 2], ..Default::default() };
        // the event at beat 8 blocks the next 61 beats, over the writes at 16 and 26
        let holdoff = TrigSettings { holdoff: 60, ..s };
        let edge_at = |gap| [(L, 8), (H, 4), (L, 24), (H, 3), (L, gap), (H, 3), (L, 3), (H, 3), (L, 9)];
        assert_eq!(events_over_writes(holdoff, 16, &edge_at(30)), [8, 75], "in its last beat");
        assert_eq!(events_over_writes(holdoff, 16, &edge_at(31)), [8, 70], "one beat after it");
        // high for 28 beats, the writes 3 and 13 beats after the edge
        let pulse = |time| TrigSettings { kind: 1, time, ..s };
        let high = [(L, 8), (H, 28), (L, 15)];
        assert_eq!(events_over_writes(pulse(27), 11, &high), [36], "longer than the time");
        assert_eq!(events_over_writes(pulse(28), 11, &high), [], "as long as the time");
        let timeout = TrigSettings { kind: 2, time: 40, ..s };
        assert_eq!(events_over_writes(timeout, 11, &[(H, 8), (L, 90)]), [49], "idle from beat 8");
    }

    /// A level inside the hysteresis that the write puts past a threshold is no edge of the signal:
    /// an event there would show a record without one.
    #[test]
    fn a_threshold_moved_over_the_signal_is_no_event() {
        let s = TrigSettings { hi: [50; 2], lo: [0; 2], ..Default::default() };
        let line = [(-60, 8), (40, 32), (-60, 8), (60, 8)];
        assert_eq!(events_over_writes(s, 20, &line), [48], "edge: the next real one");
        // the stay from the write to the edge down has no start in the signal
        let pulse = TrigSettings { kind: 1, time: 5, ..s };
        let line = [(-60, 8), (40, 32), (-60, 8), (60, 8), (-60, 8)];
        assert_eq!(events_over_writes(pulse, 20, &line), [56], "pulse: the next whole one");
    }

    /// Runt events of a sample stream (DUAL: one sample per clock) under type 3, thresholds hi /
    /// lo, re-armed every 12 clocks after a 12-clock settle.
    fn runt_events(falling: bool, hi: i8, lo: i8, samples: &[i8]) -> usize {
        let s = TrigSettings { kind: 3, falling, hi: [hi; 2], lo: [lo; 2], ..Default::default() };
        let mut m = TrigModel::new();
        let settle = [-128i8; 12];
        let tail = [-128i8; LATENCY as usize + 2];
        let all: Vec<(i8, bool)> = settle
            .iter()
            .map(|&x| (x, false))
            .chain(samples.iter().enumerate().map(|(k, &x)| (x, k % 12 != 0)))
            .chain(tail.iter().map(|&x| (x, false)))
            .collect();
        all.iter()
            .enumerate()
            .filter_map(|(k, &(x, arm))| m.clock(&s, x, x, arm, false, first(k == 0)))
            .filter(|e| !e.forced)
            .count()
    }

    /// Runt-neg idle-threshold dither (+-1 code, mid runs of several clocks) is no runt in both
    /// polarities; a runt peaking 3 codes past the idle threshold does not fire, one peaking 4
    /// codes does.
    #[test]
    fn runt_needs_the_depth() {
        let dither = |thr: i8, idle: i8| -> Vec<i8> {
            let mut v = vec![idle; 8];
            for k in 0..40 {
                v.extend(std::iter::repeat_n(thr + [-1i8, 0, 1, 0, 1][k % 5], 3 + k % 7));
            }
            v
        };
        let pulses = |idle: i8, peak: i8| -> Vec<i8> {
            let mut v = vec![idle; 8];
            for _ in 0..5 {
                v.extend([peak; 8]);
                v.extend([idle; 9]);
            }
            v
        };
        assert_eq!(runt_events(false, 40, 0, &dither(0, -20)), 0, "rising dither at thr_lo");
        assert_eq!(runt_events(true, 40, 0, &dither(40, 60)), 0, "falling dither at thr_hi");
        assert_eq!(runt_events(false, 40, 0, &pulses(-20, 3)), 0, "rising peak lo + 3");
        assert_eq!(runt_events(true, 40, 0, &pulses(60, 37)), 0, "falling peak hi - 3");
        assert!(runt_events(false, 40, 0, &pulses(-20, 4)) >= 4, "rising peak lo + 4");
        assert!(runt_events(true, 40, 0, &pulses(60, 36)) >= 4, "falling peak hi - 4");
        // narrow band: lo + 4 is active (no runt); saturated inner thresholds are never reached in
        // mid
        assert_eq!(runt_events(false, 4, 0, &pulses(-20, 4)), 0, "hi = lo + 4: peak is active");
        assert_eq!(runt_events(false, 127, 124, &pulses(100, 126)), 0, "inner 127 (saturated)");
        assert_eq!(runt_events(true, -125, -128, &pulses(-100, -127)), 0, "inner -128 (saturated)");
        assert!(runt_events(false, 127, 120, &pulses(100, 124)) >= 4, "inner 124");
    }

    /// Packed SINGLE: a ramp of one code per 32 clocks on lane a crosses the level at every clock
    /// of an 8-clock element; lane b is one code ahead. The event is that of lane a and its lane is
    /// the interval of the crossing beat. At 250 MSa/s the same stream fires at the crossing of
    /// lane b.
    #[test]
    fn packed_single_triggers_on_the_recorded_group() {
        let interval_clocks = NonZeroU32::new(4).unwrap();
        for phase in 0..8u32 {
            let event = |format| {
                let s = TrigSettings { hi: [0; 2], lo: [-12; 2], format, ..Default::default() };
                let mut m = TrigModel::new();
                (0..800u32).find_map(|t| {
                    let a = ((t + phase) / 32) as i8 - 20;
                    m.clock(&s, a, a + 1, t >= 64, false, first(t == 0)).map(|e| (e.idx, e.lane))
                })
            };
            let crossing = 20 * 32 - phase;
            assert_eq!(
                event(BeatFormat::Packed { interval_clocks }),
                Some((crossing, crossing / 4 % 2 == 1)),
                "phase {phase}"
            );
            assert_eq!(event(BeatFormat::Single), Some((crossing - 32, true)), "phase {phase}");
        }
    }

    /// The row words map onto the settings (type word, sign of the 8-bit thresholds).
    #[test]
    fn settings_from_rows() {
        let rows = TrigRows {
            type_word: 1 | 8,
            time: 125,
            holdoff: 3,
            source: 1,
            slope: 1,
            hi: [127, (-12i16) as u16],
            lo: [0, (-128i16) as u16],
        };
        let s = TrigSettings::from_rows(rows, false);
        assert_eq!(
            (s.kind, s.shorter, s.time, s.holdoff, s.source, s.falling),
            (1, true, 125, 3, 1, true)
        );
        assert_eq!((s.hi, s.lo, s.type_word()), ([127, -12], [0, -128], 9));
    }
}
