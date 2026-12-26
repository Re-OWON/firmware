//! Host tests of fpgamap: register-write stimulus lists for the FPGA simulation (`v3stim_lists`).
use super::*;

/// Register-write stimulus for the FPGA simulation: the fw's own host write lists per scenario,
/// replayed by the chip testbench / cosim. One line per op: `W rr vvvv` (hex register write), `T n`
/// (CMD_TAKE, poll READY, read TAKE_LEN, TAKE_START and TAKE_REF, pop n words of RECORD_FIFO,
/// release), `P n` (`T n` of a take that is already written), `R rr` (one register read), `D us`
/// (simulated wait); the replay list format of fpga/verify/v3stim. The window rows of a take stand
/// before it, n = its WIN_WORDS. Checked in under fpga/verify/v3stim/v3/<name>.lst (interface v3,
/// the `start` write path); a stale list fails, `V3STIM_WRITE=1` rewrites them. The lists directly
/// in fpga/verify/v3stim/ are of the older register layout and frozen (no generator left: start()
/// writes interface v3 only). The lists follow the calibration record `table`; the checked-in ones
/// follow the record of the authors' instrument.
#[expect(
    clippy::type_complexity,
    reason = "the tuple / closure type is the shape of one table row or callback, read once at \
        this place; an alias used once only adds an indirection"
)]
fn v3stim_scenarios(table: &[u8]) -> Vec<(&'static str, Vec<String>)> {
    use crate::start::start;
    use scope_core::setup::{SegLp, Setup};
    use scope_core::window::Window;
    use scope_core::{
        acq::{AcqRegs, Depth, ReadWrite, tb_ns},
        fe::Channel,
        gen::Gen,
        record_view::RecordView,
        setup::display_window,
    };
    use std::slice::from_ref;
    let cal = scope_core::fe::Cal::parse(table).unwrap();
    // the writes of `b` as lines
    let lines = |b: &Rec| -> Vec<String> {
        b.writes().iter().map(|(r, x)| format!("W {r:02x} {x:04x}")).collect()
    };
    // the FIFO words of the window `win` of a record of `s`; its rows; its rows and the take
    let words = |s: &Setup, win: &Window| win.words(s.place(&crate::tests::started(s)).fmt);
    let rows = |s: &Setup, win: &Window| -> Vec<String> {
        let mut b = Rec::default();
        window::write(&mut b, win, s.place(&crate::tests::started(s)));
        lines(&b)
    };
    let take = |s: &Setup, win: &Window| -> Vec<String> {
        let mut v = rows(s, win);
        v.push(format!("T {}", words(s, win)));
        v
    };
    let ops = |setup: &Setup, takes: &[Window]| -> Vec<String> {
        let mut b = Rec::default();
        start(&mut b, &cal, setup);
        let mut v = lines(&b);
        v.extend(takes.iter().flat_map(|win| take(setup, win)));
        v
    };
    let disp = |s: &Setup| scope_core::window::take_window(&Window::at(&s.acq(), s.h_pos_ps));
    let base = Setup::default();
    let single = Setup { tb: 3, ch: [base.ch[0], Channel { on: false, ..base.ch[1] }], ..base };
    let zip = Setup { tb: 20, ..base };
    let deep = Setup { depth: Depth::S16K, ..base };
    let hpos = Setup { h_pos_ps: i64::MAX / 4, ..base };
    // peak: the fw's own PEAK start (Setup peak, AcqDerived::peak_active at 500 us/div 4K), no
    // re-written acq group
    let peak = Setup { mode: scope_core::setup::AcqMode::Peak, ..base };
    assert!(peak.acq().derive().peak_active());
    let rec_w = scope_core::take::record_window(1000);
    let rec_full = scope_core::take::record_window(4000);
    // system row (register 0x10): APPLY writes (acq group, sample reload x 2) without
    // an ARM: the running records keep the old settings (take 2 = old rate); the next CMD_ARM
    // applies them (take 3 = new rate).
    let b_regs = base.acq().derive().regs;
    let mut k2_w = Rec::default();
    AcqRegs { sample_div: b_regs.sample_div.max(1) * 2, ..b_regs }.write(&mut k2_w);
    let mut k2 = ops(&base, &[rec_w]);
    k2.extend(k2_w.writes().iter().map(|(r, x)| format!("W {r:02x} {x:04x}")));
    k2.extend(take(&base, &rec_w));
    k2.push(format!("W {:02x} 0000", crate::regs::addr::CMD_ARM));
    k2.extend(take(&base, &rec_w));
    // system row roll (roll review; truth ROLL): AUTO at 50 ms/div = ROLL 1 from start(). Two takes
    // while the roll record fills (take_len grows); stop() with a STATUS read right after its RUN 0
    // write (STOPPED at once); two held takes (equal take_len and data); resume() (stop release: a
    // new roll record, take_len small again); ROLL 0 written without an arm or run edge (the FPGA
    // facade holds it back, the running roll record goes on).
    let roll = Setup { tb: scope_core::acq::ROLL_FROM_TB, ..base };
    assert!(roll.roll());
    let roll_take = take(&roll, &Window::roll(&roll.acq()));
    let gap = "D 3000".to_string(); // us: >= 15 elements at 50 ms/div (200 us per element)
    // the take after a record start (start(), resume()) waits 10 ms = 50 elements
    let start_gap = "D 10000".to_string();
    let w = |v: &mut Vec<String>, rec: &Rec, read_after_run: bool| {
        for &(r, x) in rec.writes().iter() {
            v.push(format!("W {r:02x} {x:04x}"));
            if read_after_run && r == crate::regs::addr::RUN {
                v.push(format!("R {:02x}", crate::regs::addr::STATUS));
            }
        }
    };
    let mut rl = ops(&roll, &[]);
    rl.extend([&roll_take[..], from_ref(&start_gap), &roll_take].concat());
    let mut stop_w = Rec::default();
    crate::start::stop(&mut stop_w, &roll);
    w(&mut rl, &stop_w, true);
    rl.extend([&roll_take[..], from_ref(&gap), &roll_take].concat());
    let mut resume_w = Rec::default();
    crate::start::resume(&mut resume_w);
    w(&mut rl, &resume_w, false);
    rl.extend([&roll_take[..], from_ref(&start_gap), &roll_take].concat());
    rl.extend([format!("W {:02x} 0000", crate::regs::addr::ROLL), gap.clone()]);
    rl.extend_from_slice(&roll_take);
    // deep-depth (judged by the DEEP row): K32 dual (one ring, the whole store), one display
    // take, then one raw record take of 2048 pops centred on element 16384 (a continuous ramp
    // across it, rate per the reload; the record centre = the trigger element)
    let k32 = Setup { depth: Depth::K32, ..base };
    let d32 =
        ops(&k32, &[disp(&k32), Window::new(scope_core::window::Mode::Pass, 16384 - 1024, 2048)]);
    // PRE 16384 + the trigger element + POST 16383 = 32768 elements, RING_LOG2 0; the raw window
    // from trigger - 1024
    for want in ["W 16 4000", "W 18 3fff", "W 1b 0000", "W 50 fc00", "T 2048"] {
        assert!(d32.iter().any(|l| l == want), "K32 list: {want}");
    }
    // deep-depth (judged by the DEEP row): K64 = CH1 only at 1 ms/div = 5 MSa/s packed SINGLE
    // (reload 24) over the whole store; one display take, then one raw record take of 2048 samples
    // centred on sample 32768 (element 16384) = the record centre = the trigger element; two
    // samples in a FIFO word
    let k64 = Setup { depth: Depth::K64, tb: 16, ..single };
    let d64 =
        ops(&k64, &[disp(&k64), Window::new(scope_core::window::Mode::Pass, 32768 - 1024, 2048)]);
    for want in
        ["W 16 4000", "W 18 3fff", "W 1b 0000", "W 22 0001", "W 20 0018", "W 50 fc00", "T 1024"]
    {
        assert!(d64.iter().any(|l| l == want), "K64 list: {want}");
    }
    //  (truth TRIGPOS + CENTRE): falling trigger on the default ramp (sh 11, no '# ramp' header:
    //  the
    // sawtooth wrap = a one-sample drop every 2^19 core clocks), Normal sweep; take 0 = the display
    // take (INTERP: its interp_source PASS take), take 1 = a PASS window of 1000 samples from
    // trig_sample - 500. Header lines (replay ignores them): '# centre mode M ratio R win_len N tb
    // T' (the display window; INTERP: the interpolated window, ratio = outputs per sample). The tb
    // per list = the slowest one whose window has the list's (Fmt, Mode) and whose ramp period
    // exceeds twice the longest take (one wrap per take = the trigger); centre_hpos also needs
    // h_pos = +2 div unclamped. centre_hpos_min / centre_hpos_max: K4 DUAL at tb 13 (zip 10) with
    // h_pos at the end of `Window::h_range_ps` where POST is the minimum / maximum (the recorder's
    // two extreme splits); take 1 = the PASS window of 1000 samples clamped into the record (the
    // trigger lies at the record's edge), extra headers '# hpos ...', '# centre target C|none'.
    use scope_core::acq::{Acq, Slope, TIMEBASES};
    use scope_core::window::{Fmt, Mode};
    let falling = Setup { slope: Slope::Falling, sweep: Sweep::Normal, ..base };
    let falling_ch1 = Setup { ch: [base.ch[0], Channel { on: false, ..base.ch[1] }], ..falling };
    // samples per ramp period: 2^19 core clocks at 125 MHz x the sample rate
    let ramp_period = |a: &Acq| (1u64 << 19) as f64 * a.derive().rate_milli_sps() as f64 / 125e9;
    let kind = |m: Mode| match m {
        Mode::Pass => "pass",
        Mode::Zip(_) => "zip",
        Mode::Interp(_) => "interp",
    };
    // `fixed`: that tb instead of the search (centre_peak_zip, the ramp wraps ~1.4 times per
    // display
    // take there; the first wrap in it is the trigger one, the PASS take of 1000 samples holds one
    // wrap)
    #[derive(Clone, Copy, PartialEq)]
    enum Hp {
        Centre,
        Div2,
        PostMin,
        PostMax,
    }
    let centre = |name: &'static str,
                  s: Setup,
                  fmt: Fmt,
                  mode: &str,
                  hp: Hp,
                  fixed: Option<u8>|
     -> (&'static str, Vec<String>) {
        let hpos = hp == Hp::Div2;
        let with_tb = |tb: u8| {
            let mut s = Setup { tb, ..s };
            match hp {
                Hp::Centre => {}
                // +2 div: trigger right of centre
                Hp::Div2 => s.h_pos_ps = 2 * tb_ns(s.acq().tb_index()) as i64 * 1000,
                Hp::PostMin | Hp::PostMax => {
                    // the h_range end whose record has the smallest / largest POST (the other end =
                    // the opposite)
                    let (lo, hi) = Window::h_range_ps(&s.acq());
                    let post = |h: i64| Setup { h_pos_ps: h, ..s }.acq().derive().regs.post;
                    let (at_min, at_max) = if post(lo) < post(hi) { (lo, hi) } else { (hi, lo) };
                    s.h_pos_ps = if hp == Hp::PostMin { at_min } else { at_max };
                }
            }
            s
        };
        let fits = |s: &Setup| {
            let a = s.acq();
            let w = Window::at(&a, s.h_pos_ps);
            let shift = f64::from(Window::of(&a).first() - w.first());
            let sps = a.derive().rate_milli_sps() as f64;
            Fmt::of(&a) == fmt
                && kind(w.mode) == mode
                && ramp_period(&a) > 2.0 * f64::from(w.span().max(1000))
                && (!hpos || (shift - s.h_pos_ps as f64 * sps / 1e15).abs() <= 1.0)
        };
        let s = match fixed {
            Some(tb) => {
                let s = with_tb(tb);
                let a = s.acq();
                assert!(
                    Fmt::of(&a) == fmt && kind(Window::at(&a, s.h_pos_ps).mode) == mode,
                    "{name}: tb {tb} not {fmt:?} {mode}"
                );
                assert!(ramp_period(&a) > 1000.0, "{name}: one wrap per PASS take");
                s
            }
            None => (0..TIMEBASES as u8).rev().map(with_tb).find(fits).unwrap_or_else(|| {
                panic!("{name}: no tb with {fmt:?} {mode} and one ramp wrap per take")
            }),
        };
        let a = s.acq();
        let w = Window::at(&a, s.h_pos_ps);
        assert!(
            !s.roll() && w == display_window(&s, &RecordView::RUNNING),
            "{name}: the fw display window"
        );
        let t = a.derive().trig_sample;
        let ratio = w.interp_source().map_or(w.ratios().0, |(_, i)| i);
        let depth = a.depth.samples() as i32;
        // the PASS take inside the record (the trigger at its edge)
        let start1 = (t - 500).clamp(0, depth - 1000);
        let mut v = vec![format!(
            "# centre mode {} ratio {ratio} win_len {} tb {}",
            kind(w.mode),
            w.win_len,
            s.tb
        )];
        if matches!(hp, Hp::PostMin | Hp::PostMax) {
            let r = a.derive().regs;
            assert!(
                Fmt::of(&a) == Fmt::Dual
                    && ratio == 10
                    && kind(w.mode) == "zip"
                    && start1 + 1000 <= depth,
                "{name}"
            );
            assert!(
                u32::from(r.pre) + 1 + u32::from(r.post) == a.depth.samples(),
                "{name}: PRE, the trigger element and POST are the record"
            );
            assert!(start1 <= t && t < start1 + 1000, "{name}: trigger in the PASS take");
            v.push(format!(
                "# hpos h_pos_ps {} post {} pre {} split {}",
                s.h_pos_ps, r.post, r.pre, a.split
            ));
            // the trigger marker column of the display take (Window::at): none where the trigger
            // precedes the first shown
            // point (no wrap to see in take 0)
            let rel = t - w.first();
            let target = if rel >= 1 && rel < w.span() as i32 {
                format!("{:.2}", f64::from(rel) * 300.0 / f64::from(w.span()))
            } else {
                "none".into()
            };
            v.push(format!("# centre target {target}"));
        }
        v.extend(ops(
            &s,
            &[scope_core::window::take_window(&w), Window::new(Mode::Pass, start1, 1000)],
        ));
        (name, v)
    };
    let k4 = |s: Setup| Setup { depth: Depth::K4, ..s };
    // (truth LANE): SINGLE at 250 MSa/s (K4, CH1 falling, Normal), the same edge once on pair
    // sample 0 and once on pair sample 1. Stimulus (v3stim_lists header, cosim_top.v ramp): sh 0 =
    // one ramp code per core clock; lane_single_s0 bofs 0: a = b = code k, merged stream x[n] = n /
    // 2 (wrap 255 -> 0 on slot 0 = group a); lane_single_s1 bofs 1: b = k + 1, x[n] = (n + 1) / 2 =
    // the s0 stream one sample earlier (wrap on slot 1 = group b; trigger stage 1: SINGLE slot0 =
    // group a, slot1 = group b, hysteresis over slot 0 then slot 1). Same writes in both lists: 2
    // PASS takes of 1000 samples (500 words) from trig_sample - 500. The window counts from the
    // trigger sample, whichever of the two it is: the trigger is sample 500 of the take in both
    // lists.
    let lane_single = |name: &'static str| -> (&'static str, Vec<String>) {
        let s = (0..TIMEBASES as u8)
            .map(|tb| Setup { tb, ..k4(falling_ch1) })
            .find(|s| {
                let a = s.acq();
                Fmt::of(&a) == Fmt::Single && a.derive().rate_milli_sps() == 250_000_000_000
            })
            .expect("a SINGLE 250 MSa/s K4 time base");
        let a = s.acq();
        let t = a.derive().trig_sample;
        let start1 = t - 500;
        assert!(
            start1 >= 0 && start1 + 1000 <= a.depth.samples() as i32,
            "{name}: PASS take in the record"
        );
        let pass = Window::new(Mode::Pass, start1, 1000);
        let mut v = vec![format!("# tb {}", s.tb)];
        v.extend(ops(&s, &[pass, pass]));
        (name, v)
    };
    //  (truth SEGCOUNT / SEGPOS / SEGTIME / SEGREWIN): a segmented record on the real
    // recorder + readout pair. The PASS centre list of `s` with the Segments choice `choice`
    // (start() writes SEQUENCE 1, RING_LOG2 = choice and SEG_SEL = the newest segment,
    // start::start): take 0 / 1 = run-mode takes during the fill (the newest finished segment;
    // CENTRE / TRIGPOS), then a wait for the whole sequence (every segment = one triggered record
    // of the default ramp, ceil((depth + 64) / ramp period) + 1 periods each at most), the
    // SEG_COUNT read, and per segment of `sels` its SEG_TIME rows (0x54-0x56) and a hold take of
    // the same PASS window (the SEG_SEL write of start::select_segment; the take's CMD_TAKE drops
    // the previous claim as its release). `rewin`: then a raw claim of the last segment (CMD_TAKE,
    // READY in STATUS), one re-window (window::rewindow, 0x5B) inside it to the 32 samples from
    // trig_sample - 100, popped by RECORD_FIFO row reads, STATUS read after it, released
    // (window::release). Headers: '# seg segments N sels k..', '# seg rewindow off O len L' (O =
    // offset in the last hold take).
    // default ramp (sh 11): 2^19 core clocks of 8 ns
    const RAMP_PERIOD_US: f64 = (1u64 << 19) as f64 / 125.0;
    let seg = |name: &'static str,
               s: Setup,
               fmt: Fmt,
               choice: u8,
               sels: &[u8],
               rewin: bool|
     -> (&'static str, Vec<String>) {
        let s = Setup { seg_lp: SegLp::of_segments(choice), ..s };
        let (_, mut v) = centre(name, s, fmt, "pass", Hp::Centre, None);
        let tb: u8 = v[0].rsplit(' ').next().unwrap().parse().unwrap(); // '# centre mode .. tb T'
        let s = Setup { tb, ..s };
        let a = s.acq();
        let segments = a.derive().segments();
        assert_eq!(segments, 1 << choice, "{name}: segments of choice {choice}");
        assert!(
            sels.iter().all(|&k| u32::from(k) < segments) && u32::from(sels[0]) == segments - 1,
            "{name}: sels {sels:?}"
        );
        let has = |v: &[String], l: String| v.contains(&l);
        assert!(
            has(&v[..], format!("W {RING_LOG2:02x} {choice:04x}"))
                && has(&v[..], format!("W {SEQUENCE:02x} 0001")),
            "{name}: a sequence of 2^choice rings"
        );
        assert!(
            has(&v[..], format!("W {:02x} {:04x}", crate::regs::addr::SEG_SEL, segments - 1)),
            "{name}: SEG_SEL newest"
        );
        let t = a.derive().trig_sample;
        let per_seg = (f64::from(a.depth.samples() + 64) / ramp_period(&a)).ceil() + 1.0;
        let wait_us = (f64::from(segments) * per_seg * RAMP_PERIOD_US).ceil() as u64;
        let sel_list: Vec<String> = sels.iter().map(|k| k.to_string()).collect();
        v.insert(1, format!("# seg segments {segments} sels {}", sel_list.join(" ")));
        v.push(format!("D {wait_us}"));
        v.push(format!("R {:02x}", crate::regs::addr::SEG_COUNT));
        for &k in sels {
            v.push(format!("W {:02x} {k:04x}", crate::regs::addr::SEG_SEL));
            for r in 0..3u8 {
                v.push(format!("R {:02x}", crate::regs::addr::SEG_TIME_LO + r));
            }
            v.extend(take(&s, &Window::new(Mode::Pass, t - 500, 1000)));
        }
        if rewin {
            v.insert(2, "# seg rewindow off 400 len 32".into());
            v.push(format!("W {CMD_TAKE:02x} 0001"));
            v.push("D 200".into());
            v.push(format!("R {:02x}", crate::regs::addr::STATUS));
            let part = Window::new(Mode::Pass, t - 100, 32);
            v.extend(rows(&s, &part));
            let mut rw = Rec::default();
            crate::window::rewindow(&mut rw, &mut test_claim(Scan));
            v.extend(lines(&rw));
            v.push("D 200".into());
            v.push(format!("R {:02x}", crate::regs::addr::STATUS));
            v.extend((0..words(&s, &part)).map(|_| format!("R {RECORD_FIFO:02x}")));
            let mut rl = Rec::default();
            crate::window::release(&mut rl, &mut test_claim(Scan));
            v.extend(rl.writes().iter().map(|(r, x)| format!("W {r:02x} {x:04x}")));
            assert_eq!(
                v.iter().filter(|l| l.starts_with("W 5b ")).count(),
                1,
                "{name}: one re-window"
            );
        }
        (name, v)
    };
    let seg_dual = seg("seg_dual", k4(falling), Fmt::Dual, 3, &[7, 0, 5], true);
    let seg_single = seg("seg_single", k4(falling_ch1), Fmt::Single, 2, &[3, 1, 0], false);
    // (truth TQPOS / TQHOLD): one list per non-edge trigger type with a non-zero holdoff, Normal
    // sweep, CH1 source, on a fast cosim ramp (header '# ramp sh N'; SINGLE runt: '# ramp binv 1' =
    // ADC b = ~ramp, so the SINGLE stream a, b, a, b holds a runt). Every type fires once per ramp
    // period at a fixed phase after the ramp wrap (`tq_window`); the K4 record is segmented (4
    // segments) so the SEG_TIME rows give the spacing of consecutive triggers: holdoff H < spacing
    // <= H + one ramp period (the trigger spec, holdoff; H above the segment
    // re-arm, so the holdoff is the binding gap). List: start() (segments 2 = 4), a PASS window
    // over the whole record, one run take (the newest finished segment), the sequence wait,
    // SEG_COUNT, then per segment k of 3, 0, 1, 2: SEG_SEL k, its SEG_TIME rows, a hold take. No
    // headers.
    use scope_core::acq::{TrigKind, TrigQual};
    // The trigger spec: clocks after the ramp wrap (raw -128) where the type's event lies, for a
    // rising sawtooth of 2^sh clocks per code (first clock at code x: (x + 128) << sh); None = the
    // type does not fire on this stimulus. `binv`: SINGLE stream (a, -1 - a) (cosim ADC b = ~ramp).
    let tq_window = |r: &scope_core::acq::TrigRegs, sh: u32, binv: bool| -> Option<(u32, u32)> {
        let (hi, lo) = (i32::from(r.hi as u8 as i8), i32::from(r.lo as u8 as i8));
        let c = |x: i32| ((x + 128) as u32) << sh;
        let (kind, shorter, falling) = (r.kind & 7, r.kind & 8 != 0, r.slope & 1 == 1);
        let cond = |elapsed: u32| if shorter { elapsed < r.time } else { elapsed > r.time };
        match (kind, falling, binv) {
            // pulse width, falling = a low pulse: from the wrap (state 1 -> 0 at <= lo) back to
            // idle at >= hi
            (1, true, false) => cond(c(hi)).then_some((c(hi), c(hi))),
            // timeout, rising: idle (low) from the wrap (edge to idle) until >= hi; fires once the
            // time has passed
            // (or at the first armed / holdoff-free clock after it, in the same idle stay)
            (2, false, false) => (r.time < c(hi)).then_some((r.time, c(hi) - 1)),
            // runt, rising, SINGLE (a, -1 - a): both samples mid while lo < a < -1 - lo; the
            // stretch ends at a = -1 - lo
            // (b = lo: back to idle) without reaching hi (-2 - lo < hi), depth: the peak -2 - lo >=
            // lo + 4 (RUNT_DEPTH)
            (3, false, true) => {
                (-2 - lo < hi && -2 - lo >= lo + 4).then_some((c(-1 - lo), c(-1 - lo)))
            }
            // slope, rising: from the last idle sample (code lo + 1 = first above lo) to the first
            // active one (>= hi)
            (4, false, false) => cond(c(hi) - c(lo + 1)).then_some((c(hi), c(hi))),
            // window, falling: the inside set = the first sample in [lo + 4, hi - 4] on the rising
            // ramp
            (5, true, false) => (hi - lo >= 8).then_some((c(lo + 4), c(lo + 4))),
            _ => panic!(
                "no trigger rule (docs/33-trigger.md) derived for type {kind} falling {falling} \
                 binv {binv}"
            ),
        }
    };
    let tq = |name: &'static str, s: Setup, sh: u32, binv: bool| -> (&'static str, Vec<String>) {
        use fpga_model::trigger::{TrigModel, TrigRows, TrigSettings};
        let seg_lp = SegLp::of_segments(2);
        let s = Setup { sweep: Sweep::Normal, depth: Depth::K4, seg_lp, ..s };
        let a = s.acq();
        let r = s.trig().regs();
        let ar = a.derive().regs;
        let single = ar.interleave;
        assert_eq!(single, binv, "{name}: binv = the SINGLE runt list");
        let segments = a.derive().segments();
        assert_eq!(segments, 4, "{name}");
        let period = 256u32 << sh; // ramp period in clocks
        let (w0, w1) = tq_window(&r, sh, binv)
            .unwrap_or_else(|| panic!("{name}: does not fire by docs/33-trigger.md §2.1"));
        // the fpga trigger model on the same rows and stimulus agrees (holdoff 0: one event per
        // period; then the holdoff)
        let ramp = |t: u32| (((t >> sh) & 0xFF) as i32 - 128) as i8;
        let set = |h: u32| {
            let rows = TrigRows {
                type_word: r.kind,
                time: r.time,
                holdoff: h,
                source: r.source,
                slope: r.slope,
                hi: [r.hi, r.hi],
                lo: [r.lo, r.lo],
            };
            TrigSettings::from_rows(rows, single)
        };
        let run = |h: u32, n: u32| {
            let (mut m, st) = (TrigModel::new(), set(h));
            let (mut ev, mut rearm) = (vec![], 0u32);
            // one event per arm rise: arm drops for 4 clocks after each event (the recorder's
            // re-arm)
            for t in 0..n {
                let x = ramp(t);
                if let Some(e) =
                    m.clock(&st, x, if binv { !x } else { x }, t >= 16 && t >= rearm, false, t == 0)
                {
                    assert!(!e.forced, "{name}");
                    ev.push(e.idx);
                    rearm = t + 4;
                }
            }
            ev
        };
        assert!(4 * period < 1 << 17, "{name}: beat idx unwrapped");
        let ev = run(0, 4 * period);
        assert!(
            ev.len() >= 3 && ev[1..].iter().all(|&i| (w0..=w1).contains(&(i % period))),
            "{name}: model {ev:?} vs {w0}..{w1}"
        );
        // spc = samples per clock (DUAL: one per reload interval; SINGLE: two)
        let spc = f64::from(1 + u32::from(single)) / f64::from(ar.v3_sample_reload() + 1);
        let depth = a.depth.samples() as i32;
        let t = a.derive().trig_sample;
        assert!(
            (f64::from(w1) * spc) as i32 + 8 < t,
            "{name}: the wrap before the trigger lies in the record"
        );
        let per_seg = (f64::from(depth + 64) / (f64::from(period) * spc)).ceil() as u32 + 1;
        assert!(
            r.holdoff > per_seg * period,
            "{name}: holdoff {} above the segment re-arm {} periods",
            r.holdoff,
            per_seg
        );
        let hev = run(r.holdoff, 4 * r.holdoff.max(4 * period));
        assert!(hev.len() >= 3, "{name}: holdoff model events {hev:?}");
        for p in hev.windows(2) {
            let d = (p[1] + (1 << 17) - p[0]) % (1 << 17);
            assert!(
                d > r.holdoff && d <= r.holdoff + period,
                "{name}: holdoff model spacing {d} {hev:?}"
            );
        }
        let sels = [3u8, 0, 1, 2];
        let whole = Window::new(Mode::Pass, 0, depth as u16);
        let mut v = Vec::<String>::new();
        v.extend(ops(&s, &[whole]));
        for (row, val) in [(0x35u8, r.hi), (0x36, r.lo), (0x32, r.slope), (0x3F, r.kind)] {
            assert!(
                v.iter().any(|l| *l == format!("W {row:02x} {val:04x}")),
                "{name}: truth.py reads row {row:#x}"
            );
        }
        let wait_clk = (per_seg + 1) * period + (segments - 1) * (r.holdoff + period);
        v.push(format!("D {}", (u64::from(wait_clk) * 8).div_ceil(1000) + 50));
        v.push(format!("R {:02x}", crate::regs::addr::SEG_COUNT));
        for k in sels {
            v.push(format!("W {:02x} {k:04x}", crate::regs::addr::SEG_SEL));
            for i in 0..3u8 {
                v.push(format!("R {:02x}", crate::regs::addr::SEG_TIME_LO + i));
            }
            v.extend(take(&s, &whole));
        }
        (name, v)
    };
    let fast = Setup { tb: 3, ..base };
    let q = |kind, shorter, time: u8, band, holdoff| TrigQual {
        kind,
        shorter,
        time,
        band,
        holdoff,
        ..TrigQual::EDGE
    };
    // time / holdoff indices (scope_core::acq::trig_time_ns): 6 = 2 us, 7 = 5 us; holdoff 11 = 50
    // us, 12 = 100 us, 13 = 200 us
    let tq_pulse = tq(
        "trig_pulse",
        Setup { slope: Slope::Falling, trig_qual: q(TrigKind::Pulse, false, 7, 0, 12), ..fast },
        3,
        false,
    );
    let tq_timeout = tq(
        "trig_timeout",
        Setup { trig_level_px: -40, trig_qual: q(TrigKind::Timeout, false, 6, 0, 13), ..fast },
        3,
        false,
    );
    let tq_runt =
        tq("trig_runt", Setup { trig_qual: q(TrigKind::Runt, false, 0, 0, 11), ..single }, 2, true);
    let tq_slope = tq(
        "trig_slope",
        Setup { trig_level_px: -20, trig_qual: q(TrigKind::Slope, true, 7, 2, 12), ..fast },
        3,
        false,
    );
    let tq_window_l = tq(
        "trig_window",
        Setup { slope: Slope::Falling, trig_qual: q(TrigKind::Window, false, 0, 1, 12), ..fast },
        3,
        false,
    );
    // process-cut (truth none_rows): the item-5 (a) NONE rows, each read or driven by the fpgamap
    // function the fw uses for it; the bus log of that function becomes the list ('w' = W, 'r' =
    // R). Lists 'row_*' (default ramp sh 11 unless a '# ramp' header says otherwise).
    let calls = |f: &mut dyn FnMut(&mut RegFile<(Answers, Otherwise)>)| -> Vec<String> {
        // events polls (events::EventCounts::poll) read the answer events::DEFINED (every defined
        // bit may be set), so the generated clear write covers each bit the FPGA
        // could have set: the next poll sees only events of the steps in between. A taken record is
        // the one of row_take_short: from ring element 0, its trigger element 16384, stopped 53 ms
        // = 26500 elements of 2 us after its start
        let answers = [
            (EVENTS, crate::events::DEFINED),
            (TAKE_LEN, 26500),
            (TAKE_START, 0),
            (TAKE_REF, regs::take_ref::TAKE_TRIGGERED | 16384),
        ];
        let mut b = RegFile::with((Answers::new(&answers), Otherwise(0)));
        f(&mut b);
        b.log()
            .iter()
            .map(
                |&(op, r, x)| {
                    if op == 'w' { format!("W {r:02x} {x:04x}") } else { format!("R {r:02x}") }
                },
            )
            .collect()
    };
    let poll = |b: &mut RegFile<(Answers, Otherwise)>| {
        crate::events::EventCounts::new().poll(b, &scope_core::readout::ReadOut::new());
    };
    // row_status_events: STATUS 0x0E [1] done_any / [2] trig_wait (window::ready reads the whole
    // word), events 0x0F
    // [0] record done (poll 1 after the take), [3] fifo underrun (poll 2 = none before, poll 3
    // after one pop past the
    // release)
    let mut se = ops(&base, &[disp(&base)]);
    se.extend(calls(&mut |b| {
        crate::window::ready(b, &test_claim(Scan));
        poll(b);
        poll(b);
        b.pop(crate::regs::RECORD_FIFO);
        poll(b);
    }));
    // row_trig_mean: trig_mean 0x3D/0x3E (Acquire::read_trig_means) after two mean periods (2^22
    // clocks = 33.6 ms each, trigger mean_bits) and trig_wait (Acquire::read_trig_state)
    let mut tm = ops(&base, &[]);
    tm.push("D 80000".into());
    tm.extend(calls(&mut |b| {
        let mut a = crate::acquire::Acquire::new();
        a.read_trig_means(b);
        a.read_trig_state(b);
    }));
    // row_cmd_force ('# ramp on 0': flat input, no edge): Normal at tb 3; STATUS before the force
    // (no record; trig_wait = 1 inside the power-up timeout, trigger trig_wait), the take run's
    // one take (window::take, scope-core take.rs: taken before the record it reads),
    // start::force (0x30), STATUS after (done_any), then the pops of that pending take
    // ('P'). A run-mode take answers only a record DONE after it (the record contract, NEXT: a take
    // after the forced record waits for a second trigger, none on a flat input)
    let normal = Setup { sweep: Sweep::Normal, ..single };
    let mut cf = ops(&normal, &[]);
    cf.push("D 2000".into());
    cf.extend(calls(&mut |b| {
        crate::window::ready(b, &test_claim(Scan));
        window::write(b, &disp(&normal), normal.place(&crate::tests::started(&normal)));
        crate::window::take(b, &mut test_claim(Scan));
        crate::start::force(b);
    }));
    cf.push("D 2000".into());
    cf.extend(calls(&mut |b| {
        crate::window::ready(b, &test_claim(Scan));
    }));
    cf.push(format!("P {}", words(&normal, &disp(&normal))));
    // row_ref_ptr: refwave::upload of slot 3 (span_ptr lane 6, 300 words: the port wraps to lane 3,
    // no overrun), events poll; then a span_ptr beyond the lane (lane 6 column 300, the register
    // map event [4] stream overrun) and a poll
    let rp = calls(&mut |b| {
        crate::refwave::upload(b, 0, 3, (0..300u16).map(|i| i << 8 | (255 - i % 256)));
        poll(b);
        b.set_ptr(crate::regs::SPAN_PTR, 6 << 9 | 300);
        poll(b);
    });
    // row_span3 (truth SPAN3EVENT; the LCD-pin checks of this list moved to the ui_* lists): one
    // word per lane at column 150 via span_ptr {lane [11:9], column [8:0]} + span_data {top,
    // bottom}, cmd_span_swap, wait for a frame start, an events read, span_ptr lane 7 (an absent
    // lane = stream overrun) and a second read
    let span3 = {
        use crate::regs::addr;
        let word = |top: i8, bottom: i8| u16::from(top as u8) << 8 | u16::from(bottom as u8);
        let mut v: Vec<String> = Vec::new();
        for (lane, top, bottom) in [(0u16, 60i8, 50i8), (1, 30, 10), (2, 40, 20)] {
            v.push(format!("W {:02x} {:04x}", addr::SPAN_PTR, lane << 9 | 150));
            v.push(format!("W {:02x} {:04x}", addr::SPAN_DATA, word(top, bottom)));
        }
        v.extend([
            format!("W {:02x} 0001", addr::CMD_SPAN_SWAP),
            "D 17000".into(),
            format!("R {:02x}", addr::EVENTS),
            format!("W {:02x} {:04x}", addr::SPAN_PTR, 7u16 << 9),
            "D 5".into(),
            format!("R {:02x}", addr::EVENTS),
        ]);
        v
    };
    // row_stats: stats_regs snap + read of both channels (fw measure path) on the DUAL ramp, from
    // the second counter window (302-369 ms) after the first edge levels (7 ticks = 235 ms from
    // power-up): the levels load in the middle of a rise of this ramp (code 0), which is not
    // counted, so the first window holds one event less
    let mut st = ops(&base, &[]);
    st.push("D 400000".into());
    st.extend(calls(&mut |b| {
        crate::stats_regs::snap_stats(b);
        crate::stats_regs::read_stats(b, 0);
        crate::stats_regs::read_stats(b, 1);
    }));
    // row_take_short (process-cut, truth TAKESHORT; the register map 0x14 stop_req, 0x5C
    // take_start, 0x5D take_ref): K32 DUAL deep record at tb 18 (500 kSa/s: pre / post 16384 /
    // 16383 elements = 32.8 ms each, the ramp sh 11 crosses the level once per 4.2 ms) stopped by
    // start::stop 53 ms after the start's arm, i.e. after its trigger (<= 32.8 + 4.2 ms) and about
    // half-way through its post part: the recorder ends it as DONE as far as written. The fw's held
    // screen read-out: window::take, start::screen_part (TAKE_REF 0x5D, TAKE_LEN 0x5A, TAKE_START
    // 0x5C) inside the claim, then the pops ('P'). Then start::resume and the next (complete)
    // record the same way: PRE + 1 + POST elements.
    let cut = Setup { depth: Depth::K32, tb: 18, ..base };
    assert!(cut.acq().derive().deep() && !cut.roll(), "a non-roll deep record");
    let held = RecordView { stopped: true, gen: 0, gain: [1024; 2], split: 0 };
    let mut ts = ops(&cut, &[]);
    ts.push("D 53000".into());
    let stop_ops = calls(&mut |b| crate::start::stop(b, &cut));
    assert_eq!(
        stop_ops[0],
        format!("W {:02x} 0001", crate::regs::addr::STOP_REQ),
        "deep: STOP_REQ 1 first (start::stop)"
    );
    ts.extend(stop_ops);
    ts.push("D 100".into());
    let cut_take = |b: &mut RegFile<(Answers, Otherwise)>| {
        window::write(b, &disp(&cut), cut.place(&crate::tests::started(&cut)));
        crate::window::take(b, &mut test_claim(Scan));
    };
    ts.extend(calls(&mut |b| cut_take(b)));
    ts.push("D 2000".into());
    ts.extend(calls(&mut |b| {
        assert!(
            crate::start::screen_part(
                b,
                &cut,
                &held,
                &mut cut.place(&crate::tests::started(&cut)),
                &mut test_claim(Scan)
            )
            .is_some(),
            "stopped after its trigger"
        );
    }));
    ts.push(format!("P {}", words(&cut, &disp(&cut))));
    ts.extend(calls(&mut |b| {
        crate::start::resume(b);
        cut_take(b);
    }));
    ts.push("D 100000".into());
    ts.extend(calls(&mut |b| {
        let (run, claim) = (RecordView::RUNNING, &mut test_claim(Scan));
        assert!(
            crate::start::screen_part(
                b,
                &cut,
                &run,
                &mut cut.place(&crate::tests::started(&cut)),
                claim
            )
            .is_some()
        );
    }));
    ts.push(format!("P {}", words(&cut, &disp(&cut))));
    let cut_reads: Vec<&String> = ts.iter().filter(|l| l.starts_with("R ")).collect();
    assert_eq!(
        cut_reads,
        ["R 5d", "R 5a", "R 5c", "R 5d", "R 5a", "R 5c"],
        "TAKE_REF, TAKE_LEN, TAKE_START per record"
    );
    // process-cut gen rows (truth gen_rows GENTABLE / GENBURST / GENMANUAL): the arbitrary-wave
    // file upload (gen::Upload start / sample / finish, the files::arb path) of an 8-level
    // staircase (level j = 1000 + 2000 j on table samples 1024 j .. 1024 j + 1023: each level step
    // is a clean jump, so the DAC plays exact plateaus; point 0 = the lowest level, distinct from
    // every other one and from the mid code), played at 125 MHz / 128 (phase step 2^33 exactly, 128
    // DAC clocks per cycle, 16 per level). 'S n gap_ns' = n DAC samples (replay probe1) every
    // gap_ns.
    let gcal = scope_core::gen::GenCal::parse(table).unwrap();
    let g = Gen {
        shape: scope_core::gen::Shape::File(1),
        f_uhz: 976_562_500_000,
        ampl_mv: 2000,
        ..Gen::default()
    };
    assert_eq!(scope_core::gen::phase_step(g.f_uhz), 1 << 33, "128 DAC clocks per cycle");
    let level = |i: usize| 1000 + 2000 * (i / 1024) as u16;
    let upload = || {
        let mut v = calls(&mut |b| {
            let mut u = crate::gen::Upload::new();
            u.start(b);
            for i in 0..scope_core::gen::TABLE_LEN {
                u.sample(b, i, level(i));
            }
            u.finish(b, &gcal, &g, true, &mut crate::gen::Applied::default());
        });
        v.push("D 2".into()); // us: the settings applied and the phase restarted
        v
    };
    // row_gen_table: plain playback (gen_mode power-up 0), 2.4 cycles at every DAC clock
    let mut gtab = upload();
    gtab.push("S 300 8".into());
    // row_gen_burst: gen::mod_hw Burst, count 3, period 5 us = 625 DAC clocks (> burst_min_clocks
    // 385): 3 cycles (384 clocks) from phase 0 then idle at the point-0 level, repeating every 625
    // clocks (the first about one period after the gen_mode write); sampled from 2 us after it for
    // 20.8 us = 3 complete bursts
    let mut m_auto = scope_core::gen_settings::GenMod::new();
    m_auto.set_mode(scope_core::gen_settings::ModMode::Burst);
    m_auto.set_count(3, g.f_uhz);
    m_auto.set_burst_period_us(5, g.f_uhz);
    assert_eq!(scope_core::gen_mod::burst_min_clocks(3, g.f_uhz), 385);
    let mut gb = upload();
    gb.extend(calls(&mut |b| {
        assert_eq!(
            crate::gen::mod_hw(b, Some(&g), &m_auto, &mut crate::gen::Applied::default()),
            scope_core::gen_mod::GEN_MODE_BURST
        );
    }));
    gb.push("D 2".into()); // us: the burst rows applied, the gate idle before the first sample
    gb.push("S 2600 8".into());
    // row_gen_manual: the same with the manual start (gen_mode [1]): no burst in 6.4 us (> one
    // period: no automatic
    // start), then two gen::mod_trigger burst commands (one burst each, nothing more within 8 us)
    m_auto.set_manual(true);
    let m_man = m_auto;
    let mut gm = upload();
    gm.extend(calls(&mut |b| {
        assert_eq!(crate::gen::mod_hw(b, Some(&g), &m_man, &mut crate::gen::Applied::default()), 3);
    }));
    gm.push("D 2".into());
    gm.push("S 800 8".into());
    gm.extend(calls(&mut |b| assert!(crate::gen::mod_trigger(b, &m_man))));
    gm.push("S 1000 8".into());
    gm.extend(calls(&mut |b| assert!(crate::gen::mod_trigger(b, &m_man))));
    gm.push("S 1000 8".into());
    // (truth ser_rows SERHIT / SERMISS): the serial trigger through the chip. The generator plays
    // an arbitrary-wave table (the files::arb upload path, gen::Upload as row_gen_*) holding UART
    // frames (8N1, 115200 baud = the fastest menu baud, LSB first, idle high) laid on a bit grid of
    // the trigger's bit period T: one table cycle = `bits` bit cells (P = bits x T DAC clocks, 8192
    // / bits table samples per cell). 'A loop' (replay, cosim_top.v adc_loop) feeds the DAC back to
    // both ADC inputs, so CH1 carries the frames. Trigger = Normal, CH1, serial type with the
    // decode menu's UART rows: ser_uart = the fw's own start() path (one-byte rows); ser_uart2 =
    // the two-byte rows (trigger_rows: N 20, UART pair, K 1) written in place of the one-byte rows
    // of the same start(). Hit lists: K4 DUAL, a PASS window over the whole record, one take (it
    // completes only on a trigger); the table holds near-miss frames before the matching one in
    // every cycle. Miss lists: the same setup on a table without the matching message: STATUS after
    // >= 3 table cycles (no record done), then the row_cmd_force sequence (take, force, STATUS,
    // pops) proves the record ran and shows the frames it saw. Headers: '# ser uart period T frame
    // F want b1 [b2]', '# ser stim m1 m2 ..' (messages of the table, bytes joined by '+').
    use scope_core::decode::menu::{self as dm, DecodeItem};
    use scope_core::serial_rows::{SerialValue, bit_period, serial_rows, trigger_rows};
    let uart = DecodeItem::Baud.put(dm::with_protocol(dm::DEFAULT, dm::Protocol::Uart), 7);
    assert_eq!(dm::baud(uart), 115_200);
    let t_bit = bit_period(115_200);
    // one 8N1 frame as bit levels (start 0, data LSB first, stop 1)
    let frame = |b: u8| (0..10).map(move |k| k == 9 || (k > 0 && b >> (k - 1) & 1 != 0));
    // table cycle of `bits` cells: idle `lead` cells, then each message (bytes `gap` idle cells
    // apart), `sep` idle cells
    // between messages, idle to the end
    let layout = |msgs: &[&[u8]], lead: usize, gap: usize, sep: usize, bits: usize| -> Vec<bool> {
        let mut v = vec![true; lead];
        for (j, m) in msgs.iter().enumerate() {
            for (i, &b) in m.iter().enumerate() {
                if i > 0 {
                    v.extend(std::iter::repeat_n(true, gap));
                }
                v.extend(frame(b));
            }
            if j + 1 < msgs.len() {
                v.extend(std::iter::repeat_n(true, sep));
            }
        }
        assert!(v.len() + 4 <= bits, "layout {} cells > {bits}", v.len());
        v.resize(bits, true);
        v
    };
    // table levels (14-bit table samples around the 8192 mid code, FPGA gen_stage)
    // and the generator setting: f = 125 MHz / (bits x T) (the table cycle), amplitude 2000 mV as
    // row_gen_*
    let (lo, hi) = (1000u16, 15383u16);
    let ser_gen = |bits: usize| Gen {
        shape: scope_core::gen::Shape::File(1),
        f_uhz: 125_000_000_000_000 / (bits as u64 * u64::from(t_bit)),
        ampl_mv: 2000,
        ..Gen::default()
    };
    let ser_upload = |cells: &[bool]| {
        let n = cells.len();
        let g = ser_gen(n);
        let mut v = calls(&mut |b| {
            let mut u = crate::gen::Upload::new();
            u.start(b);
            for i in 0..scope_core::gen::TABLE_LEN {
                u.sample(b, i, if cells[i * n / scope_core::gen::TABLE_LEN] { hi } else { lo });
            }
            u.finish(b, &gcal, &g, true, &mut crate::gen::Applied::default());
        });
        // the looped ADC codes of the two levels (two's complement (DAC code >> 6) - 128,
        // cosim_top.v adc_loop: the
        // offset-binary DAC code with its MSB inverted) straddle 0 by far
        let row = |r: u8| {
            v.iter().rev().find_map(|l| {
                l.strip_prefix(&format!("W {r:02x} ")).map(|x| u16::from_str_radix(x, 16).unwrap())
            })
        };
        // gain 0x88; digital offset 0x8F gen_offset (14-bit signed, power-up 0 when the upload does
        // not write it)
        let (gain, off) = (
            i64::from(row(crate::regs::addr::GEN_GAIN).unwrap()),
            (i64::from(row(0x8F).unwrap_or(0)) << 50) >> 50,
        );
        let adc = |w: u16| {
            (((((i64::from(w) - 8192) * gain) >> 16) + 8192 + off).clamp(0, 16383) >> 6) as i32
                - 128
        };
        assert!(
            adc(lo) < -40 && adc(hi) > 40,
            "looped ADC levels {} / {} (gain {gain}, offset {off})",
            adc(lo),
            adc(hi)
        );
        v.push("D 2".into()); // us: the settings applied, as row_gen_*
        v.push("A loop".into());
        v
    };
    let ser_setup = |tb: u8| {
        let v = SerialValue { id: 0xA7, ..Default::default() };
        serial_trigger(Setup { tb, depth: Depth::K4, ..base }, v, uart)
    };
    // tb: the fastest one with >= 4 samples per bit cell whose pre-trigger part holds more than one
    // table cycle (the
    // matching message and the near-miss ones before it lie in the take)
    let ser_tb = |bits: usize| -> u8 {
        (0..TIMEBASES as u8)
            .filter(|&tb| {
                let a = ser_setup(tb).acq();
                let spc = a.derive().rate_milli_sps() as f64 / 125e9;
                Fmt::of(&a) == Fmt::Dual
                    && spc * f64::from(t_bit) >= 4.0
                    && f64::from(a.derive().trig_sample)
                        > 1.1 * (bits as f64 * f64::from(t_bit)) * spc
            })
            .min_by_key(|&tb| std::cmp::Reverse(ser_setup(tb).acq().derive().rate_milli_sps()))
            .expect("a SER time base")
    };
    let ser = |name: &'static str,
               two: Option<u8>,
               msgs: &[&[u8]],
               hit: bool|
     -> (&'static str, Vec<String>) {
        let bits = if two.is_some() { 128 } else { 64 };
        let cells = if two.is_some() {
            layout(msgs, 12, 2, 12, bits)
        } else {
            layout(msgs, 12, 0, 6, bits)
        };
        let s = ser_setup(ser_tb(bits));
        let a = s.acq();
        let depth = a.depth.samples() as u16;
        let mut st = Rec::default();
        start(&mut st, &cal, &s);
        let mut w = st.writes();
        let v1 = serial_rows(uart, 0xA7);
        assert_eq!((v1.period, v1.rising, v1.source_ch2), (t_bit, false, false));
        let at = w
            .iter()
            .position(|x| x.0 == crate::regs::addr::SER_PATTERN_0)
            .expect("serial rows in start()");
        assert_eq!(
            (w[at + 8].0, w[at + 9].0),
            (crate::regs::addr::SER_CFG, crate::regs::addr::TRIG_TYPE)
        );
        if let Some(b2) = two {
            // the two-byte rows in place of the one-byte rows (the type word follows them in
            // TrigRegs::write)
            let r = trigger_rows(
                uart,
                SerialValue { id: 0xA7, ext: false, data: Some(b2), rw: ReadWrite::Either },
            );
            assert_eq!((r.samples(), r.period, r.rising, r.source_ch2), (20, t_bit, false, false));
            let mut rv = Rec::default();
            crate::acq::write_serial(&mut rv, &r);
            w.splice(at..at + 9, rv.writes());
        }
        let whole = Window::new(Mode::Pass, 0, depth);
        let want = match two {
            Some(b2) => format!("a7 {b2:02x}"),
            None => "a7".into(),
        };
        let stim: Vec<String> = msgs
            .iter()
            .map(|m| m.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join("+"))
            .collect();
        let mut v = vec![
            format!("# ser uart period {t_bit} frame 10 want {want}"),
            format!("# ser stim {}", stim.join(" ")),
        ];
        v.extend(ser_upload(&cells));
        v.extend(w.iter().map(|(r, x)| format!("W {r:02x} {x:04x}")));
        v.extend(rows(&s, &whole));
        let d = a.derive();
        let us = |samples: f64| (samples * 1e9 / d.rate_milli_sps() as f64).ceil() as u64 + 1;
        if hit {
            v.push(format!("T {}", words(&s, &whole)));
        } else {
            // pre-trigger fill + 3 table cycles; then the force and the post-trigger fill
            v.push(format!(
                "D {}",
                us(f64::from(d.trig_sample))
                    + (3 * bits as u64 * u64::from(t_bit) * 8).div_ceil(1000)
            ));
            v.extend(calls(&mut |b| {
                crate::window::ready(b, &test_claim(Scan));
                crate::window::take(b, &mut test_claim(Scan));
                crate::start::force(b);
            }));
            // the record ends depth - trig_sample samples after its trigger; margin 64 samples
            // (scales with the time base) for the elements still on their way to the store
            v.push(format!("D {}", us(f64::from(a.depth.samples() as i32 - d.trig_sample + 64))));
            v.extend(calls(&mut |b| {
                crate::window::ready(b, &test_claim(Scan));
            }));
            v.push(format!("P {}", words(&s, &whole)));
        }
        (name, v)
    };
    // near misses: a6 = bit 0 (the first data sample) off, 27 = bit 7 (the last data sample) off,
    // 26 = both;
    // ser_uart2 (pair a7 5a): a7 + 11 = byte 1 matches, byte 2 not; a6 + 5a = byte 2 matches, byte
    // 1 not; a7 + 5a = the
    // pair (hit); the miss list ends on a7 + 5b = byte 2 one bit off
    let ser_uart = ser("ser_uart", None, &[&[0xA6], &[0x27], &[0xA7]], true);
    let ser_uart_miss = ser("ser_uart_miss", None, &[&[0xA6], &[0x27], &[0x26]], false);
    let ser_uart2 =
        ser("ser_uart2", Some(0x5A), &[&[0xA7, 0x11], &[0xA6, 0x5A], &[0xA7, 0x5A]], true);
    let ser_uart2_miss =
        ser("ser_uart2_miss", Some(0x5A), &[&[0xA7, 0x11], &[0xA6, 0x5A], &[0xA7, 0x5B]], false);
    // Functions no other list switches on (the expected values: docs/32-frontend.md,
    // docs/33-trigger.md, docs/46-register-map.md rows
    // 0x23, 0x48, 0x87).
    // acq_hires / acq_lowpass (truth HIRES / LOWPASS): K4 DUAL raw record windows on '# ramp sh 0'
    // (one code per clock,
    // the sawtooth wraps every 256 clocks), so the mean of the last 2^k clocks and the two boxcars
    // differ from the plain
    // sample in every code. HiRes: an odd interval of 2^4 clocks or more (the elements walk over
    // all ramp phases).
    // Low-pass k 4: reload 0, falling edge = the smeared wrap: trigger and record both see the
    // filtered samples.
    let acq_list = |s: Setup, want: &str| -> Vec<String> {
        let t = s.acq().derive().trig_sample;
        let pass = Window::new(Mode::Pass, t - 500, 1000);
        let v = ops(&s, &[pass, pass]);
        assert!(
            v.iter().any(|l| l == want),
            "{want}: {:?}",
            v.iter().filter(|l| l.starts_with("W 23")).collect::<Vec<_>>()
        );
        v
    };
    let dual_tb = |s: Setup, fits: &dyn Fn(u32) -> bool| -> Setup {
        (0..TIMEBASES as u8)
            .map(|tb| Setup { tb, ..s })
            .find(|s| {
                let a = s.acq();
                Fmt::of(&a) == Fmt::Dual && !s.roll() && fits(a.derive().regs.sample_div)
            })
            .expect("a DUAL time base")
    };
    let hires = dual_tb(
        Setup { mode: scope_core::setup::AcqMode::HiRes, sweep: Sweep::Normal, ..k4(base) },
        &|i| i % 2 == 1 && (16..256).contains(&i),
    );
    let k_hires = hires.acq().derive().regs.sample_div.ilog2();
    let acq_hires = acq_list(hires, &format!("W 23 {:04x}", k_hires << 1));
    let mut lp = k4(falling);
    lp.seg_lp.set_lp(4);
    let acq_lowpass = acq_list(dual_tb(lp, &|i| i <= 1), "W 23 0080");
    // row_gen_noise (truth GENNOISE): plain playback of the staircase with noise level 6
    // (gen::mod_hw, mode Off): the
    // noise of +-255 codes stays inside half a level step
    let mut m_noise = scope_core::gen_settings::GenMod::new();
    m_noise.set_noise(6);
    let mut gn = upload();
    gn.extend(calls(&mut |b| {
        assert_eq!(
            crate::gen::mod_hw(b, Some(&g), &m_noise, &mut crate::gen::Applied::default()),
            6 << 2
        );
    }));
    gn.push("D 2".into());
    gn.push("S 2560 8".into());
    // ser_can / ser_i2c / ser_spi (truth SERBUS): the frames in the generator table, 'A loop'. One
    // looped DAC feeds both
    // ADC inputs, so I2C / SPI carry two lines on three levels: low = both lines 0, mid = the clock
    // line 1, top = both 1.
    // The clock line's two level rows are therefore written 80 codes below the data line's (the
    // firmware writes the same
    // level to both); every other row is the firmware's own start(). Data line = CH2, clock = CH1
    // (menu default).
    // Each table cycle holds two near misses (I2C: three, one differing in the R/W bit alone), then
    // the wanted message. Headers: '# ser bus B cell T want ..', T = clocks per table cell;
    // '# ser stim ..' = the messages of the table.
    #[derive(Clone, Copy, PartialEq)]
    enum L {
        Low,
        Mid,
        Top,
    }
    let bus = |name: &'static str,
               proto: &str,
               opts: dm::DecodeOptions,
               v: SerialValue,
               want: &str,
               stim: &str,
               cell: u32,
               cells: Vec<L>,
               cfg: u16|
     -> (&'static str, Vec<String>) {
        let n = cells.len();
        assert!(n.is_power_of_two() && n <= 256, "{name}: {n} cells");
        let two_lines = proto != "can";
        let level = if two_lines { 40 } else { 0 };
        let set = |tb: u8| {
            let s = serial_trigger(Setup { tb, ..k4(base) }, v, opts);
            Setup { trig_level_px: level - s.ch[usize::from(two_lines)].pos, ..s }
        };
        let s = (0..TIMEBASES as u8)
            .map(set)
            .filter(|s| {
                let a = s.acq();
                let spc = a.derive().rate_milli_sps() as f64 / 125e9;
                Fmt::of(&a) == Fmt::Dual
                    && spc * f64::from(cell) >= 4.0
                    && f64::from(a.derive().trig_sample) > 1.1 * f64::from(n as u32 * cell) * spc
            })
            .max_by_key(|s| s.acq().derive().rate_milli_sps())
            .unwrap_or_else(|| panic!("{name}: no time base"));
        let mut st = Rec::default();
        start(&mut st, &cal, &s);
        let mut w = st.writes();
        assert!(w.contains(&(crate::regs::addr::SER_CFG, cfg)), "{name}: ser_cfg");
        if two_lines {
            for (r, x) in w.iter_mut().filter(|(r, _)| [0x35, 0x36].contains(r)) {
                assert_eq!(*x, if *r == 0x35 { 40 } else { 28 }, "{name}: level row {r:#x}");
                *x = (*x as i16 - 80) as u16;
            }
        }
        let g = Gen { f_uhz: 125_000_000_000_000 / (n as u64 * u64::from(cell)), ..g };
        let mut v = vec![
            format!("# ser bus {proto} cell {cell} want {want}"),
            format!("# ser stim {stim}"),
        ];
        v.extend(calls(&mut |b| {
            let mut u = crate::gen::Upload::new();
            u.start(b);
            for i in 0..scope_core::gen::TABLE_LEN {
                u.sample(
                    b,
                    i,
                    match cells[i * n / scope_core::gen::TABLE_LEN] {
                        L::Low => lo,
                        L::Mid => 8192,
                        L::Top => hi,
                    },
                );
            }
            u.finish(b, &gcal, &g, true, &mut crate::gen::Applied::default());
        }));
        v.extend(["D 2".to_string(), "A loop".to_string()]);
        v.extend(w.iter().map(|(r, x)| format!("W {r:02x} {x:04x}")));
        v.extend(take(&s, &Window::new(Mode::Pass, 0, s.acq().depth.samples() as u16)));
        (name, v)
    };
    let bits = |x: u32, n: u32| (0..n).rev().map(move |k| x >> k & 1 != 0);
    // CAN 2.0A data frame, 1 byte, 1 Mbit/s, CAN_H levels (dominant 0 = top): the ID 41f and the
    // RTR .. DLC field each hold
    // a stuff bit
    let can_frame = |id: u32, byte: u32| -> Vec<L> {
        let mut f: Vec<bool> = vec![false];
        f.extend(bits(id, 11).chain(bits(1, 7)).chain(bits(byte, 8)));
        let crc = f.iter().fold(0u32, |c, &b| {
            (c << 1 ^ if (c >> 14 & 1 != 0) != b { 0x4599 } else { 0 }) & 0x7FFF
        });
        f.extend(bits(crc, 15));
        let (mut out, mut run) = (Vec::<bool>::new(), 0);
        for b in f {
            run = if out.last() == Some(&b) { run + 1 } else { 1 };
            out.push(b);
            if run == 5 {
                out.push(!b);
                run = 1;
            }
        }
        out.extend([true, false, true]); // CRC delimiter, ACK, ACK delimiter
        out.extend([true; 7]); // end of frame
        out.iter().map(|&b| if b { L::Low } else { L::Top }).collect()
    };
    let table = |msgs: Vec<Vec<L>>, idle: L, gap: usize, n: usize| -> Vec<L> {
        let mut v = Vec::new();
        for m in msgs {
            v.extend(vec![idle; gap]);
            v.extend(m);
        }
        assert!(v.len() + 4 <= n, "{} of {n} cells", v.len());
        v.resize(n, idle);
        v
    };
    let proto = |p| dm::with_protocol(dm::DEFAULT, p);
    let can = (0..8)
        .map(|k| DecodeItem::Baud.put(proto(dm::Protocol::Can), k))
        .find(|&o| dm::can_bit_rate(o) == 1_000_000)
        .expect("1 Mbit/s");
    let ser_can = bus(
        "ser_can",
        "can",
        can,
        SerialValue { id: 0x41F, data: Some(0x55), ..Default::default() },
        "41f 55",
        "41e+55 41f+54 41f+55",
        bit_period(1_000_000),
        table(
            vec![can_frame(0x41E, 0x55), can_frame(0x41F, 0x54), can_frame(0x41F, 0x55)],
            L::Low,
            10,
            256,
        ),
        0x201A,
    );
    // one bit = clock 0, then clock 1 with the data bit
    let bit = |b: bool| [L::Low, if b { L::Top } else { L::Mid }];
    // ACK bit after the address byte: 1 in the wanted message only (the trigger pattern ignores
    // that bit: mask feff, pattern bit 0), so a trigger that compares it misses the wanted message.
    let i2c_frame = |bytes: [u32; 2]| -> Vec<L> {
        let mut v = vec![L::Mid]; // START: data falls, the clock stays 1
        for (i, b) in bytes.into_iter().enumerate() {
            v.extend(bits(b, 8).chain([i == 0 && bytes == [0xA6, 0x5A]]).flat_map(bit));
        }
        v.extend([L::Low, L::Mid]); // STOP: the data line rises (to the idle top) with the clock 1
        v
    };
    let ser_i2c = bus(
        "ser_i2c",
        "i2c",
        proto(dm::Protocol::I2c),
        SerialValue { id: 0x53, ext: false, data: Some(0x5A), rw: ReadWrite::Write },
        "a6 5a",
        "a4+5a a6+5b a7+5a a6+5a",
        128,
        table(
            [[0xA4, 0x5A], [0xA6, 0x5B], [0xA7, 0x5A], [0xA6, 0x5A]].map(i2c_frame).into(),
            L::Top,
            12,
            256,
        ),
        0x0050,
    );
    let ser_spi = bus(
        "ser_spi",
        "spi",
        proto(dm::Protocol::Spi),
        SerialValue { id: 0xA7, ..Default::default() },
        "a7",
        "a6 27 a7",
        128,
        table(
            [0xA6, 0x27, 0xA7].map(|b| bits(b, 8).flat_map(bit).collect()).into(),
            L::Low,
            14,
            128,
        ),
        0x0087,
    );
    vec![
        ("acq_hires", acq_hires),
        ("acq_lowpass", acq_lowpass),
        ("row_gen_noise", gn),
        ser_can,
        ser_i2c,
        ser_spi,
        ("boot", ops(&base, &[disp(&base), disp(&base)])),
        ("single", ops(&single, &[disp(&single), disp(&single)])),
        ("zip", ops(&zip, &[disp(&zip), disp(&zip)])),
        ("peak", ops(&peak, &[disp(&peak), disp(&peak)])),
        ("deep", ops(&deep, &[disp(&deep), disp(&deep)])),
        ("hpos", ops(&hpos, &[disp(&hpos), disp(&hpos)])),
        ("record", ops(&base, &[rec_w, rec_w])),
        // stimulus-truth TRIG row for tb 3: same writes as single, replayed on a fast ramp (header
        // below)
        ("single_fast", ops(&single, &[disp(&single), disp(&single)])),
        // SINGLE lane time base (measure-live check): raw record window, fast ramp, ADC b = ramp +
        // 0x40 (header below)
        ("record_single", ops(&single, &[rec_w, rec_w])),
        // whole SINGLE record (depth 4000): record start and trigger region in one take
        // (record_single TRIG 41-element
        // take offset)
        ("record_single_full", ops(&single, &[rec_full, rec_full])),
        ("k2_noarm", k2),
        ("roll", rl),
        ("deep32", d32),
        ("deep64", d64),
        centre("centre_dual_zip", k4(falling), Fmt::Dual, "zip", Hp::Centre, None),
        centre("centre_dual_pass", k4(falling), Fmt::Dual, "pass", Hp::Centre, None),
        centre("centre_dual_interp", k4(falling), Fmt::Dual, "interp", Hp::Centre, None),
        centre("centre_single_zip", k4(falling_ch1), Fmt::Single, "zip", Hp::Centre, None),
        centre("centre_single_pass", k4(falling_ch1), Fmt::Single, "pass", Hp::Centre, None),
        centre("centre_single_interp", k4(falling_ch1), Fmt::Single, "interp", Hp::Centre, None),
        centre(
            "centre_k32_zip",
            Setup { depth: Depth::K32, ..falling },
            Fmt::Dual,
            "zip",
            Hp::Centre,
            None,
        ),
        centre(
            "centre_k64_zip",
            Setup { depth: Depth::K64, ..falling_ch1 },
            Fmt::Single,
            "zip",
            Hp::Centre,
            None,
        ),
        centre("centre_hpos", k4(falling), Fmt::Dual, "zip", Hp::Div2, None),
        // The recorder at the POST minimum / maximum (truth TRIGPOS, TAKELEN, CENTRE target header)
        centre("centre_hpos_min", k4(falling), Fmt::Dual, "zip", Hp::PostMin, Some(13)),
        centre("centre_hpos_max", k4(falling), Fmt::Dual, "zip", Hp::PostMax, Some(13)),
        //  (truth CENTRE / TRIGPOS, PEAK tolerance 2 samples): falling, Normal, K4, 500 us/div PEAK
        centre(
            "centre_peak_zip",
            Setup { mode: scope_core::setup::AcqMode::Peak, ..k4(falling) },
            Fmt::Peak,
            "zip",
            Hp::Centre,
            Some(15),
        ),
        //  (truth SEG rows): K4 DUAL 8 segments (hold takes of segments 7, 0, 5, re-window in
        //  segment 5) and
        // K4 SINGLE 4 segments (hold takes of 3, 1, 0)
        seg_dual,
        seg_single,
        // item-5 (truth TQPOS / TQHOLD): pulse width, timeout, runt, slope, window, each with a
        // holdoff
        tq_pulse,
        tq_timeout,
        tq_runt,
        tq_slope,
        tq_window_l,
        // process-cut (truth none_rows)
        ("row_status_events", se),
        ("row_trig_mean", tm),
        ("row_cmd_force", cf),
        ("row_ref_ptr", rp),
        ("row_span3", span3),
        ("row_stats", st),
        ("row_take_short", ts),
        ("row_gen_table", gtab),
        ("row_gen_burst", gb),
        ("row_gen_manual", gm),
        // (truth LANE): the same SINGLE edge on pair sample 0 / 1 (lane_single above)
        lane_single("lane_single_s0"),
        lane_single("lane_single_s1"),
        // (truth ser_rows SERHIT / SERMISS): UART frames from the generator, looped to the ADC
        ser_uart,
        ser_uart_miss,
        ser_uart2,
        ser_uart2_miss,
    ]
}

