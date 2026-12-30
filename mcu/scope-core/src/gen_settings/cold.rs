//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;
use crate::model::Generator;
use crate::num::cold::limit;

/// A level field value (mV) in 32 bits; one past them is far outside every level limit.
fn level_mv(v: i64) -> i32 {
    limit(v, i32::MIN, i32::MAX)
}

/// The Type list entry `v` (0..TYPE_COUNT, or an unlisted frame): the built-in waveform name,
/// ARB<n> or the frame name; a value past the list reads as built-in 0.
pub fn type_name(v: u8) -> &'static str {
    const FILES: [&str; 8] = ["ARB1", "ARB2", "ARB3", "ARB4", "ARB5", "ARB6", "ARB7", "ARB8"];
    const FRAMES: [&str; BITS_PATTERN.len()] = ["UART", "LIN", "CAN", "LIN bad", "CAN bad"];
    match TypeEntry::from_u8(v) {
        Some(TypeEntry::File(n)) => FILES[usize::from(n - 1)],
        Some(TypeEntry::Frame(i)) => FRAMES[i],
        Some(TypeEntry::Builtin(a)) => a.name(),
        None => Arb::ALL[0].name(),
    }
}

/// `loading`: a file load runs; `before` / `after`: the settings around the change.
pub fn load_gate(loading: bool, before: &GenSettings, after: &GenSettings) -> LoadGate {
    if !loading {
        LoadGate::Go
    } else if after.on != before.on || !gen::same_table(&before.gen(), &after.gen()) {
        LoadGate::Rerender
    } else {
        LoadGate::Refuse
    }
}

impl GenSettings {
    /// What an edge of `edge_ns` leaves of the other one, `other_ns` (the edge set last is the one
    /// the caller meant, so a SCPI message or a recall that sets Duty, Rise, Fall in any order ends
    /// on its values when they fit).
    #[inline(never)]
    fn beside_edge(&self, edge_ns: u32, other_ns: u32) -> u32 {
        let left = self.edge_room_ns().saturating_sub(u64::from(edge_ns));
        u64::from(other_ns).min(left) as u32
    }

