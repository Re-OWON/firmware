//! Self-cal and capture-phase replies: `SCAL?`, `SCAL? <ch> <LO|HI|BW|AD|MI>`, `SCAL CLEAR`, `SCAL
//! SET`,
//! `SCAL HALF?` (and its `SWEEP` form), `FE?`, `PHASE`, `PHASE?`, `PHASE SET`, `PHASE SCAN`,
//! `PLOG?`: raw
//! records (reply::raw; the host text in the host decoder, pinned by its selftest). Each doc names
//! the record and the host text.
use super::raw::{put_words, rec, words};
use crate::{Line, ReplyText};
use fpgamap::phase::{LogRecord, Trace as PhaseTrace};
use scope_core::channel::ChannelId;
use scope_core::selfcal::{Cell, Point, Sample, Trace};

/// `%SCALCLR <has store>` (host text `SCAL cleared` + ` (no store)` when no settings store exists).
pub fn cleared(has_store: bool) -> impl ReplyText {
    move |out: &mut Line| put_words(out, "SCALCLR", &words![has_store])
}

/// The position of a Self-cal model: range, point (0 / 1), iterations per channel.
#[derive(Clone, Copy)]
pub struct Pos {
    pub range: u8,
    pub point: Point,
    pub iter: [u8; 2],
}

impl Pos {
    /// The position word of the record.
    fn word(&self) -> u32 {
        u32::from(self.range)
            | u32::from(self.point.number()) << 8
            | u32::from(self.iter[0]) << 16
            | u32::from(self.iter[1]) << 24
    }
}

/// Where the last run ended (idle only): position, the failing channel (0-based), the correction reached there
/// (`corr` = both channels at that range / point) and each channel's last measurement.
pub struct End {
    pub pos: Pos,
    pub fail_ch: Option<u8>,
    pub corr: [i16; 2],
    pub m: [Option<Sample>; 2],
}

/// `%SCAL <flags> <run pos> <prog> <note> [<end pos> <corr1> <corr2> [<m1 mean> <m1 p2p|base|top>] [<m2 ..>]] [<step> ...]`
/// (raw record): flags bit 0 run, 1 stored, 2 end, 3 fail_ch, 4 / 5 m1 / m2 known, bits 8..15 percent, 16..23 fail_ch; pos =
/// range | point << 8 | iter a << 16 | iter b << 24; prog = done | total << 16; note a text field; m = p2p | base << 8 | top << 16
/// (i8 bytes); a step = its pos word, both means, before a, after a, before b, after b.
/// Host text: `SCAL run <pct>% r<r> p<p> i<a>,<b>` (`run`) or `SCAL idle`, then ` note=<tag> stored=<0|1>`, ` end ...` when idle
/// with a last run, then ` busy=<0|1> prog=<done>/<total>` (busy 1 = a Self-cal run is in flight; prog = the run's steps done of
/// its total, idle: the last run's, `0/<total>` before any run; always printed, so a cut trace never loses it), then the trace steps ` |r<r>p<p>i<a>,<b> <mean|-> <mean|-> <before>><after>,<before>><after>`.
/// The line is cut at LINE_CAP like every reply (a long trace loses its tail).
pub fn query<'a>(
    run: Option<(u8, Pos)>,
    note: &'a str,
    stored: bool,
    end: Option<&'a End>,
    prog: (u16, u16),
    steps: impl Iterator<Item = &'a Trace> + 'a,
) -> impl ReplyText + 'a {
    let mut flags = u32::from(run.is_some()) | u32::from(stored) << 1;
    if let Some(e) = end {
        flags |= 4
            | u32::from(e.fail_ch.is_some()) << 3
            | u32::from(e.m[0].is_some()) << 4
            | u32::from(e.m[1].is_some()) << 5;
        flags |= u32::from(e.fail_ch.unwrap_or(0)) << 16;
    }
    let (pct, rpos) = run.map_or((0, 0), |(pct, p)| (u32::from(pct), p.word()));
    rec("SCAL", move |r| {
        r.ws(&[flags | pct << 8, rpos, u32::from(prog.0) | u32::from(prog.1) << 16]);
        r.text(note);
        if let Some(e) = end {
            r.ws(&words![e.pos.word(), e.corr[0], e.corr[1]]);
            for m in e.m.iter().flatten() {
                r.ws(&words![
                    m.mean_milli_code,
                    u32::from(m.p2p) | u32::from(m.base as u8) << 8 | u32::from(m.top as u8) << 16,
                ]);
            }
        }
        for t in steps {
            r.ws(&words![
                Pos { range: t.range, point: t.point, iter: t.iter }.word(),
                t.mean_mc[0],
                t.mean_mc[1],
                t.before[0],
                t.after[0],
                t.before[1],
                t.after[1],
            ]);
        }
    })
}

