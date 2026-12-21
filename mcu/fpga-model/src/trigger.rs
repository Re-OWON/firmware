//! Bit-true clock model of the trigger (fpga/hds307s/trigger.py): the source / slope / type configuration
//! copies, the threshold registers, stage 1 (the two slot samples), stage 2 (the compares), stage 3 (hysteresis + the
//! type qualifier with ONE 33-bit down-counter), the holdoff counter and stage 4 (one event per arm rise). A port of the
//! RTL, MCU-side model (register for register, not independent evidence for the RTL); the test replays the vectors of
//! fpga/verify/trigger/ref_model.py (testdata/trig_s4_4_vectors.txt) and must give exactly its events.
//! Scope: level mode absolute and sweep normal (the force input = the registered 0x30 strobe); the running means, the
//! auto tick and the 0x0E wait status are not modelled. Every `clock` = one posedge: all next values from the register
//! values before it and the inputs of that clock.

/// The trigger rows the model reads (a test maps `TrigRegs` onto them): 0x3F type [2:0] + condition [3], 0x39/0x3A time
/// and 0x3B/0x3C holdoff in 8 ns clocks, 0x31 source, 0x32 slope, thresholds 0x35..0x38 per channel, and the beat format.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct TrigSettings {
    /// Type 0..7 (6 / 7 = edge).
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
    /// SINGLE beat (slot 0 = lane a, slot 1 = lane b), else DUAL (both slots = the source lane).
    pub single: bool,
}

impl TrigSettings {
    /// The type word as written to 0x3F.
    pub fn type_word(&self) -> u16 {
        (self.kind & 7) as u16 | (self.shorter as u16) << 3
    }

    /// From the row words the firmware writes (0x3F type word, time, holdoff, source, slope, thresholds as u16 words).
    #[allow(clippy::too_many_arguments)]
    pub fn from_rows(type_word: u16, time: u32, holdoff: u32, source: u16, slope: u16, hi: [u16; 2], lo: [u16; 2], single: bool) -> Self {
        TrigSettings {
            kind: (type_word & 7) as u8,
            shorter: type_word & 8 != 0,
            time,
            holdoff,
            source: (source & 1) as u8,
            falling: slope & 1 == 1,
            hi: hi.map(|v| v as u8 as i8),
            lo: lo.map(|v| v as u8 as i8),
            single,
        }
    }
}

/// A trigger event (the recorder port after the posedge): beat idx, lane (SINGLE slot 1), forced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrigEvent {
    pub idx: u32,
    pub lane: bool,
    pub forced: bool,
}

/// Runt depth: the mid stay must reach this many codes past the idle-side threshold (rising thr_lo + 4, falling
/// thr_hi - 4; runt-neg). Window: the inside state sets at a sample in [thr_lo + 4, thr_hi - 4].
pub const RUNT_DEPTH: i16 = 4;

/// The inner threshold registers: `v` saturated to -128..127.
fn sat8(v: i16) -> i8 {
    v.clamp(-128, 127) as i8
}

const TOP: u64 = 1 << 32;
const MASK33: u64 = (1 << 33) - 1;
/// Beat index width (iface IDX_BITS).
pub const IDX_BITS: u32 = 17;