    /// The output (also at the top of a sweep or of the FM) is above the top frequency the maker
    /// names for `generator`: played, but out of specification. DC has no frequency.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn out_of_spec(&self, generator: Option<Generator>) -> bool {
        self.kind != Kind::Dc
            && generator
                .is_some_and(|g| self.reach().1 > u64::from(g.spec_mhz.get()) * 1_000_000_000_000)
    }

    /// The output setting for gen::apply.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn gen(&self) -> Gen {
        Gen {
            shape: self.shape(),
            f_uhz: self.f_uhz,
            ampl_mv: self.ampl() as u32,
            offset_mv: self.get(Field::Offset) as i32,
            load: self.load(),
        }
    }

    /// Clamp the levels to +-`peak_mv` (it moves with the modulation's reach too: `set_mod`).
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn reclamp_levels(&mut self) {
        let p = self.peak_mv();
        let (hi, lo) = (self.hi_mv, self.lo_mv);
        let (mut hi, mut lo) = (hi.min(p), lo.max(-p));
        if hi - lo < AMPL_MIN_MV {
            lo = hi - AMPL_MIN_MV;
            if lo < -p {
                lo = -p;
                hi = -p + AMPL_MIN_MV;
            }
        }
        (self.hi_mv, self.lo_mv) = (hi, lo);
    }

    /// The largest amplitude (mV) the load and the offset leave (Field::Ampl's clamp).
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn ampl_max(&self) -> u32 {
        // An odd centre moves one half mV to the even one (see `centre_for`), toward zero: one mV
        // more room.
        let c = self.centre();
        (2 * self.peak_mv() - c.abs() + (c & 1)).max(AMPL_MIN_MV) as u32
    }

    /// Field value in its 10^base units.
    pub fn get(&self, f: Field) -> i64 {
        match f {
            Field::Freq => self.f_uhz as i64,
            Field::Period => self.period_ns as i64,
            Field::Ampl => i64::from(self.ampl()),
            Field::High => i64::from(self.hi_mv),
            Field::Low => i64::from(self.lo_mv),
            // Half a mV rounds toward zero: with whole mV levels an odd amplitude puts the centre
            // on a half mV, and both parities of the centre must show the same Offset (a 1 mV
            // amplitude step never moves it; away from zero, 0 and an odd amplitude showed 1).
            Field::Offset => i64::from(self.centre() / 2),
            Field::Symmetry => i64::from(self.symmetry),
            Field::Duty => i64::from(self.duty),
            Field::Width => (u64::from(self.duty) * self.period_ns / 1000) as i64,
            Field::Rise => i64::from(self.rise_ns),
            Field::Fall => i64::from(self.fall_ns),
            Field::Type => i64::from(self.arb),
            Field::Ohm => i64::from(self.ohm),
            Field::HighZ => i64::from(self.high_z),
        }
    }

    /// Set a modulation field, clamped at the carrier. A new sweep stop / FM deviation moves the
    /// amplitude limit: the levels follow with `reclamp_levels` when the edit is complete
    /// (`step_mod`, app `gen_change`), so a SCPI message of several sets is limited once, at its
    /// end.
    pub fn set_mod(&mut self, f: ModField, v: i64) {
        self.modulation.set(f, v, self.f_uhz);
        self.reclamp_f2();
    }

    /// The largest Stop / Deviation that the output reaches at the present shape and carrier: the
    /// deviation keeps fc - dev and fc + dev inside the shape's range, the sweep stops at the
    /// shape's top frequency.
    #[cfg_attr(target_os = "none", optimize(size))] // per edit
    pub(super) fn f2_limit_hz(&self, f: ModField) -> u32 {
        let max_uhz = self.shape().max_uhz();
        match f {
            ModField::Dev => GenMod::dev_limit_hz(self.f_uhz, max_uhz),
            _ => (max_uhz / 1_000_000) as u32,
        }
    }

    /// Invariant: in Sweep the Stop and in FM the Deviation is the value of the output, cut to its
    /// own `f2_limit_hz`, so the screen and SCPI show what the output does. A mode leaves the value
    /// it does not have alone (that one is cut when its mode starts). Called by every way to a new
    /// mode, shape, carrier or value.
    pub(super) fn reclamp_f2(&mut self) {
        let field = match self.modulation.mode() {
            ModMode::Sweep => ModField::Stop,
            ModMode::Fm => ModField::Dev,
            _ => return,
        };
        let capped = self.modulation.get(field).min(i64::from(self.f2_limit_hz(field)));
        self.modulation.set(field, capped, self.f_uhz);
    }

    /// Set a field (clamped to the shape's / load's limits; dependent values follow). False when
    /// the shape has no such field: DC takes its level only from Offset, so Ampl / High / Low are
    /// refused.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn set(&mut self, f: Field, v: i64) -> bool {
        let max_uhz = self.shape().max_uhz();
        match f {
            Field::Freq => {
                self.f_uhz = (v.max(0) as u64).clamp(gen::MIN_UHZ, max_uhz);
                self.period_ns = div_round_u(gen::NS_X_UHZ, self.f_uhz);
                self.reclamp_edges();
                self.reclamp_burst_period();
                self.reclamp_f2();
                self.reclamp_levels(); // the amplitude limit depends on the frequency
            }
            Field::Period => {
                let min_ns = gen::NS_X_UHZ.div_ceil(max_uhz);
                self.period_ns = (v.max(0) as u64).clamp(min_ns, PERIOD_MAX_NS);
                self.f_uhz =
                    div_round_u(gen::NS_X_UHZ, self.period_ns).clamp(gen::MIN_UHZ, max_uhz);
                self.reclamp_edges();
                self.reclamp_burst_period();
                self.reclamp_f2();
                self.reclamp_levels();
            }
            Field::Ampl | Field::High | Field::Low if self.kind == Kind::Dc => return false,
            Field::Ampl => {
                let c = self.centre();
                let a = level_mv(v).clamp(AMPL_MIN_MV, self.ampl_max() as i32);
                let hi = (Self::centre_for(c, a) + a) / 2;
                (self.hi_mv, self.lo_mv) = (hi, hi - a);
            }
            Field::High => {
                self.hi_mv = level_mv(v).min(self.peak_mv()).max(self.lo_mv + AMPL_MIN_MV);
            }
            Field::Low => {
                self.lo_mv = level_mv(v).max(-self.peak_mv()).min(self.hi_mv - AMPL_MIN_MV);
            }
            Field::Offset => {
                let p = self.peak_mv();
                let (hi, lo) = (self.hi_mv, self.lo_mv);
                let c = hi + lo;
                // Past 3 * peak + 1 mV the shift already sits on its limit (the centre is within
                // +-2 * peak): the cut keeps `2 * v` far from an overflow and gives the same
                // result.
                let v = level_mv(v).clamp(-(4 * p + 4), 4 * p + 4);
                // The centre that shows v: with an odd amplitude it is odd, half a mV beyond v (v =
                // 0 keeps its side).
                let side = if v != 0 {
                    v.signum()
                } else if c < 0 {
                    -1
                } else {
                    1
                };
                let d = ((2 * v + (c & 1) * side - c) / 2).min(p - hi).max(-p - lo);
                (self.hi_mv, self.lo_mv) = (hi + d, lo + d);
            }
            Field::Symmetry => self.symmetry = limit(v, 0, 1000) as u16,
            Field::Duty => {
                self.duty = limit(v, 1, 999) as u16;
                self.reclamp_edges();
            }
            Field::Width => {
                // A width of one period or more is the largest duty; the cut keeps `* 1000` inside
                // u64.
                let width_ns = (v.max(0) as u64).min(self.period_ns);
                let duty = div_round_u(width_ns * 1000, self.period_ns);
                self.duty = duty.clamp(1, 999) as u16;
                self.reclamp_edges();
            }
            Field::Rise => {
                self.rise_ns = v.clamp(0, self.edge_max_ns()) as u32;
                self.fall_ns = self.beside_edge(self.rise_ns, self.fall_ns);
            }
            Field::Fall => {
                self.fall_ns = v.clamp(0, self.edge_max_ns()) as u32;
                self.rise_ns = self.beside_edge(self.fall_ns, self.rise_ns);
            }
            Field::Type => {
                self.arb = v.rem_euclid(TYPE_COUNT as i64) as u8;
                self.sync_serial_rate();
            }
            Field::Ohm => {
                self.ohm = limit(v, 1, OHM_MAX) as u16;
                self.reclamp_levels();
            }
            Field::HighZ => self.set_high_z(v != 0),
        }
        true
    }

    /// The values a frequency change clamps (`set` Freq).
    pub fn freq_dependent(&self) -> FreqDependent {
        FreqDependent {
            f_uhz: self.f_uhz,
            period_ns: self.period_ns,
            hi_mv: self.hi_mv,
            lo_mv: self.lo_mv,
            rise_ns: self.rise_ns,
            fall_ns: self.fall_ns,
            count: self.modulation.count(),
            burst_us: self.modulation.burst_period_us(),
            dev_hz: self.modulation.dev_hz(),
            dc_ampl: if self.kind == Kind::Dc { self.pre_dc_ampl } else { 0 },
            edge_set: None,
        }
    }

    /// The user turned the settings with the values `point` into these while a sweep steps the
    /// frequency: a value the edit set goes into `kept`, what the end of the sweep gives back
    /// (`give_back`). A value that only follows the edit (a new Duty cuts the edges, an edge the
    /// other one, a new shape the frequency) leaves `kept` alone: it is what the limits of these
    /// settings make of `point`. The levels of `kept` are those the same edits give without a
    /// sweep; the other values are not cut here, a later edit may make the room again.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn keep_edit(&self, kept: &mut FreqDependent, point: &FreqDependent) {
        if self.f_uhz != point.f_uhz.min(self.shape().max_uhz()) {
            (kept.f_uhz, kept.period_ns) = (self.f_uhz, self.period_ns);
        }
        let now = &self.modulation;
        let mut follow = *self;

        follow.set_mod(ModField::Dev, i64::from(point.dev_hz));
        if now.dev_hz() != follow.modulation.dev_hz() {
            kept.dev_hz = now.dev_hz();
        }
        // the count first: a longer burst lifts the period
        follow.set_mod(ModField::Cycles, i64::from(point.count));
        follow.set_mod(ModField::Period, i64::from(point.burst_us));
        if now.count() != follow.modulation.count() {
            kept.count = now.count();
            follow.set_mod(ModField::Cycles, i64::from(now.count()));
        }
        if now.burst_period_us() != follow.modulation.burst_period_us() {
            kept.burst_us = now.burst_period_us();
        }

        (follow.rise_ns, follow.fall_ns) = (point.rise_ns, point.fall_ns);
        follow.reclamp_edges();
        let (rise, fall) = (follow.rise_ns, follow.fall_ns);
        let rise_set = self.rise_ns != rise && self.rise_ns != self.beside_edge(self.fall_ns, rise);
        let fall_set = self.fall_ns != fall && self.fall_ns != self.beside_edge(self.rise_ns, fall);
        if rise_set {
            kept.rise_ns = self.rise_ns;
        }
        if fall_set {
            kept.fall_ns = self.fall_ns;
        }
        kept.edge_set = match (rise_set, fall_set) {
            (true, false) => Some(Edge::Rise),
            (false, true) => Some(Edge::Fall),
            (true, true) => None,
            (false, false) => kept.edge_set,
        };

        follow.modulation = self.modulation; // the amplitude limit is that of the mode now
        follow.take_levels(point);
        let mut end = *self;
        end.give_back(kept);
        self.edit_levels(&follow, &mut end);
        (kept.hi_mv, kept.lo_mv) = (end.hi_mv, end.lo_mv);
        kept.dc_ampl = end.freq_dependent().dc_ampl;
    }

    /// The edit of the levels that made these settings out of `follow` (what the limits make of the
    /// point's), made on `end`: a new Offset keeps the amplitude, a new amplitude the centre, a new
    /// High or Low the other level.
    ///
    /// Only the levels before (`follow`) and after (`self`) are compared, not the messages: from
    /// the point's (1511, -1511), Ampl 2000 with Offset 511 in one message and Low -489 alone both
    /// end at (1511, -489), but Low alone must give (2500, -489); no comparison of levels tells
    /// them apart, so Low alone is given back as the pair is (a known limit).
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn edit_levels(&self, follow: &GenSettings, end: &mut GenSettings) {
        let mut by_ampl = *follow;
        by_ampl.set(Field::Ampl, i64::from(self.ampl()));
        let fields: &[Field] = if self.ampl() == follow.ampl() {
            &[Field::Offset]
        } else if (self.hi_mv, self.lo_mv) == (by_ampl.hi_mv, by_ampl.lo_mv) {
            &[Field::Ampl]
        } else {
            // High again: a Low below the other level of `end` makes the room for it
            &[Field::High, Field::Low, Field::High]
        };
        for &f in fields {
            if self.get(f) != follow.get(f) {
                end.set(f, self.get(f));
            }
        }
    }

    /// The levels of `from` in this shape, load and mode, as the same change of them without a
    /// sweep leaves the levels: cut to the peak, in DC collapsed with the amplitude held, out of DC
    /// with that amplitude again.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn take_levels(&mut self, from: &FreqDependent) {
        (self.hi_mv, self.lo_mv) = (from.hi_mv, from.lo_mv);
        self.reclamp_levels();
        if self.kind == Kind::Dc {
            self.pre_dc_ampl = from.dc_ampl;
            if from.dc_ampl == 0 {
                self.pre_dc_ampl = (from.hi_mv - from.lo_mv).min(i32::from(u16::MAX)) as u16;
            }
            self.collapse_to_dc_levels();
        } else if from.dc_ampl != 0 {
            self.set(Field::Ampl, i64::from(from.dc_ampl));
        }
    }

    /// The end of a sweep: the frequency and the values its steps cut become those of `kept`, cut
    /// to what the shape and the carrier allow now (`set` Freq). The edge the user set stays, the
    /// other one gives way.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn give_back(&mut self, kept: &FreqDependent) {
        (self.f_uhz, self.period_ns) = (kept.f_uhz, kept.period_ns);
        if self.f_uhz > self.shape().max_uhz() {
            self.set(Field::Freq, self.f_uhz as i64);
        }
        let (rise, fall) = (i64::from(kept.rise_ns), i64::from(kept.fall_ns));
        match kept.edge_set {
            None => {
                (self.rise_ns, self.fall_ns) = (kept.rise_ns, kept.fall_ns);
                self.reclamp_edges();
            }
            Some(Edge::Rise) => {
                self.set(Field::Fall, fall);
                self.set(Field::Rise, rise);
            }
            Some(Edge::Fall) => {
                self.set(Field::Rise, rise);
                self.set(Field::Fall, fall);
            }
        }
        // the count first: a longer burst needs the longer period it allows
        self.set_mod(ModField::Cycles, i64::from(kept.count));
        self.set_mod(ModField::Period, i64::from(kept.burst_us));
        self.set_mod(ModField::Dev, i64::from(kept.dev_hz));
        self.take_levels(kept);
    }
}