/// `%SCALC <ch> <end> <code> ...` (host text `SCAL<ch><LO|HI|BW|AD|MI> <code> ...`): one cell of one channel over the ranges
/// (`ch` 0-based, `end` 0 = LO, 1 = HI, 2 = BW: selfcal::BW_CELL, the 20 MHz limit cell, 3 = AD: selfcal::HALF_CELL, gain and trim of the ADC halves).
pub fn end_codes(ch: ChannelId, end: Cell, codes: &[i16]) -> impl ReplyText + '_ {
    rec("SCALC", move |r| {
        r.ws(&words![ch.index() as u32, end.number()]);
        for code in codes {
            r.w(*code);
        }
    })
}

/// How a `SCAL SET` ended (fw selfcal_set_cell; `end` 0 = LO, `ch` 0-based).
pub enum SetOutcome {
    /// Applied: the cell, the new code and the one it had.
    Applied { ch: ChannelId, range: u8, end: Cell, code: i16, was: i16 },
    /// A Self-cal run is active.
    Running,
    /// No master calibration record.
    NoCal,
    /// Range outside `min..=max`.
    NoSuchCell { min: u8, max: u8 },
    /// The cell has no DAC span.
    NoSpan { range: u8, end: Cell },
    /// Code outside `-limit..limit`.
    Code { range: u8, end: Cell, code: i16, limit: i16 },
    /// The cell is in RAM, the restart that applies it was refused: another FPGA image (FWA-58).
    NotClean { id: u16, map_rev: u16 },
}

/// `%SCALSET <kind> ...` of `o` (kind 0 Applied <ch> <range> <end> <code> <was>, 1 Running, 2 NoCal, 3 NoSuchCell <min> <max>,
/// 4 NoSpan <range> <end>, 5 Code <range> <end> <code> <limit>,
/// 6 NotClean <image id> <map_rev>: stored, not applied); host text `SCAL SET <ch> r<r> <LO|HI|BW|MI> <code> was <was>
/// (RAM only, lost at power-off)` / `ERR SCAL SET: ...`.
pub fn set(o: SetOutcome) -> impl ReplyText {
    move |out: &mut Line| match o {
        SetOutcome::Applied { ch, range, end, code, was } => {
            put_words(
                out,
                "SCALSET",
                &words![0, ch.index() as u32, range, end.number(), code, was],
            );
        }
        SetOutcome::Running => put_words(out, "SCALSET", &[1]),
        SetOutcome::NoCal => put_words(out, "SCALSET", &[2]),
        SetOutcome::NoSuchCell { min, max } => {
            put_words(out, "SCALSET", &words![3, min, max]);
        }
        SetOutcome::NoSpan { range, end } => {
            put_words(out, "SCALSET", &words![4, range, end.number()]);
        }
        SetOutcome::Code { range, end, code, limit } => {
            put_words(out, "SCALSET", &words![5, range, end.number(), code, limit]);
        }
        SetOutcome::NotClean { id, map_rev } => put_words(out, "SCALSET", &words![6, id, map_rev]),
    }
}