/// `s` with a normal-sweep serial trigger on value `v` of the bus `opts`.
fn serial_trigger(
    s: scope_core::setup::Setup,
    v: scope_core::acq::SerialValue,
    opts: scope_core::decode::menu::DecodeOptions,
) -> scope_core::setup::Setup {
    use scope_core::acq::{TrigKind, TrigQual};
    scope_core::setup::Setup {
        sweep: Sweep::Normal,
        trig_qual: TrigQual { kind: TrigKind::Serial, ..TrigQual::EDGE }.with_serial_value(v),
        trig_decode: scope_core::decode::menu::PackedOptions::new(opts),
        ..s
    }
}

/// The PEAK lists come from the fw's own start (Setup peak): PEAK row, reload 2 x 250 - 1, and
/// centre_peak_zip's display window starts half its 3000-sample span before the trigger (win_offset
/// -1500), the
/// PASS take 500 samples before it.
#[test]
fn v3stim_peak_lists() {
    let all = v3stim_scenarios(crate::test_record::TABLE);
    let list = |n: &str| {
        all.iter().find(|(name, _)| *name == n).unwrap_or_else(|| panic!("{n}")).1.clone()
    };
    let has = |v: &[String], l: &str| v.iter().any(|x| x == l);
    for name in ["peak", "centre_peak_zip"] {
        let v = list(name);
        assert!(
            has(&v, "W 23 0001") && has(&v, "W 20 01f3") && has(&v, "W 21 0000"),
            "{name}: {v:?}"
        );
        assert_eq!(v.iter().filter(|l| l.starts_with("W 23 ")).count(), 1, "{name}: one acq group");
    }
    let c = list("centre_peak_zip");
    assert!(c[0].starts_with("# centre mode zip ratio 10 win_len 600 tb 15"), "{}", c[0]);
    assert!(has(&c, "W 50 fa24"), "{c:?}");
    assert!(has(&c, "W 50 fe0c"), "PASS take from trig_sample - 500");
}