/// The register state (names as in trigger.py).
#[derive(Clone, Debug)]
pub struct TrigModel {
    /// Clocks since power-up (the beat idx = t mod 2^IDX_BITS).
    pub t: u64,
    src_b: bool,
    falling: bool,
    thr_hi: i8,
    thr_lo: i8,
    /// Inner thresholds thr_lo + 4 / thr_hi - 4 saturated (one clock behind thr_lo / thr_hi).
    thr_in_lo: i8,
    thr_in_hi: i8,
    slot0: i8,
    slot1: i8,
    idx1: u32,
    idx2: u32,
    idx3: u32,
    at_hi0: bool,
    above_lo0: bool,
    at_hi1: bool,
    above_lo1: bool,
    /// Runt depth compares (stage 2) and the depth flag after the last sample.
    runt_in0: bool,
    runt_in1: bool,
    runt_deep: bool,
    /// Window inner compares (stage 2) and the inside state after the last sample.
    win_inner0: bool,
    win_inner1: bool,
    win_inside: bool,
    above: bool,
    t_edge: bool,
    t_pulse: bool,
    t_timeout: bool,
    t_runt: bool,
    t_slope: bool,
    t_window: bool,
    q_lt: bool,
    q_ldz: bool,
    /// carry_split stage 1 / 2 of time - (1 + "<"), then the limit register (runt: 0).
    lim_a: u64,
    lim_raw: u64,
    lim: u64,
    t_nz: bool,
    zero_ok: bool,
    cnt: u64,
    /// Registered change flags of the decoded type / condition / slope registers and of the three
    /// 11-bit chunks of the limit register, and the fresh-start flag (trigger.py `cfg_ty_chg` / `cfg_lim_chg` /
    /// `qual_fresh`: a timed end from an earlier clock and a due timeout count only after a restart since a change).
    cfg_ty_chg: bool,
    cfg_lim_chg: [bool; 3],
    qual_fresh: bool,
    zq_hi: bool,
    zq_lo: bool,
    to_pend: bool,
    edge: bool,
    edge_lane: bool,
    force: bool,
    /// carry_split stages of holdoff - 1, then the holdoff counter.
    h_a: u64,
    h_lim: u64,
    h_cnt: u64,
    arm_q: bool,
    fired: bool,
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
    /// Power-up state (init values of trigger.py: type edge, both counters expired, zone mid).
    pub fn new() -> Self {
        TrigModel {
            t: 0, src_b: false, falling: false, thr_hi: 0, thr_lo: 0, thr_in_lo: 0, thr_in_hi: 0, slot0: 0, slot1: 0, idx1: 0, idx2: 0, idx3: 0,
            at_hi0: false, above_lo0: false, at_hi1: false, above_lo1: false, runt_in0: false, runt_in1: false, runt_deep: false,
            win_inner0: false, win_inner1: false, win_inside: false, above: false,
            t_edge: true, t_pulse: false,
            t_timeout: false, t_runt: false, t_slope: false, t_window: false, q_lt: false, q_ldz: false, lim_a: 0,
            lim_raw: 0, lim: 0, t_nz: false, zero_ok: false, cnt: TOP, cfg_ty_chg: false, cfg_lim_chg: [false; 3],
            qual_fresh: false, zq_hi: false, zq_lo: false, to_pend: false,
            edge: false, edge_lane: false, force: false, h_a: 0, h_lim: 0, h_cnt: TOP, arm_q: false, fired: false,
            event: false, idx: 0, lane: false, forced: false,
        }
    }