/// `%SCALHALF <kind> <ch> <range> ...` of a halves probe (ch, range as asked, ch 0-based): kind 0 = `run` (`None`), kind 1 =
/// measured: `<centre> <gain> <trim>` (signed; other - own half in milli-codes), kind 2 = failed: `<reason>` (0 NoData, 1 Signal, 2 Clipped, 3 Range,
/// 4 NoConverge, 5 NoMaster, 6 NoAcq); host text `SCAL HALF ch <ch+1> range <r> run` | `.. centre <mc> gain <n> trim <n>` | `.. fail <reason>`.
pub fn half(
    ch: ChannelId,
    range: u8,
    outcome: Option<Result<scope_core::selfcal::HalfReading, scope_core::selfcal::Fail>>,
) -> impl ReplyText {
    move |out: &mut Line| {
        let (ch, range) = (ch.index() as u32, u32::from(range));
        match outcome {
            None => put_words(out, "SCALHALF", &[0, ch, range]),
            Some(Ok(h)) => {
                put_words(out, "SCALHALF", &words![1, ch, range, h.centre_mc, h.gain, h.trim]);
            }
            Some(Err(f)) => {
                put_words(out, "SCALHALF", &words![2, ch, range, f.wire_code()]);
            }
        }
    }
}

/// `%SCALTRIM <kind> <ch> ...` of `SCAL TRIM` (ch 0-based): kind 0 = `run`, kind 1 = measured and stored `<trim> <was> <in force>
/// <has store>` (offset trim in codes, the one in force before it, as `SCAL? <ch> AD`; in force 0 = no Self-cal with a match of
/// the halves is stored, so nothing was), kind 2 = failed `<reason>` (as `half`: 0 NoData, 1 Signal, 2 Clipped, 3 Range = more
/// than the Self-cal's limit, 4 NoConverge, 5 NoMaster, 6 NoAcq), nothing stored. Host text `SCAL TRIM ch <ch+1> run` | `.. trim <n> was <n> stored,
/// in force` | `.. trim <n> was <n> not stored, no Self-cal` (+ ` (no store)` when no settings store exists) | `.. fail <reason>`.
pub fn trim(
    ch: ChannelId,
    outcome: Option<Result<(i16, i16, bool, bool), scope_core::selfcal::Fail>>,
) -> impl ReplyText {
    move |out: &mut Line| {
        let ch = ch.index() as u32;
        match outcome {
            None => put_words(out, "SCALTRIM", &[0, ch]),
            Some(Ok((trim, was, in_force, has_store))) => put_words(
                out,
                "SCALTRIM",
                &words![1, ch, i32::from(trim), i32::from(was), in_force, has_store,],
            ),
            Some(Err(f)) => {
                put_words(out, "SCALTRIM", &words![2, ch, f.wire_code()]);
            }
        }
    }
}

/// The state of `SCAL GAIN` (`gain`).
#[derive(Clone, Copy, Debug)]
pub enum Gain {
    Run,
    /// Measured and stored. `in_force`: the stored correction has it; false = no Self-cal is stored (or one without a match
    /// of the halves), so it waits for the next one. `has_store`: a settings store exists.
    Done {
        h: scope_core::half_gain::HalfGain,
        in_force: bool,
        has_store: bool,
    },
    /// The signal does not fit; nothing stored.
    Failed(scope_core::half_gain::GainFail),
    /// The generator output was changed meanwhile; nothing stored.
    GenChanged,
    /// The acquisition did not start again; nothing stored.
    NoAcq,
}

/// `%SCALGAIN <kind> <ch> ...` (ch 0-based): kind 0 = `run`, kind 1 = measured and stored `<gain> <ratio> <amp> <in force>
/// <has store>` (gain word 1/16384, other / own half 1e-5, amplitude in milli-codes), kind 2 = failed `<reason>` (0 no
/// signal, 1 amplitude, 2 clipped, 3 not a sine, 4 implausible, 5 gen changed, 6 no acq). Host text `SCAL GAIN ch <ch+1>
/// run` | `.. ratio <x.xxxxx> gain <n> amp <mc> stored, in force` | `.. stored, Self-cal needed`, each + ` (no store)`
/// when no settings store exists | `.. fail <reason>`.
pub fn gain(ch: ChannelId, state: Gain) -> impl ReplyText {
    move |out: &mut Line| {
        use scope_core::half_gain::GainFail;
        let ch = ch.index() as u32;
        let why = match state {
            Gain::Run => return put_words(out, "SCALGAIN", &[0, ch]),
            Gain::Done { h, in_force, has_store } => {
                return put_words(
                    out,
                    "SCALGAIN",
                    &words![1, ch, h.gain, h.ratio_e5, h.amp_mc, in_force, has_store,],
                );
            }
            Gain::Failed(GainFail::NoSignal) => 0,
            Gain::Failed(GainFail::Amplitude) => 1,
            Gain::Failed(GainFail::Clipped) => 2,
            Gain::Failed(GainFail::NotSine) => 3,
            Gain::Failed(GainFail::Implausible) => 4,
            Gain::GenChanged => 5,
            Gain::NoAcq => 6,
        };
        put_words(out, "SCALGAIN", &[2, ch, why]);
    }
}