/// The directory of the lists holds the lists the tests generate and no other: a list or a frame
/// whose scenario is gone is not left behind for the replay to run.
#[test]
fn v3stim_dir_holds_the_generated_lists_only() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fpga/verify/v3stim/v3");
    let mut want: Vec<String> = v3stim_scenarios(crate::test_record::TABLE)
        .iter()
        .map(|(name, _)| format!("{name}.lst"))
        .collect();
    for (name, _, frames) in crate::tests::ui_lists::lists() {
        want.push(format!("{name}.lst"));
        want.extend((0..frames.len()).map(|n| format!("{name}_{n}.rgb565")));
    }
    let mut have: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    want.sort();
    have.sort();
    assert_eq!(have, want, "files of {} that no test generates, or missing ones", dir.display());
}

/// Every take of the lists brings the three rows of its own window, and pops the words the window
/// has (the FPGA copies the rows at the take; win_words).
#[test]
fn v3stim_takes_bring_their_window() {
    let mut takes = 0;
    for (name, ops) in v3stim_scenarios(crate::test_record::TABLE) {
        let mut rows = [None; 3];
        for l in ops.iter() {
            if let Some((r, x)) = l.strip_prefix("W ").and_then(|w| w.split_once(' ')) {
                if let Some(k) = ["51", "50", "52"].iter().position(|a| *a == r) {
                    rows[k] = u16::from_str_radix(x, 16).ok();
                }
            } else if let Some(n) = l.strip_prefix("T ").or(l.strip_prefix("P ")) {
                assert!(rows.iter().all(Option::is_some), "{name}: {l} without its window");
                assert_eq!(rows[2], n.parse().ok(), "{name}: {l}");
                rows = [None; 3];
                takes += 1;
            }
        }
    }
    assert!(takes > 50, "{takes}");
}