    /// One clock: settings `s`, beat lanes `la` / `lb` (beat idx = t mod 2^17), recorder `arm`, `force` strobe (the
    /// registered 0x30 command: the event can follow one clock later). Returns the event after this posedge.
    pub fn clock(&mut self, s: &TrigSettings, la: i8, lb: i8, arm: bool, force: bool) -> Option<TrigEvent> {
        let r = self.clone(); // register values before the posedge
        let ty = s.kind & 7;
        let timed_lt = s.shorter && (ty == 1 || ty == 4);

        // configuration copies and the time / holdoff pipelines (inputs of this clock)
        self.src_b = s.source & 1 == 1;
        self.falling = s.falling;
        self.t_edge = ty == 0 || ty >= 6;
        self.t_pulse = ty == 1;
        self.t_timeout = ty == 2;
        self.t_runt = ty == 3;
        self.t_slope = ty == 4;
        self.t_window = ty == 5;
        self.q_lt = timed_lt;
        self.q_ldz = ty == 3 || ty == 4;
        self.lim_a = (s.time as u64).wrapping_sub(1 + timed_lt as u64) & MASK33;
        self.lim_raw = r.lim_a;
        self.lim = if r.t_runt { 0 } else { r.lim_raw };
        // D / Q compares of the decoded type registers (+ slope) and the limit register chunks
        self.cfg_ty_chg = (self.t_edge, self.t_pulse, self.t_timeout, self.t_runt, self.t_slope, self.t_window, self.q_lt, self.falling)
            != (r.t_edge, r.t_pulse, r.t_timeout, r.t_runt, r.t_slope, r.t_window, r.q_lt, r.falling);
        for i in 0..3 {
            self.cfg_lim_chg[i] = (self.lim >> (11 * i)) & 0x7FF != (r.lim >> (11 * i)) & 0x7FF;
        }
        self.t_nz = s.time != 0;
        self.zero_ok = r.q_lt && r.t_nz;
        self.h_a = (s.holdoff as u64).wrapping_sub(1) & MASK33;
        self.h_lim = r.h_a;

        // thresholds (absolute level mode) of the registered source
        let ch = r.src_b as usize;
        self.thr_hi = s.hi[ch];
        self.thr_lo = s.lo[ch];
        self.thr_in_lo = sat8(r.thr_lo as i16 + RUNT_DEPTH);
        self.thr_in_hi = sat8(r.thr_hi as i16 - RUNT_DEPTH);

        // stage 1: slot samples
        let src_sample = if r.src_b { lb } else { la };
        self.slot0 = if s.single { la } else { src_sample };
        self.slot1 = if s.single { lb } else { src_sample };
        self.idx1 = (self.t & ((1 << IDX_BITS) - 1)) as u32;

        // stage 2: compares (high inclusive, low exclusive)
        self.at_hi0 = r.slot0 >= r.thr_hi;
        self.above_lo0 = r.slot0 > r.thr_lo;
        self.at_hi1 = r.slot1 >= r.thr_hi;
        self.above_lo1 = r.slot1 > r.thr_lo;
        let (in_lo0, in_hi0) = (r.slot0 >= r.thr_in_lo, r.slot0 <= r.thr_in_hi);
        let (in_lo1, in_hi1) = (r.slot1 >= r.thr_in_lo, r.slot1 <= r.thr_in_hi);
        self.runt_in0 = if r.falling { in_hi0 } else { in_lo0 };
        self.runt_in1 = if r.falling { in_hi1 } else { in_lo1 };
        self.win_inner0 = in_lo0 && in_hi0;
        self.win_inner1 = in_lo1 && in_hi1;
        self.idx2 = r.idx1;

        // stage 3: hysteresis + qualifier
        let f = r.falling;
        let state0 = r.at_hi0 || (r.above_lo0 && r.above);
        let state1 = r.at_hi1 || (r.above_lo1 && state0);
        let edge0 = (state0 ^ f) && !(r.above ^ f);
        let edge1 = (state1 ^ f) && !(state0 ^ f);
        let (hi0, hi1) = (r.at_hi0, r.at_hi1);
        let (lo0, lo1) = (!r.above_lo0 && !r.at_hi0, !r.above_lo1 && !r.at_hi1);
        let idl_p0 = if f { r.zq_hi } else { r.zq_lo };
        let idl_p1 = if f { hi0 } else { lo0 };
        let mid_p0 = !r.zq_hi && !r.zq_lo;
        let mid_p1 = !hi0 && !lo0;
        let (mid0, mid1) = (!hi0 && !lo0, !hi1 && !lo1);
        let (on_p0, on0, on1) = (r.above ^ f, state0 ^ f, state1 ^ f);
        let (ec0, ec1) = (state0 ^ r.above, state1 ^ state0);
        let zc0 = (hi0 ^ r.zq_hi) || (lo0 ^ r.zq_lo);
        let zc1 = (hi1 ^ hi0) || (lo1 ^ lo0);
        let (idl0, idl1) = if f { (hi0, hi1) } else { (lo0, lo1) };
        // runt depth flag: cleared by an idle sample, set by a sample beyond the inner threshold
        let deep_s0 = !idl0 && (r.runt_deep || r.runt_in0);
        self.runt_deep = !idl1 && (deep_s0 || r.runt_in1);
        let end0 = (r.t_pulse && ec0 && !on0) || (r.t_runt && mid_p0 && idl0 && !on_p0 && r.runt_deep) || (r.t_slope && edge0);
        let end1 = (r.t_pulse && ec1 && !on1) || (r.t_runt && mid_p1 && idl1 && !on0 && deep_s0) || (r.t_slope && edge1);
        let z0 = r.t_slope && idl_p0;
        let z1 = (if r.q_ldz { zc0 } else { ec0 }) || (r.t_slope && idl_p1);
        // window inside state: set by an inner sample, cleared by a high / low one, held in the rest of mid
        let ins0 = r.win_inner0 || (mid0 && r.win_inside);
        let ins1 = r.win_inner1 || (mid1 && ins0);
        self.win_inside = ins1;
        let win0 = if f { ins0 && !r.win_inside } else { r.win_inside && !ins0 };
        let win1 = if f { ins1 && !ins0 } else { ins0 && !ins1 };
        // stage 4 (holdoff + one event per arm rise) from the registers before the posedge: its real fire of a type 2
        // event consumes the due timeout in the same clock (trigger.py `timeout_consumed`)
        let h_ok = r.h_cnt & TOP != 0;
        let real = r.edge && h_ok;
        let arm_rise = arm && !r.arm_q;
        let fire = arm && (!r.fired || arm_rise) && (real || r.force);
        let consumed = r.t_timeout && fire && real;

        let cnt_neg = r.cnt & TOP != 0;
        let cnt_ok = cnt_neg ^ r.q_lt;
        // timeout due as a level (type 2): pending until consumed by a real fire or ended by an edge
        let t_fire = r.to_pend && cnt_neg && !ec0 && !ec1 && !consumed;
        let cfg_chg = r.cfg_ty_chg || r.cfg_lim_chg.iter().any(|&c| c);
        let fresh_ok = r.qual_fresh && !cfg_chg;
        let q0 = (r.t_edge && edge0)
            || (end0 && if z0 { r.zero_ok } else { cnt_ok && fresh_ok })
            || (r.t_window && win0)
            || (r.t_timeout && t_fire && fresh_ok);
        let q1 = (r.t_edge && edge1) || (end1 && if z1 { r.zero_ok } else { cnt_ok && fresh_ok }) || (r.t_window && win1);
        let load = if r.q_ldz { zc0 || zc1 } else { ec0 || ec1 };
        self.qual_fresh = !cfg_chg && (r.qual_fresh || load);
        self.cnt = if load { r.lim } else if cnt_neg { r.cnt } else { r.cnt.wrapping_sub(1) & MASK33 };
        self.zq_hi = hi1;
        self.zq_lo = lo1;
        self.to_pend = if ec1 { !on1 } else if ec0 { !on0 } else { r.to_pend && !(consumed || (t_fire && !r.t_timeout)) };
        self.above = state1;
        self.idx3 = r.idx2;
        self.edge = q0 || q1;
        self.edge_lane = !q0;

        // sweep normal: the force register = the 0x30 strobe
        self.force = force;

        // holdoff + stage 4 (fire computed above)
        self.arm_q = arm;
        self.event = fire;
        self.h_cnt = if fire && real { r.h_lim } else if h_ok { r.h_cnt } else { r.h_cnt.wrapping_sub(1) & MASK33 };
        if fire {
            self.fired = true;
            self.idx = r.idx3;
            self.lane = real && r.edge_lane;
            self.forced = !real;
        } else if arm_rise {
            self.fired = false;
        }
        self.t += 1;
        fire.then_some(TrigEvent { idx: self.idx, lane: self.lane, forced: self.forced })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VECTORS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../testdata/trig_s4_4_vectors.txt");

    /// Replay every vector of the reference model in order from power-up; the events must equal its `E`
    /// lines (count, clock, idx, lane, forced). The failure names the first differing clock.
    #[test]
    fn replays_the_reference_vectors() {
        let text = std::fs::read_to_string(VECTORS).expect("testdata/trig_s4_4_vectors.txt");
        let (mut m, mut s) = (TrigModel::new(), TrigSettings::default());
        let (mut want, mut got) = (Vec::new(), Vec::new());
        let (mut clock, mut vectors, mut v_at) = (0u64, 0, 0u64);
        for line in text.lines().filter(|l| !l.is_empty() && !l.starts_with('#')) {
            let w: Vec<i64> = line.split_whitespace().skip(usize::from(line.starts_with(['V', 'E']))).map(|x| x.parse().unwrap()).collect();
            match line.as_bytes()[0] {
                b'V' => {
                    assert_eq!(w[1] as u64, clock, "V {} starts at clock {} (replayed {clock})", w[0], w[1]);
                    s = TrigSettings {
                        kind: w[2] as u8, shorter: w[3] == 1, time: w[4] as u32, holdoff: w[5] as u32, source: w[6] as u8,
                        falling: w[7] == 1, hi: [w[8] as i8, w[10] as i8], lo: [w[9] as i8, w[11] as i8], single: w[12] == 1,
                    };
                    vectors += 1;
                    v_at = clock;
                }
                b'E' => want.push((w[0] as u64, w[1] as u32, w[2] == 1, w[3] == 1)),
                _ => {
                    let at = clock;
                    if let Some(e) = m.clock(&s, w[0] as i8, w[1] as i8, w[2] == 1, w[3] == 1) {
                        got.push((at, e.idx, e.lane, e.forced, vectors - 1, at - v_at));
                    }
                    clock += 1;
                }
            }
        }
        assert_eq!(vectors, 164, "vectors in the file (72 random + 19 directed runt depth + 2 directed timeout + 8 directed window dither + 48 directed boundary + 8 directed cfg change (4 pairs) + 7 long)");
        let n = want.len().min(got.len());
        for i in 0..n {
            let (g, w) = (got[i], want[i]);
            assert!((g.0, g.1, g.2, g.3) == w,
                    "event {i}: model {:?} (vector {}, clock {} of it) != reference E {:?}; first differing clock {}",
                    (g.0, g.1, g.2, g.3), g.4, g.5, w, g.0.min(w.0));
        }
        assert_eq!(got.len(), want.len(), "event count; first extra / missing at clock {:?}",
                   got.get(n).map(|g| g.0).or(want.get(n).map(|w| w.0)));
        assert!(want.len() > 400);
        // Item 3 (ref_model.py gen_directed tmo): real events at these vector-relative clocks
        let real_at = |v: usize| got.iter().filter(|g| g.4 == v && !g.3).map(|g| g.5).collect::<Vec<_>>();
        assert_eq!(real_at(91), [37], "tmo_late_arm: once, at the first armed clock");
        assert_eq!(real_at(92), [32, 73], "tmo_in_holdoff: the held timeout once, when the holdoff ends");
    }

    /// Runt events of a sample stream (DUAL: one sample per clock) under type 3, thresholds hi / lo, re-armed every 12
    /// clocks after a 12-clock settle.
    fn runt_events(falling: bool, hi: i8, lo: i8, samples: &[i8]) -> usize {
        let s = TrigSettings { kind: 3, falling, hi: [hi; 2], lo: [lo; 2], ..Default::default() };
        let mut m = TrigModel::new();
        let settle = [-128i8; 12];
        let tail = [-128i8; 4];
        let all: Vec<(i8, bool)> = settle.iter().map(|&x| (x, false))
            .chain(samples.iter().enumerate().map(|(k, &x)| (x, k % 12 != 0)))
            .chain(tail.iter().map(|&x| (x, false))).collect();
        all.iter().filter_map(|&(x, arm)| m.clock(&s, x, x, arm, false)).filter(|e| !e.forced).count()
    }

    /// Runt-neg idle-threshold dither (+-1 code, mid runs of several clocks) is no runt in both polarities;
    /// a runt peaking 3 codes past the idle threshold does not fire, one peaking 4 codes does.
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
        // narrow band: lo + 4 is active (no runt); saturated inner thresholds are never reached in mid
        assert_eq!(runt_events(false, 4, 0, &pulses(-20, 4)), 0, "hi = lo + 4: peak is active");
        assert_eq!(runt_events(false, 127, 124, &pulses(100, 126)), 0, "inner 127 (saturated)");
        assert_eq!(runt_events(true, -125, -128, &pulses(-100, -127)), 0, "inner -128 (saturated)");
        assert!(runt_events(false, 127, 120, &pulses(100, 124)) >= 4, "inner 124");
    }

    /// The row words map onto the settings (type word, sign of the 8-bit thresholds).
    #[test]
    fn settings_from_rows() {
        let s = TrigSettings::from_rows(1 | 8, 125, 3, 1, 1, [127, (-12i16) as u16], [0, (-128i16) as u16], false);
        assert_eq!((s.kind, s.shorter, s.time, s.holdoff, s.source, s.falling), (1, true, 125, 3, 1, true));
        assert_eq!((s.hi, s.lo, s.type_word()), ([127, -12], [0, -128], 9));
    }
}