/// `%SCALSWEEP <kind> <ch> <range> ...` of a halves sweep (ch 0-based, range as asked): kind 0 = `run` (no position ready),
/// kind 1 = a position `<idx 0..28> <even> <odd>` (the means of the even and of the odd samples, signed milli-codes of
/// the pad level), kind 2 = a position without a flat signal `<idx> <reason>` (as `half`). Position idx is at
/// -70 + 5 idx px; the reply of idx 28 is the last. Host text `SCAL SWEEP ch <ch+1> range <r> run` | `.. pos <idx> even <i>
/// odd <i>` | `.. pos <idx> fail <reason>`.
#[expect(
    clippy::type_complexity,
    reason = "the tuple / closure type is the shape of one table row or callback, read once at this place; an alias used once only adds an indirection"
)]
pub fn sweep(
    ch: ChannelId,
    range: u8,
    outcome: Option<Result<(u8, i32, i32), (u8, scope_core::selfcal::Fail)>>,
) -> impl ReplyText {
    move |out: &mut Line| {
        let (ch, range) = (ch.index() as u32, u32::from(range));
        match outcome {
            None => put_words(out, "SCALSWEEP", &[0, ch, range]),
            Some(Ok((idx, even_mc, odd_mc))) => {
                put_words(out, "SCALSWEEP", &words![1, ch, range, idx, even_mc, odd_mc]);
            }
            Some(Err((idx, f))) => {
                put_words(out, "SCALSWEEP", &words![2, ch, range, idx, f.wire_code()]);
            }
        }
    }
}

/// `%FE <cpl 1> <cpl 2> <atten ..> <gcode ..> <ofs ..> <gain A> <B> <adc_ofs ..> <clamp_hi ..> <clamp_lo ..> <gnd ..>` or `%FE`
/// (no write yet); host text `FE cpl=<c1>,<c2> atten=<>,<> gcode=<>,<> ofs=<>,<> gain=<A>,<B> adc_ofs=<A>,<B> clamp_hi=<A>,<B>
/// clamp_lo=<A>,<B> gnd=<A>,<B>` (decimal Fe words: per channel cpl / atten / gcode / ofs, per ADC group the rest), or `FE ERR no write yet`.
pub fn fe(f: Option<&scope_core::fe::Fe>) -> impl ReplyText + '_ {
    move |out: &mut Line| match f {
        Some(f) => put_words(
            out,
            "FE",
            &words![
                f.coupling_code[0],
                f.coupling_code[1],
                f.atten[0],
                f.atten[1],
                f.gain_code[0],
                f.gain_code[1],
                f.offset[0],
                f.offset[1],
                f.gain[0],
                f.gain[1],
                f.adc_ofs[0],
                f.adc_ofs[1],
                f.clamp_hi[0],
                f.clamp_hi[1],
                f.clamp_lo[0],
                f.clamp_lo[1],
                f.gnd_pos[0],
                f.gnd_pos[1],
            ],
        ),
        None => put_words(out, "FE", &[]),
    }
}

/// What `PHASE?` reports of the capture phase.
pub struct Phase<'a> {
    pub phase: u8,
    /// `scan` / `fallback` / `set` / `unsettled` / `stored` / `?`.
    pub how: &'a str,
    /// `clean` / `glitch` / `unproven` of the stored-phase check.
    pub check: Option<&'a str>,
    /// The configuration key (image id, build, kind) and what the stored phase was at that choice (`match` / `mismatch` / `none`).
    pub key: Option<([u16; 3], &'a str)>,
    /// The last scan or check and how long it took (ms).
    pub trace: Option<(PhaseTrace, u32)>,
}