#[recorded::recorded("testdata/TABLE.BIN")]
#[test]
fn v3stim_lists() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fpga/verify/v3stim");
    let write = std::env::var_os("V3STIM_WRITE").is_some();
    for (name, ops) in v3stim_scenarios(&crate::test_record::device_table()) {
        // replay stimulus directive: the cosim ramp shift (default sh 11 = ~4.2 ms period; sh 3 =
        // 16 us)
        let ramp = match name {
            "single_fast" => "# ramp sh 3\n",
            "record_single" | "record_single_full" => "# ramp sh 3\n# ramp bofs 64\n",
            // item-5 trigger-type lists (v3stim_scenarios tq): sh as tq's argument
            "trig_runt" => "# ramp sh 2\n# ramp binv 1\n",
            n if n.starts_with("trig_") => "# ramp sh 3\n",
            // process-cut flat input (no trigger edge), only the force completes the record
            "row_cmd_force" => "# ramp on 0\n",
            // One code per core clock; s1 b = a + 1 = the merged stream one sample earlier
            "lane_single_s0" | "acq_hires" | "acq_lowpass" => "# ramp sh 0\n",
            "lane_single_s1" => "# ramp sh 0\n# ramp bofs 1\n",
            _ => "",
        };
        let text = format!(
            "# v3stim {name} (v3 map, fpgamap tests.rs v3stim_scenarios; V3STIM_WRITE=1 \
                rewrites)\n{ramp}{}\n",
            ops.join("\n")
        );
        let path = dir.join(format!("v3/{name}.lst"));
        if write {
            std::fs::write(&path, &text).unwrap();
        } else {
            assert_eq!(
                std::fs::read_to_string(&path).unwrap_or_default(),
                text,
                "{name}.lst stale: V3STIM_WRITE=1"
            );
        }
    }
}
