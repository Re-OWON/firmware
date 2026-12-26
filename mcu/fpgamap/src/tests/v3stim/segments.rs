//! Lists of a segmented record on the recorder + readout pair (truth SEGCOUNT / SEGPOS / SEGTIME /
//! SEGREWIN).
use super::centre::{Hp, centre, ramp_period};
use super::*;
use scope_core::setup::SegLp;
use scope_core::timebase::Tb;

/// Default ramp (sh 11): 2^19 core clocks of 8 ns.
const RAMP_PERIOD_US: f64 = (1u64 << 19) as f64 / 125.0;

pub(super) fn lists(inst: &Instrument) -> Vec<List> {
    let dual = Hold { choice: 3, sels: &[7, 0, 5], rewindow: true };
    let single = Hold { choice: 2, sels: &[3, 1, 0], rewindow: false };
    vec![
        seg(inst, "seg_dual", k4(falling()), Fmt::Dual, &dual),
        seg(inst, "seg_single", k4(falling_ch1()), Fmt::Single, &single),
    ]
}

/// What a segment list holds and reads.
struct Hold {
    /// The Segments choice (2^choice segments).
    choice: u8,
    /// The segments of the hold takes.
    sels: &'static [u8],
    /// One re-window in the last of them.
    rewindow: bool,
}

/// The PASS centre list of `s` with the Segments choice (start() writes SEQUENCE 1, RING_LOG2 =
/// choice and SEG_SEL = the newest segment, `start::start`): take 0 / 1 = run-mode takes during the
/// fill (the newest finished segment; CENTRE / TRIGPOS), then a wait for the whole sequence (every
/// segment = one triggered record of the default ramp, ceil((depth + 64) / ramp period) + 1 periods
/// each at most), the SEG_COUNT read, and per segment of `sels` its SEG_TIME rows (0x54-0x56) and a
/// hold take of the same PASS window (the SEG_SEL write of `start::select_segment`; the take's
/// CMD_TAKE drops the previous claim as its release). Headers: '# seg segments N sels k..', '# seg
/// rewindow off O len L' (O = offset in the last hold take).
fn seg(inst: &Instrument, name: &'static str, s: Setup, fmt: Fmt, hold: &Hold) -> List {
    let &Hold { choice, sels, rewindow } = hold;
    let s = Setup { seg_lp: SegLp::of_segments(choice), ..s };
    let (_, mut v) = centre(inst, name, s, (fmt, "pass"), Hp::Centre, None);
    let tb = v[0].rsplit(' ').next().unwrap().parse().unwrap(); // '# centre mode .. tb T'
    let tb = Tb::from_index(tb).unwrap();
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
        v.extend(segment_time(k));
        v.extend(take(&s, &Window::new(Mode::Pass, t - 500, 1000)));
    }
    if rewindow {
        v.insert(2, "# seg rewindow off 400 len 32".into());
        v.extend(rewindow_ops(&s, t));
        assert_eq!(v.iter().filter(|l| l.starts_with("W 5b ")).count(), 1, "{name}: one re-window");
    }
    (name, v)
}

/// A raw claim of the selected segment (CMD_TAKE, READY in STATUS), one re-window
/// (`window::rewindow`, 0x5B) inside it to the 32 samples from trig_sample `t` - 100, popped by
/// RECORD_FIFO row reads, STATUS read after it, released (`window::release`).
fn rewindow_ops(s: &Setup, t: i32) -> Vec<String> {
    let status = format!("R {:02x}", crate::regs::addr::STATUS);
    let mut v = vec![format!("W {CMD_TAKE:02x} 0001"), "D 200".into(), status.clone()];
    let part = Window::new(Mode::Pass, t - 100, 32);
    v.extend(rows(s, &part));
    let mut rw = Rec::default();
    crate::window::rewindow(&mut rw, &mut test_claim(Scan));
    v.extend(lines(&rw.writes()));
    v.extend(["D 200".into(), status]);
    v.extend((0..words(s, &part)).map(|_| format!("R {RECORD_FIFO:02x}")));
    let mut rl = Rec::default();
    crate::window::release(&mut rl, &mut test_claim(Scan));
    v.extend(lines(&rl.writes()));
    v
}