/// `%PHASE <flags> [<phase> <how> [<check>] [<stored> <image> <build> <kind>] [<att> <settle> <void> <ms> <trim a> <trim b> <steps>]]`
/// (raw record; how / check / stored string tokens): flags bit 0 known, 1 check, 2 key, 3 trace, 4 noready, 5 budget, 6 void
/// known, 7 centrebudget. Host text `PHASE <p> <how>[ check <c>][ key <image>/<build>/<kind> stored <u>][ att <n> settle <n>[ noready]
/// [ budget] void <p|-> ms <ms> trim <a>/<b> steps <n>[ centrebudget]]` or `PHASE none` before the first one.
pub fn phase<'a>(p: Option<&'a Phase<'a>>) -> impl ReplyText + 'a {
    rec("PHASE", move |r| {
        let Some(p) = p else {
            r.w(0);
            return;
        };
        let t = p.trace.as_ref().map(|(t, _)| t);
        let fl = |b: Option<bool>, n: u32| u32::from(b.unwrap_or(false)) << n;
        r.ws(&words![
            1 | u32::from(p.check.is_some()) << 1
                | u32::from(p.key.is_some()) << 2
                | u32::from(t.is_some()) << 3
                | fl(t.map(|t| t.no_ready), 4)
                | fl(t.map(|t| t.budget_out), 5)
                | fl(t.map(|t| t.void_phase.is_some()), 6)
                | fl(t.map(|t| t.centre_budget_out), 7),
            p.phase,
        ]);
        r.tok(p.how);
        if let Some(c) = p.check {
            r.tok(c);
        }
        if let Some((k, used)) = p.key {
            r.tok(used);
            r.ws(&words![k[0], k[1], k[2]]);
        }
        if let Some((t, ms)) = &p.trace {
            r.ws(&words![
                t.attempts,
                t.settle_records,
                t.void_phase.unwrap_or(0),
                *ms,
                t.trim_milli[0],
                t.trim_milli[1],
                t.centre_steps,
            ]);
        }
    })
}

/// `%PHERR` or `%PHERR <id> <rev>` (host text `PHASE ERR calibration record` (`id` None) or `PHASE ERR image id <hex4>
/// map_rev <n>`): a `PHASE SCAN` restart refused.
pub fn phase_err(not_clean: Option<(u16, u16)>) -> impl ReplyText {
    move |out: &mut Line| match not_clean {
        None => put_words(out, "PHERR", &[]),
        Some((id, rev)) => put_words(out, "PHERR", &words![id, rev]),
    }
}

