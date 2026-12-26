//! Host tests of fpgamap: register-write stimulus lists for the FPGA simulation (`v3stim_lists`).
//! What the lists share is here, the lists are one file per family in v3stim/.
use super::*;
use crate::start::start;
use scope_core::acq::{Depth, Slope, TIMEBASES};
use scope_core::fe::{Cal, Channel};
use scope_core::gen::GenCal;
use scope_core::setup::Setup;
use scope_core::window::{Fmt, Mode, Window};

mod centre;
mod fw_calls;
mod gen_rows;
mod segments;
mod serial;
mod trig_types;

/// One list: its name and its lines.
type List = (&'static str, Vec<String>);

/// The calibration records the writes of the lists follow.
struct Instrument {
    cal: Cal,
    gen_cal: GenCal,
}

impl Instrument {
    fn new(table: &[u8]) -> Self {
        Self { cal: Cal::parse(table).unwrap(), gen_cal: GenCal::parse(table).unwrap() }
    }

    /// The register writes of a start with `s`.
    fn start_writes(&self, s: &Setup) -> Vec<(u8, u16)> {
        let mut b = Rec::default();
        start(&mut b, &self.cal, s);
        b.writes()
    }

    /// The start with `s`, then the `takes`.
    fn ops(&self, s: &Setup, takes: &[Window]) -> Vec<String> {
        let mut v = lines(&self.start_writes(s));
        v.extend(takes.iter().flat_map(|win| take(s, win)));
        v
    }
}

/// The register writes `w` as lines.
fn lines(w: &[(u8, u16)]) -> Vec<String> {
    w.iter().map(|(r, x)| format!("W {r:02x} {x:04x}")).collect()
}

/// The FIFO words of the window `win` of a record of `s`.
fn words(s: &Setup, win: &Window) -> u16 {
    win.words(s.place(&started(s)).fmt)
}

/// The rows of the window `win` of a record of `s`.
fn rows(s: &Setup, win: &Window) -> Vec<String> {
    let mut b = Rec::default();
    window::write(&mut b, win, s.place(&started(s)));
    lines(&b.writes())
}

/// The rows of the window `win` and its take.
fn take(s: &Setup, win: &Window) -> Vec<String> {
    let mut v = rows(s, win);
    v.push(format!("T {}", words(s, win)));
    v
}

/// SEG_SEL = `k` and the reads of the SEG_TIME rows of that segment.
fn segment_time(k: u8) -> Vec<String> {
    let mut v = lines(&[(crate::regs::addr::SEG_SEL, k.into())]);
    v.extend((0..3).map(|i| format!("R {:02x}", crate::regs::addr::SEG_TIME_LO + i)));
    v
}

/// The window the fw takes for the display of `s`.
fn disp(s: &Setup) -> Window {
    scope_core::window::take_window(&Window::at(&s.acq(), s.h_pos_ps))
}

/// CH1 alone at a SINGLE lane time base.
fn single() -> Setup {
    ch1_only(Setup { tb: 3, ..Setup::default() })
}

fn ch1_only(s: Setup) -> Setup {
    Setup { ch: [s.ch[0], Channel { on: false, ..s.ch[1] }], ..s }
}

/// Falling edge, Normal sweep.
fn falling() -> Setup {
    Setup { slope: Slope::Falling, sweep: Sweep::Normal, ..Setup::default() }
}

fn falling_ch1() -> Setup {
    ch1_only(falling())
}

fn k4(s: Setup) -> Setup {
    Setup { depth: Depth::K4, ..s }
}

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
fn v3stim_scenarios(table: &[u8]) -> Vec<List> {
    use scope_core::acq::AcqRegs;
    use std::slice::from_ref;
    let inst = Instrument::new(table);
    let base = Setup::default();
    let single = single();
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
    let mut k2 = inst.ops(&base, &[rec_w]);
    k2.extend(lines(&k2_w.writes()));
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
    let mut rl = inst.ops(&roll, &[]);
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
    let d32 = inst
        .ops(&k32, &[disp(&k32), Window::new(scope_core::window::Mode::Pass, 16384 - 1024, 2048)]);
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
    let d64 = inst
        .ops(&k64, &[disp(&k64), Window::new(scope_core::window::Mode::Pass, 32768 - 1024, 2048)]);
    for want in
        ["W 16 4000", "W 18 3fff", "W 1b 0000", "W 22 0001", "W 20 0018", "W 50 fc00", "T 1024"]
    {
        assert!(d64.iter().any(|l| l == want), "K64 list: {want}");
    }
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
        let v = inst.ops(&s, &[pass, pass]);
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
    let mut lp = k4(falling());
    lp.seg_lp.set_lp(4);
    let acq_lowpass = acq_list(dual_tb(lp, &|i| i <= 1), "W 23 0080");
    let mut all = vec![
        ("acq_hires", acq_hires),
        ("acq_lowpass", acq_lowpass),
        ("boot", inst.ops(&base, &[disp(&base), disp(&base)])),
        ("single", inst.ops(&single, &[disp(&single), disp(&single)])),
        ("zip", inst.ops(&zip, &[disp(&zip), disp(&zip)])),
        ("peak", inst.ops(&peak, &[disp(&peak), disp(&peak)])),
        ("deep", inst.ops(&deep, &[disp(&deep), disp(&deep)])),
        ("hpos", inst.ops(&hpos, &[disp(&hpos), disp(&hpos)])),
        ("record", inst.ops(&base, &[rec_w, rec_w])),
        // stimulus-truth TRIG row for tb 3: same writes as single, replayed on a fast ramp (header
        // below)
        ("single_fast", inst.ops(&single, &[disp(&single), disp(&single)])),
        // SINGLE lane time base (measure-live check): raw record window, fast ramp, ADC b = ramp +
        // 0x40 (header below)
        ("record_single", inst.ops(&single, &[rec_w, rec_w])),
        // whole SINGLE record (depth 4000): record start and trigger region in one take
        // (record_single TRIG 41-element
        // take offset)
        ("record_single_full", inst.ops(&single, &[rec_full, rec_full])),
        ("k2_noarm", k2),
        ("roll", rl),
        ("deep32", d32),
        ("deep64", d64),
    ];
    all.extend(fw_calls::lists(&inst));
    all.extend(gen_rows::lists(&inst));
    all.extend(serial::lists(&inst));
    all.extend(trig_types::lists(&inst));
    all.extend(centre::lists(&inst));
    all.extend(segments::lists(&inst));
    all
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
            // trigger-type lists (trig_types::lists): sh as tq's argument
            "trig_runt" => "# ramp sh 2\n# ramp binv 1\n",
            n if n.starts_with("trig_") => "# ramp sh 3\n",
            // flat input (no trigger edge), only the force completes the record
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
