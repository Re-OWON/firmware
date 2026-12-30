//! Host tests of fpgamap: register-write stimulus lists for the FPGA simulation (`v3stim_lists`).
//! What the lists share is here, the lists are one file per family in v3stim/.
use super::*;
use crate::start::start;
use scope_core::acq::{Depth, Slope};
use scope_core::fe::{Cal, Channel};
use scope_core::gen::GenCal;
use scope_core::setup::Setup;
use scope_core::timebase::Tb;
use scope_core::window::{Fmt, Mode, Window};

mod centre;
mod fw_calls;
mod gen_rows;
mod records;
mod segments;
mod serial;
mod trig_types;

/// Ends a test of the lists on the HDS2202: they are the stimulus of an FPGA image with interleave
/// (SINGLE and 64K records among them), and that board's image and firmware have none.
macro_rules! needs_interleave {
    () => {
        if is_hds2202() {
            return;
        }
    };
}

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
    ch1_only(Setup { tb: Tb::Ns50, ..Setup::default() })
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
/// (simulated wait); the replay list format of fpga/scope/verify/v3stim. The window rows of a take
/// stand before it, n = its WIN_WORDS. Checked in under fpga/scope/verify/v3stim/v3/<name>.lst
/// (interface v3, the `start` write path); a stale list fails, `V3STIM_WRITE=1` rewrites them. The
/// lists directly in fpga/scope/verify/v3stim/ are of the older register layout and frozen (no
/// generator left: start() writes interface v3 only). The lists follow the calibration record
/// `table`; the checked-in ones follow the record of the authors' instrument.
fn v3stim_scenarios(table: &[u8]) -> Vec<List> {
    let inst = Instrument::new(table);
    [
        fw_calls::lists(&inst),
        gen_rows::lists(&inst),
        serial::lists(&inst),
        trig_types::lists(&inst),
        centre::lists(&inst),
        segments::lists(&inst),
        records::lists(&inst),
    ]
    .concat()
}

/// The PEAK lists come from the fw's own start (Setup peak): PEAK row, reload 2 x 250 - 1, and
/// centre_peak_zip's display window starts half its 3000-sample span before the trigger (win_offset
/// -1500), the PASS take 500 samples before it.
#[test]
fn v3stim_peak_lists() {
    needs_interleave!();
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
    needs_interleave!();
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fpga/scope/verify/v3stim/v3");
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
    needs_interleave!();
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
    needs_interleave!();
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fpga/scope/verify/v3stim");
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