/// `%PLOG <page> <count> <first> [<phase | glitch << 8> <a | b << 16> <ms>] ...` (raw record; host text
/// `PLOG <page> n <records> from <first>: <phase>[g]:<a>/<b>@<ms> ...`, 12 records per page).
pub fn plog<'a>(
    page: u8,
    count: u32,
    first: u32,
    entries: impl Iterator<Item = (LogRecord, u32)> + 'a,
) -> impl ReplyText + 'a {
    rec("PLOG", move |r| {
        r.ws(&words![page, count, first]);
        for (e, ms) in entries {
            r.ws(&[
                u32::from(e.phase) | u32::from(e.glitch) << 8,
                u32::from(e.negative[0]) | u32::from(e.negative[1]) << 16,
                ms,
            ]);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reply::text;

    /// The record fits a line (not cut).
    fn fits(r: impl ReplyText) {
        let mut l = Line::new();
        l.say(r);
        assert!(!l.is_cut() && l.as_bytes().len() <= crate::LINE_CAP, "{} B", l.as_bytes().len());
    }

    // The host text of each record below: the host decoder's selftest (same raw literals).
    #[test]
    fn scal_records() {
        assert_eq!(text(cleared(true)), "%SCALCLR 1\r\n");
        assert_eq!(text(cleared(false)), "%SCALCLR 0\r\n");
        let step = |r| Trace {
            range: r,
            point: Point::Hi,
            iter: [3, 2],
            mean_mc: [-120, i32::MIN],
            before: [5, -6],
            after: [7, -8],
        };
        let pos = Pos { range: 9, point: Point::Hi, iter: [2, 3] };
        assert_eq!(
            text(query(Some((42, pos)), "Cancel", true, None, (14, 30), [step(9)].iter())),
            "%SCAL 2a03 3020109 1e000e 6 Cancel 2030109 -78 -80000000 5 7 -6 -8\r\n"
        );
        let end = End {
            pos,
            fail_ch: Some(1),
            corr: [10, -11],
            m: [Some(Sample { mean_milli_code: -5, p2p: 3, base: -4, top: 6 }), None],
        };
        assert_eq!(
            text(query(None, "-", false, Some(&end), (30, 30), core::iter::empty())),
            "%SCAL 1001c 0 1e001e 1 - 3020109 a -b -5 6fc03\r\n"
        );
        assert_eq!(
            text(query(None, "-", false, None, (0, 30), core::iter::empty())),
            "%SCAL 0 0 1e0000 1 -\r\n"
        );
        // a note with a space and a recorded step (the host decoder's CASES)
        let fail = End {
            pos: Pos { range: 4, point: Point::Lo, iter: [1, 1] },
            fail_ch: Some(0),
            corr: [5, 4],
            m: [
                Some(Sample { mean_milli_code: -75273, p2p: 3, base: -2, top: 4 }),
                Some(Sample { mean_milli_code: -75068, p2p: 2, base: -3, top: 5 }),
            ],
        };
        let rec_step = Trace {
            range: 4,
            point: Point::Lo,
            iter: [0, 0],
            mean_mc: [-75273, -75068],
            before: [0, 0],
            after: [0, 0],
        };
        assert_eq!(
            text(query(None, "Fail sig", true, Some(&fail), (30, 30), [rec_step].iter())),
            "%SCAL 3e 0 1e001e 8 Fail sig 1010004 5 4 -12609 4fe03 -1253c 5fd02 4 -12609 -1253c 0 0 0 0\r\n"
        );
        // the trace holds 8 steps (scope_core::selfcal::TRACE_LEN): a run in flight with 8
        // converging steps fits LINE_CAP
        let real = |r| Trace {
            range: r,
            point: Point::Hi,
            iter: [3, 3],
            mean_mc: [-50, 50],
            before: [-10, 10],
            after: [-10, 10],
        };
        fits(query(
            Some((99, pos)),
            "Cancel",
            true,
            None,
            (20, 30),
            [6, 7, 8, 9, 10, 11, 12, 13].map(real).iter(),
        ));
        // 8 steps of 4-digit means / 3-digit corrections: the record fits
        let big = |r| Trace {
            range: r,
            point: Point::Hi,
            iter: [9, 9],
            mean_mc: [-1234, 1234],
            before: [-100, 100],
            after: [-100, 100],
        };
        fits(query(
            Some((99, pos)),
            "Cancel",
            true,
            None,
            (20, 30),
            [6, 7, 8, 9, 10, 11, 12, 13].map(big).iter(),
        ));
        // the end block of a failed run with the widest values
        let wm =
            Some(Sample { mean_milli_code: i32::MIN, p2p: u8::MAX, base: i8::MIN, top: i8::MIN });
        let we = End {
            pos: Pos { range: 13, point: Point::Hi, iter: [u8::MAX; 2] },
            fail_ch: Some(1),
            corr: [i16::MIN; 2],
            m: [wm, wm],
        };
        fits(query(None, "Cancel", true, Some(&we), (30, 30), core::iter::empty()));
    }

    #[test]
    fn scal_end_set_records() {
        let codes = [-1i16, 0, 5, 1000, -1000, 7, 8, 9, 10, 11];
        assert_eq!(
            text(end_codes(ChannelId::Ch1, Cell::Lo, &codes)),
            "%SCALC 0 0 -1 0 5 3e8 -3e8 7 8 9 a b\r\n"
        );
        assert_eq!(text(end_codes(ChannelId::Ch2, Cell::Hi, &[1, 2])), "%SCALC 1 1 1 2\r\n");
        assert_eq!(text(end_codes(ChannelId::Ch1, Cell::Bw, &[3, -1])), "%SCALC 0 2 3 -1\r\n");
        fits(end_codes(ChannelId::Ch2, Cell::Hi, &[i16::MIN; 16]));
        assert_eq!(
            text(set(SetOutcome::Applied {
                ch: ChannelId::Ch1,
                range: 7,
                end: Cell::Hi,
                code: -30,
                was: 4
            })),
            "%SCALSET 0 0 7 1 -1e 4\r\n"
        );
        assert_eq!(text(set(SetOutcome::Running)), "%SCALSET 1\r\n");
        use scope_core::selfcal::{Fail, HalfReading};
        assert_eq!(text(half(ChannelId::Ch1, 10, None)), "%SCALHALF 0 0 a\r\n");
        let h = HalfReading { centre_mc: 2370, gain: 16675, trim: -2 };
        assert_eq!(text(half(ChannelId::Ch2, 13, Some(Ok(h)))), "%SCALHALF 1 1 d 942 4123 -2\r\n");
        assert_eq!(text(half(ChannelId::Ch2, 9, Some(Err(Fail::Range)))), "%SCALHALF 2 1 9 3\r\n");
        assert_eq!(
            text(half(ChannelId::Ch2, 9, Some(Err(Fail::NoMaster)))),
            "%SCALHALF 2 1 9 5\r\n"
        );
        assert_eq!(text(half(ChannelId::Ch2, 9, Some(Err(Fail::NoAcq)))), "%SCALHALF 2 1 9 6\r\n");
        use scope_core::half_gain::{GainFail, HalfGain};
        assert_eq!(text(gain(ChannelId::Ch1, Gain::Run)), "%SCALGAIN 0 0\r\n");
        let h = HalfGain { gain: 16094, ratio_e5: 101_800, amp_mc: 66_000 };
        assert_eq!(
            text(gain(ChannelId::Ch1, Gain::Done { h, in_force: true, has_store: true })),
            "%SCALGAIN 1 0 3ede 18da8 101d0 1 1\r\n"
        );
        assert_eq!(
            text(gain(ChannelId::Ch2, Gain::Done { h, in_force: false, has_store: false })),
            "%SCALGAIN 1 1 3ede 18da8 101d0 0 0\r\n"
        );
        assert_eq!(
            text(gain(ChannelId::Ch2, Gain::Failed(GainFail::NotSine))),
            "%SCALGAIN 2 1 3\r\n"
        );
        assert_eq!(text(gain(ChannelId::Ch1, Gain::NoAcq)), "%SCALGAIN 2 0 6\r\n");
        assert_eq!(text(trim(ChannelId::Ch2, None)), "%SCALTRIM 0 1\r\n");
        assert_eq!(
            text(trim(ChannelId::Ch2, Some(Ok((-2, -3, true, true))))),
            "%SCALTRIM 1 1 -2 -3 1 1\r\n"
        );
        assert_eq!(
            text(trim(ChannelId::Ch1, Some(Ok((5, 1, false, false))))),
            "%SCALTRIM 1 0 5 1 0 0\r\n"
        );
        assert_eq!(text(trim(ChannelId::Ch2, Some(Err(Fail::Range)))), "%SCALTRIM 2 1 3\r\n");
        assert_eq!(text(sweep(ChannelId::Ch1, 10, None)), "%SCALSWEEP 0 0 a\r\n");
        assert_eq!(
            text(sweep(ChannelId::Ch2, 10, Some(Ok((28, 1234, -3000))))),
            "%SCALSWEEP 1 1 a 1c 4d2 -bb8\r\n"
        );
        assert_eq!(
            text(sweep(ChannelId::Ch1, 10, Some(Err((3, Fail::Signal))))),
            "%SCALSWEEP 2 0 a 3 1\r\n"
        );
        assert_eq!(text(set(SetOutcome::NoCal)), "%SCALSET 2\r\n");
        assert_eq!(text(set(SetOutcome::NoSuchCell { min: 4, max: 13 })), "%SCALSET 3 4 d\r\n");
        assert_eq!(text(set(SetOutcome::NoSpan { range: 5, end: Cell::Lo })), "%SCALSET 4 5 0\r\n");
        assert_eq!(
            text(set(SetOutcome::Code { range: 5, end: Cell::Lo, code: 999, limit: 500 })),
            "%SCALSET 5 5 0 3e7 1f4\r\n"
        );
        assert_eq!(
            text(set(SetOutcome::NotClean { id: 0x53c3, map_rev: 3 })),
            "%SCALSET 6 53c3 3\r\n"
        );
        fits(set(SetOutcome::Code {
            range: u8::MAX,
            end: Cell::Hi,
            code: i16::MIN,
            limit: i16::MIN,
        }));
    }

    #[test]
    fn fe_records() {
        let f = scope_core::fe::Fe {
            coupling_code: [1, 2],
            atten: [3, 4],
            gain_code: [5, 6],
            offset: [7, 8],
            gain: [9, 10],
            adc_ofs: [11, 12],
            clamp_hi: [13, 14],
            clamp_lo: [65535, 16],
            gnd_pos: [17, 18],
        };
        assert_eq!(text(fe(Some(&f))), "%FE 1 2 3 4 5 6 7 8 9 a b c d e ffff 10 11 12\r\n");
        assert_eq!(text(fe(None)), "%FE\r\n");
    }

    #[test]
    fn phase_records() {
        assert_eq!(text(phase(None)), "%PHASE 0\r\n");
        let mut p = Phase { phase: 17, how: "scan", check: None, key: None, trace: None };
        assert_eq!(text(phase(Some(&p))), "%PHASE 1 11 scan\r\n");
        p.check = Some("clean");
        p.key = Some(([0x00ab, 0x1234, 0x0007], "match"));
        p.trace = Some((
            PhaseTrace {
                attempts: 2,
                settle_records: 6,
                no_ready: true,
                budget_out: true,
                void_phase: Some(3),
                trim_milli: [-12, 15],
                centre_steps: 4,
                centre_budget_out: true,
            },
            480,
        ));
        assert_eq!(
            text(phase(Some(&p))),
            "%PHASE ff 11 scan clean match ab 1234 7 2 6 3 1e0 -c f 4\r\n"
        );
        p.trace = Some((
            PhaseTrace {
                attempts: 1,
                settle_records: 2,
                no_ready: false,
                budget_out: false,
                void_phase: None,
                trim_milli: [0, 0],
                centre_steps: 0,
                centre_budget_out: false,
            },
            9,
        ));
        assert_eq!(
            text(phase(Some(&p))),
            "%PHASE f 11 scan clean match ab 1234 7 1 2 0 9 0 0 0\r\n"
        );
        // one flag alone per case: two flag bits swapped show
        let alone = |no_ready, budget_out, void_phase, centre_budget_out| PhaseTrace {
            attempts: 1,
            settle_records: 2,
            no_ready,
            budget_out,
            void_phase,
            trim_milli: [0, 0],
            centre_steps: 0,
            centre_budget_out,
        };
        for (t, flags) in [
            (alone(true, false, None, false), "1f"),
            (alone(false, true, None, false), "2f"),
            (alone(false, false, Some(0), false), "4f"),
            (alone(false, false, None, true), "8f"),
        ] {
            p.trace = Some((t, 9));
            let want =
                ["%PHASE ", flags, " 11 scan clean match ab 1234 7 1 2 0 9 0 0 0\r\n"].concat();
            assert_eq!(text(phase(Some(&p))), want);
        }
        let w = Phase {
            phase: u8::MAX,
            how: "unsettled",
            check: Some("unproven"),
            key: Some(([u16::MAX; 3], "mismatch")),
            trace: Some((
                PhaseTrace {
                    attempts: u8::MAX,
                    settle_records: u32::MAX,
                    no_ready: true,
                    budget_out: true,
                    void_phase: Some(u8::MAX),
                    trim_milli: [i32::MIN; 2],
                    centre_steps: u8::MAX,
                    centre_budget_out: true,
                },
                u32::MAX,
            )),
        };
        fits(phase(Some(&w)));
        assert_eq!(text(phase_err(None)), "%PHERR\r\n");
        assert_eq!(text(phase_err(Some((0xab, 3)))), "%PHERR ab 3\r\n");
    }

    #[test]
    fn plog_records_and_worst_case() {
        let e = |g| (LogRecord { phase: 17, glitch: g, negative: [12, 1023] }, 4500);
        assert_eq!(
            text(plog(1, 40, 28, [e(false), e(true)].into_iter())),
            "%PLOG 1 28 1c 11 3ff000c 1194 111 3ff000c 1194\r\n"
        );
        assert_eq!(text(plog(0, 0, 0, core::iter::empty())), "%PLOG 0 0 0\r\n");
        let w = || (LogRecord { phase: u8::MAX, glitch: true, negative: [1024; 2] }, 99_999_999);
        fits(plog(21, u32::MAX, u32::MAX, (0..12).map(|_| w())));
    }
}
