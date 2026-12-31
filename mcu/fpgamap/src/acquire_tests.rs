//! Host tests of `acquire::Acquire`: the start's image gate and register sequence, RUN/STOP and the
//! screenshot hold. Reference sequences are the `start::*` / `phase::apply` writes on the same
//! model bus.
extern crate std;
use super::*;
use fpga_model::{Answers, RegFile};
use scope_core::readout::Holder;
use scope_core::timebase::Tb;
use std::vec::Vec;

use crate::test_record::TABLE;

/// Register model: the v3 image of this map answers (image::scope_image), STATUS as set (`answer`);
/// every access logged.
pub(crate) type Fpga = RegFile<Answers>;

pub(crate) fn fpga() -> Fpga {
    RegFile::with(Answers::new(&[
        (regs::addr::FPGA_READY, 1),
        (regs::addr::IMAGE_ID, regs::IMAGE_ID_V3),
        (regs::addr::MAP_REV, regs::MAP_REV_V3),
        (regs::addr::IMAGE_KIND, regs::image_kind::PRODUCT_WORD),
        (regs::addr::STATUS, 0),
    ]))
}

/// The writes since the last `take`.
trait TakeWrites {
    fn take(&mut self) -> Vec<(u8, u16)>;
}

impl TakeWrites for Fpga {
    fn take(&mut self) -> Vec<(u8, u16)> {
        let writes = self.writes();
        self.clear_log();
        writes
    }
}

struct NoHost;
impl ScanHost for NoHost {
    fn poll(&self) {}
    fn kick(&self) {}
    fn stamp(&self) -> u32 {
        0
    }
    fn ms_since(&self, _t0: u32) -> u32 {
        0
    }
    fn log(&self, _n: u32, _entry: u32, _ms: u32) {}
}

pub(crate) struct Port {
    pub(crate) cal: Option<Cal>,
    readout: ReadOut,
}

impl StartPort for Port {
    fn cal(&self, _bw_limit: [bool; 2]) -> Option<Cal> {
        self.cal.clone()
    }
    fn stored(&self, _key: PhaseKey) -> Stored {
        Stored::NoneStored
    }
    fn readout(&self) -> &ReadOut {
        &self.readout
    }
    fn host(&self) -> &dyn ScanHost {
        &NoHost
    }
    fn adc_down(&self) -> Option<BoardAdcDown> {
        None
    }
}

pub(crate) fn port() -> Port {
    Port { cal: Cal::parse(TABLE), readout: ReadOut::new() }
}

/// A fresh model with STATUS = STOPPED.
fn stopped_fpga() -> Fpga {
    let mut bus = fpga();
    bus.answer(regs::addr::STATUS, regs::status::STOPPED);
    bus
}

/// The writes of `f` on a fresh model bus.
fn writes(f: impl FnOnce(&mut Fpga)) -> Vec<(u8, u16)> {
    let mut bus = fpga();
    f(&mut bus);
    bus.writes()
}

/// A setup a screenshot stops (scope_core::setup::shot_stops: not roll, not deep).
fn shot_setup() -> Setup {
    let s = Setup::default();
    assert!(scope_core::setup::shot_stops(&s), "default setup: a screenshot stops it");
    s
}

/// start: the start::start sequence then the phase of the configuration (set here: no scan).
#[test]
fn acquire_start_writes_the_start_sequence() {
    let (p, setup) = (port(), Setup::default());
    let cal = p.cal.clone().unwrap();
    let (mut a, mut bus) = (Acquire::new(), fpga());
    a.set_phase(&mut bus, 3);
    bus.take();
    assert!(matches!(a.start(&mut bus, &p, &setup), Outcome::Started));
    assert_eq!(
        bus.take(),
        writes(|b| {
            b.set(regs::RUN, 0); // the running acquisition ends first
            crate::start::start(&mut *b, &cal, &setup);
            phase::apply(b, 3);
        })
    );
    assert_eq!(
        (a.run_state(), a.record()),
        (
            RunState::Running,
            RecordView {
                stopped: false,
                shot_hold: false,
                gen: 1,
                gain: a.ets_gain(),
                rail: scope_core::meas_stream::Rail::HIGHEST,
                hyst: a.placed_hyst,
                split: 0,
                view: None,
                view_steps: 0,
                other_setup: true
            }
        )
    );
    // The record carries the gain rows of the start's front-end write (`Fe::gain` of this setup,
    // the test table's calibration)
    assert_eq!(a.record().gain, [974, 954]);
}

/// start: a foreign image or a calibration that does not parse writes nothing; the generation is
/// bumped anyway.
#[test]
fn acquire_start_refuses_a_foreign_image_and_no_cal() {
    let mut p = port();
    let (mut a, mut bus) = (Acquire::new(), fpga());
    bus.answer(regs::addr::IMAGE_ID, 0x1234);
    assert!(matches!(
        a.start(&mut bus, &p, &Setup::default()),
        Outcome::NotClean { id: 0x1234, map_rev: 0 }
    ));
    bus.answer(regs::addr::IMAGE_ID, regs::IMAGE_ID_V3);
    // an erased master record (flash 0xFF) is what the fw port gives: None, so no start and no
    // trace, and no panic
    p.cal = scope_core::fe::Cal::parse_master(
        &[0xFF; scope_core::fe::MASTER_LEN],
        crate::adc_side::GAIN_CELL,
    );
    assert!(p.cal.is_none());
    assert!(matches!(a.start(&mut bus, &p, &Setup::default()), Outcome::NoCal));
    assert_eq!((bus.writes().len(), a.record().gen, a.loaded_key()), (0, 2, None));
}

/// start with a pending phase choice whose read-out claim is refused: no choice, no phase write,
/// the choice pending.
#[test]
fn acquire_start_without_the_scan_claim_chooses_nothing() {
    let (p, setup) = (port(), Setup::default());
    let cal = p.cal.clone().unwrap();
    let (mut a, mut bus) = (Acquire::new(), fpga());
    let held = p.readout.claim(Holder::Csv); // readout::rule: (Scan, Csv) = Refuse
    assert!(held.is_some());
    assert!(matches!(a.start(&mut bus, &p, &setup), Outcome::Started));
    assert_eq!(
        bus.take(),
        writes(|b| {
            b.set(regs::RUN, 0);
            crate::start::start(b, &cal, &setup);
        })
    );
    assert_eq!((a.phase().state(), a.loaded_key(), a.take_scan()), (None, None, None));
}

/// RUN/STOP: running -> start::stop, Stopped; stopped -> start::resume_setup, Running; each press a
/// new generation.
#[test]
fn acquire_run_stop_stops_and_resumes() {
    let p = port();
    let (mut a, mut bus) = (Acquire::new(), fpga());
    let setup = Setup::default();
    a.set_phase(&mut bus, 0);
    assert!(matches!(a.start(&mut bus, &p, &setup), Outcome::Started));
    bus.take();
    assert!(a.run_stop(&mut bus, &setup));
    assert_eq!(bus.take(), writes(|b| crate::start::stop(b, &Setup::default())));
    assert_eq!(
        (a.run_state(), a.record()),
        (
            RunState::Stopped { shot: false },
            RecordView {
                stopped: true,
                shot_hold: false,
                gen: 2,
                gain: a.ets_gain(),
                rail: scope_core::meas_stream::Rail::HIGHEST,
                hyst: a.placed_hyst,
                split: 0,
                view: None,
                view_steps: 0,
                other_setup: true
            }
        )
    );
    assert!(a.held(&mut stopped_fpga(), &setup));
    assert!(!a.run_stop(&mut bus, &setup));
    assert_eq!(bus.take(), writes(|b| crate::start::resume_setup(b, &Setup::default(), &mut 0)));
    assert_eq!(
        (a.run_state(), a.record()),
        (
            RunState::Running,
            RecordView {
                stopped: false,
                shot_hold: false,
                gen: 3,
                gain: a.ets_gain(),
                rail: scope_core::meas_stream::Rail::HIGHEST,
                hyst: a.placed_hyst,
                split: 0,
                view: None,
                view_steps: 0,
                other_setup: true
            }
        )
    );
    // a finished Single (status stopped) is held: the key resumes it
    let single = Setup { sweep: scope_core::acq::Sweep::Single, ..setup };
    bus.answer(regs::addr::STATUS, regs::status::STOPPED);
    assert!(!a.run_stop(&mut bus, &single));
    assert_eq!(a.run_state(), RunState::Running);
}

/// Screenshot: shot_hold stops a running recorder (ShotHold, the user's RUN/STOP state unchanged),
/// shot_release resumes it; under STOP nothing is written; a start in between leaves nothing to
/// resume.
#[test]
fn acquire_shot_hold_and_release() {
    let setup = shot_setup();
    let (mut a, mut bus) = (Acquire::new(), fpga());
    a.shot_hold(&mut bus, Some(&setup));
    assert_eq!(bus.take(), writes(|b| crate::start::stop(b, &setup)));
    assert_eq!((a.run_state(), a.is_stopped()), (RunState::ShotHold, false));
    a.shot_release(&mut bus);
    assert_eq!(bus.take(), writes(crate::start::resume));
    assert_eq!(a.run_state(), RunState::Running);
    a.shot_release(&mut bus);
    assert!(bus.take().is_empty(), "no hold: nothing to resume");
    // a restart clears the hold
    let p = port();
    a.set_phase(&mut bus, 0);
    a.shot_hold(&mut bus, Some(&setup));
    assert!(matches!(a.start(&mut bus, &p, &setup), Outcome::Started));
    bus.take();
    a.shot_release(&mut bus);
    assert!(bus.take().is_empty() && a.run_state() == RunState::Running);
    // under STOP: no stop, no resume
    let s = setup;
    a.run_stop(&mut bus, &s);
    bus.take();
    a.shot_hold(&mut bus, Some(&setup));
    a.shot_release(&mut bus);
    assert!(bus.take().is_empty() && a.run_state() == RunState::Stopped { shot: false });
}

/// RUN/STOP during a screenshot: a stop keeps the release from resuming; a resume before the
/// release returns to the hold, so the release resumes again (the register sequence of the fw's
/// (stopped, shot_hold) pair).
#[test]
fn acquire_run_stop_during_a_shot_hold() {
    let setup = shot_setup();
    let (mut a, mut bus) = (Acquire::new(), fpga());
    a.shot_hold(&mut bus, Some(&setup));
    assert!(a.run_stop(&mut bus, &setup), "stop not yet acknowledged (status 0): the key stops");
    assert_eq!(a.run_state(), RunState::Stopped { shot: true });
    bus.take();
    a.shot_release(&mut bus);
    assert!(bus.take().is_empty() && a.run_state() == RunState::Stopped { shot: false });
    a.run_stop(&mut bus, &setup);
    a.shot_hold(&mut bus, Some(&setup));
    a.run_stop(&mut bus, &setup);
    assert!(!a.run_stop(&mut bus, &setup));
    assert_eq!(a.run_state(), RunState::ShotHold);
    bus.take();
    a.shot_release(&mut bus);
    assert_eq!(bus.take(), writes(crate::start::resume));
    assert_eq!(a.run_state(), RunState::Running);
}

/// RUN/STOP during the screenshot of an armed Single stops it: the recorder reports stopped by the
/// screenshot's own stop, not by a finished record. The release leaves it stopped.
#[test]
fn run_stop_during_the_screenshot_of_an_armed_single_stops_it() {
    let setup = Setup { sweep: scope_core::acq::Sweep::Single, ..shot_setup() };
    let (mut a, mut bus) = (Acquire::new(), fpga());
    a.shot_hold(&mut bus, Some(&setup));
    assert_eq!(a.run_state(), RunState::ShotHold);
    bus.answer(regs::addr::STATUS, regs::status::STOPPED);
    assert!(a.run_stop(&mut bus, &setup), "the key stops the armed Single");
    assert_eq!(a.run_state(), RunState::Stopped { shot: true });
    bus.take();
    a.shot_release(&mut bus);
    assert!(bus.take().is_empty() && a.is_stopped());
}

/// The screenshot's stop and its resume bump the record generation (as RUN/STOP), so a take run in
/// flight across them aborts ("record changed") instead of popping a window whose CMD_REWINDOW the
/// FPGA ignored (the claim dropped by CMD_RUN_HOLD / CMD_ARM, readout); a hold / release that
/// writes nothing keeps it.
#[test]
fn shot_hold_and_release_bump_the_record_generation() {
    let setup = shot_setup();
    let (mut a, mut bus) = (Acquire::new(), fpga());
    let g0 = a.record().gen;
    a.shot_hold(&mut bus, Some(&setup));
    let g1 = a.record().gen;
    assert_ne!(g1, g0, "the stop of a running recorder ends the record a take_run run holds");
    a.shot_release(&mut bus);
    let g2 = a.record().gen;
    assert_ne!(g2, g1, "the resume drops the read-out claim: a run taken during the hold ends");
    a.shot_release(&mut bus);
    assert_eq!(a.record().gen, g2, "no hold: nothing written, the generation stays");
    // under STOP: hold and release write nothing, the generation stays
    a.run_stop(&mut bus, &setup);
    let g3 = a.record().gen;
    a.shot_hold(&mut bus, Some(&setup));
    a.shot_release(&mut bus);
    assert_eq!(a.record().gen, g3);
}

/// Segment playback on the bus model. A start writes SEG_LOG2 (the count) and SEG_SEL = the newest
/// segment; while filling (not held) nothing is selected; on the finished sequence selecting
/// segment k writes exactly SEG_SEL = k, CMD_RELEASE, CMD_TAKE (no CMD_ARM, no other write) and
/// bumps the record generation once; an unfinished k or a setup without segments writes nothing. A
/// STOP mid-sequence holds the newest finished segment (SEG_SEL = SEG_COUNT - 1 after the abandon
/// form); RUN/STOP on the held sequence re-arms with SEG_SEL = the newest.
#[test]
fn acquire_select_segment_is_seg_sel_release_take() {
    let p = port();
    let (mut a, mut bus) = (Acquire::new(), fpga());
    let setup = Setup {
        sweep: scope_core::acq::Sweep::Normal,
        seg_lp: scope_core::setup::SegLp::of_segments(3),
        ..Setup::default()
    };
    assert_eq!(setup.acq().derive().segments(), 8);
    a.set_phase(&mut bus, 0);
    assert!(matches!(a.start(&mut bus, &p, &setup), Outcome::Started));
    let start = bus.take();
    assert!(
        start.contains(&(regs::addr::SEQUENCE, 1)) && start.contains(&(regs::addr::SEG_SEL, 7)),
        "{start:?}"
    );
    let mut claim = scope_core::readout::test_claim(Holder::Console);
    // filling: STATUS stopped = 0, three segments finished
    bus.answer(regs::addr::SEG_COUNT, 3);
    let gen = a.record().gen;
    assert!(!a.select_segment(&mut bus, &setup, 1, &mut claim));
    assert_eq!((bus.take(), a.record().gen), (Vec::new(), gen), "filling: no selection");
    // the finished sequence: held like a finished Single
    bus.answer(regs::addr::STATUS, regs::status::STOPPED);
    bus.answer(regs::addr::SEG_COUNT, 8);
    assert!(a.held(&mut bus, &setup));
    bus.clear_log();
    assert!(a.select_segment(&mut bus, &setup, 2, &mut claim));
    let ops = bus.ops();
    assert_eq!(
        bus.take(),
        [(regs::addr::SEG_SEL, 2), (regs::addr::CMD_RELEASE, 1), (regs::addr::CMD_TAKE, 1)]
    );
    assert!(!ops.contains(&('w', regs::addr::CMD_ARM)), "{ops:?}");
    assert_eq!(
        a.record(),
        RecordView {
            stopped: false,
            shot_hold: false,
            gen: gen + 1,
            gain: a.ets_gain(),
            rail: scope_core::meas_stream::Rail::HIGHEST,
            hyst: a.placed_hyst,
            split: 0,
            view: None,
            view_steps: 0,
            other_setup: true
        },
        "one generation bump"
    );
    // not a finished segment / no segments: nothing written, no bump
    assert!(!a.select_segment(&mut bus, &setup, 8, &mut claim));
    assert!(!a.select_segment(
        &mut bus,
        &Setup { seg_lp: scope_core::setup::SegLp::OFF, ..setup },
        0,
        &mut claim
    ));
    assert_eq!((bus.take(), a.record().gen), (Vec::new(), gen + 1));
    // RUN/STOP on the held sequence: re-arms, SEG_SEL back to the newest segment before CMD_ARM
    assert!(!a.run_stop(&mut bus, &setup));
    let resume = bus.take();
    assert_eq!(resume, writes(|b| crate::start::resume_setup(b, &setup, &mut 0)));
    let sel = resume.iter().position(|w| *w == (regs::addr::SEG_SEL, 7)).expect("SEG_SEL");
    assert!(sel < resume.iter().position(|w| w.0 == regs::addr::CMD_ARM).unwrap(), "{resume:?}");
    // STOP mid-sequence: the abandon form, then SEG_SEL = the newest finished segment
    bus.answer(regs::addr::STATUS, 0);
    bus.answer(regs::addr::SEG_COUNT, 3);
    assert!(a.run_stop(&mut bus, &setup));
    let stop = bus.take();
    assert_eq!(
        &stop[..3],
        [(regs::addr::RUN, 0), (regs::addr::CMD_RUN_HOLD, stop[1].1), (regs::addr::STOP_REQ, 1)]
    );
    assert_eq!(stop[3..], [(regs::addr::SEG_SEL, 2)]);
    bus.answer(regs::addr::STATUS, regs::status::STOPPED);
    assert!(a.select_segment(&mut bus, &setup, 0, &mut claim));
    assert!(!a.select_segment(&mut bus, &setup, 3, &mut claim), "segment 3 was abandoned");
}

/// The FPGA's segment time: 40 bits, the rows keep the moment of the last SEG_SEL write
/// (`fpga/scope` module `facade`, `_segment_time`); 0 for a segment that is not finished.
#[derive(Default)]
struct SegTimes {
    finished: u16,
    held: u64,
}

impl fpga_model::Behaviour for SegTimes {
    fn write(&mut self, reg: u8, value: u16, _: &fpga_model::Written) {
        if reg == regs::addr::SEG_SEL {
            let time = 0xBC_9A12_3400 + u64::from(value);
            self.held = if value < self.finished { time } else { 0 };
        }
    }
    fn read(&mut self, reg: u8, _: &fpga_model::Written) -> Option<u16> {
        match reg {
            regs::addr::SEG_COUNT => Some(self.finished),
            regs::addr::SEG_TIME_LO..=regs::addr::SEG_TIME_HI => {
                Some((self.held >> (16 * (reg - regs::addr::SEG_TIME_LO))) as u16)
            }
            _ => None,
        }
    }
}

/// A sequence that finished by itself: the newest segment's time is read (40 bits), not the 0 the
/// rows took at the SEG_SEL write of the start, when no segment was finished.
#[test]
fn the_time_of_a_sequence_that_finished_by_itself_is_read() {
    let mut bus = fpga_model::RegFile::with(SegTimes::default());
    bus.set(regs::SEG_SEL, 3);
    bus.rows.finished = 4;
    assert_eq!(
        Acquire::new().segment_view_held(&mut bus, |_| true),
        SegmentView { count: 4, index: 3, time_clocks: 0xBC_9A12_3403 }
    );
}

/// `segment_view` (the SCPI COUNt / INDex / TIME facts). Not segmented: all 0. Filling: the newest
/// finished segment, time 0 (SEG_SEL is not the shown one then). Held: the newest, or the picked
/// segment until the record generation changes (a step, STOP, RUN/STOP, start); the time is
/// SEG_TIME of SEG_SEL.
#[test]
fn segment_view_follows_the_pick_and_the_generation() {
    let p = port();
    let (mut a, mut bus) = (Acquire::new(), fpga());
    let setup = Setup {
        sweep: scope_core::acq::Sweep::Normal,
        seg_lp: scope_core::setup::SegLp::of_segments(2),
        ..Setup::default()
    };
    assert_eq!(setup.acq().derive().segments(), 4);
    a.set_phase(&mut bus, 0);
    assert!(matches!(a.start(&mut bus, &p, &setup), Outcome::Started));
    bus.answer(regs::addr::SEG_TIME_LO, 1000);
    assert_eq!(
        a.segment_view(&mut bus, &Setup { seg_lp: scope_core::setup::SegLp::OFF, ..setup }),
        SegmentView::default(),
        "not segmented"
    );
    bus.answer(regs::addr::SEG_COUNT, 0);
    assert_eq!(a.segment_view(&mut bus, &setup), SegmentView::default(), "nothing finished");
    bus.answer(regs::addr::SEG_COUNT, 2);
    assert_eq!(
        a.segment_view(&mut bus, &setup),
        SegmentView { count: 2, index: 1, time_clocks: 0 },
        "filling: the newest, no time"
    );
    bus.answer(regs::addr::SEG_COUNT, 4);
    bus.answer(regs::addr::STATUS, regs::status::STOPPED);
    assert_eq!(
        a.segment_view(&mut bus, &setup),
        SegmentView { count: 4, index: 3, time_clocks: 1000 },
        "finished: the newest"
    );
    let mut claim = scope_core::readout::test_claim(Holder::Console);
    assert!(a.select_segment(&mut bus, &setup, 1, &mut claim));
    assert_eq!(a.segment_view(&mut bus, &setup).index, 1, "the picked segment");
    assert!(a.select_segment(&mut bus, &setup, 2, &mut claim));
    assert_eq!(a.segment_view(&mut bus, &setup).index, 2);
    // RUN/STOP re-arms (new generation): the pick ends
    assert!(!a.run_stop(&mut bus, &setup));
    bus.answer(regs::addr::SEG_COUNT, 1);
    assert_eq!(a.segment_view(&mut bus, &setup).index, 0, "a new sequence: the newest finished");
}

/// A screenshot in a running 16-segment sequence: the stop shows the newest finished segment
/// (SEG_SEL = SEG_COUNT - 1); the release restarts the sequence, so SEG_SEL goes back to the newest
/// of the new one (segments - 1, as `start` and `resume_setup`) before CMD_ARM; `segment_view` and
/// the held sequence agree.
#[test]
fn shot_release_in_a_segmented_run_selects_the_newest_segment() {
    let setup = Setup {
        sweep: scope_core::acq::Sweep::Normal,
        seg_lp: scope_core::setup::SegLp::of_segments(4),
        ..Setup::default()
    };
    // 8 on this default record (4K SINGLE gives 16: same path)
    let newest = setup.acq().derive().segments() as u16 - 1;
    assert!(newest >= 7);
    assert!(scope_core::setup::shot_stops(&setup));
    let (mut a, mut bus) = (Acquire::new(), fpga());
    bus.answer(regs::addr::SEG_COUNT, 5);
    a.shot_hold(&mut bus, Some(&setup));
    let hold = bus.take();
    assert!(hold.contains(&(regs::addr::SEG_SEL, 4)), "{hold:?}");
    a.shot_release(&mut bus);
    let release = bus.take();
    let sel = release
        .iter()
        .position(|w| *w == (regs::addr::SEG_SEL, newest))
        .expect("SEG_SEL = newest of the new sequence");
    let arm = release.iter().position(|w| w.0 == regs::addr::CMD_ARM).expect("CMD_ARM");
    assert!(sel < arm, "{release:?}");
    assert_eq!(a.run_state(), RunState::Running);
}

/// RUN in `Stopped { shot: true }` (the user stopped during a screenshot): the recorder stays
/// stopped for the read-back (no RUN, no CMD_ARM), the state is ShotHold, the generation bumps
/// once; the one resume is the release's.
#[test]
fn run_in_a_shot_stop_writes_no_run_and_the_release_resumes_once() {
    let setup = shot_setup();
    let (mut a, mut bus) = (Acquire::new(), fpga());
    a.shot_hold(&mut bus, Some(&setup));
    assert!(a.run_stop(&mut bus, &setup));
    assert_eq!(a.run_state(), RunState::Stopped { shot: true });
    bus.take();
    let g = a.record().gen;
    assert!(!a.run_stop(&mut bus, &setup), "the key resumes");
    let w = bus.take();
    assert!(!w.iter().any(|x| x.0 == regs::addr::RUN || x.0 == regs::addr::CMD_ARM), "{w:?}");
    assert_eq!((a.run_state(), a.record().gen), (RunState::ShotHold, g + 1));
    a.shot_release(&mut bus);
    assert_eq!(bus.take(), writes(crate::start::resume));
    assert_eq!((a.run_state(), a.record().gen), (RunState::Running, g + 2));
}

/// A screenshot save with a RUN/STOP and a pan inside it: the recorder is stopped and its record is
/// the one of the start, so `record().split` is that record's split until a resume arms the new
/// record shape; the shape of the new split is written before that arm.
#[test]
fn a_shot_stop_keeps_the_split_of_the_held_record_until_the_arm() {
    use crate::WriteRegs;
    let (mut a, mut bus, p) = (Acquire::new(), fpga(), port());
    let div = Tb::Us200.ns() as i64 * 1000;
    let taken = Setup { tb: Tb::Us200, h_pos_ps: 5 * div, ..Setup::default() };
    let centred = Setup { h_pos_ps: 0, ..taken };
    assert_ne!(centred.acq().split, taken.acq().split);
    a.set_phase(&mut bus, 0);
    assert!(matches!(a.start(&mut bus, &p, &taken), Outcome::Started));
    let split = a.record().split;
    assert_eq!(i32::from(split), taken.acq().split);
    a.shot_hold(&mut bus, Some(&taken));
    assert!(a.run_stop(&mut bus, &taken));
    assert_eq!(a.run_state(), RunState::Stopped { shot: true });
    bus.take();
    assert!(!a.run_stop(&mut bus, &centred), "the key resumes");
    assert_eq!(a.run_state(), RunState::ShotHold);
    assert_eq!(a.record().split, split, "no arm yet: the FPGA holds the old record");
    assert_eq!(
        bus.take(),
        writes(|b| centred.acq().derive().regs.write(b)),
        "PRE / POST of the new split, no arm"
    );
    assert!(a.run_stop(&mut bus, &centred));
    assert_eq!(a.record().split, split, "stopped again, still no arm");
    a.shot_release(&mut bus);
    assert_eq!(a.run_state(), RunState::Stopped { shot: false });
    assert_eq!(a.record().split, split, "released stopped: the held record's split");
    bus.take();
    assert!(!a.run_stop(&mut bus, &centred));
    assert_eq!(i32::from(a.record().split), centred.acq().split);
    assert_eq!(
        bus.take(),
        writes(crate::start::resume),
        "the shape was written before: the arm alone"
    );
}

/// The release of a screenshot after the RUN/STOP pan resume arms the record shape the key
/// prepared: the new split and the arm come together.
#[test]
fn the_shot_release_arms_the_shape_the_key_prepared_and_the_split_follows() {
    use crate::WriteRegs;
    let (mut a, mut bus, p) = (Acquire::new(), fpga(), port());
    let div = Tb::Us200.ns() as i64 * 1000;
    let taken = Setup { tb: Tb::Us200, h_pos_ps: 5 * div, ..Setup::default() };
    let centred = Setup { h_pos_ps: 0, ..taken };
    a.set_phase(&mut bus, 0);
    assert!(matches!(a.start(&mut bus, &p, &taken), Outcome::Started));
    let split = a.record().split;
    a.shot_hold(&mut bus, Some(&taken));
    assert!(a.run_stop(&mut bus, &taken));
    bus.take();
    assert!(!a.run_stop(&mut bus, &centred));
    assert_eq!(a.record().split, split);
    let prepared = bus.take();
    assert_eq!(prepared, writes(|b| centred.acq().derive().regs.write(b)));
    a.shot_release(&mut bus);
    assert_eq!(bus.take(), writes(crate::start::resume));
    assert_eq!(a.run_state(), RunState::Running);
    assert_eq!(i32::from(a.record().split), centred.acq().split);
}

/// The registers hold the shape a screenshot RUN/STOP wrote: a pan back to the split of the held
/// record before the next resume writes the shape of that split again (no stale shape armed).
#[test]
fn a_resume_after_a_shot_pan_back_rewrites_the_shape_of_the_held_split() {
    use crate::WriteRegs;
    let (mut a, mut bus, p) = (Acquire::new(), fpga(), port());
    let div = Tb::Us200.ns() as i64 * 1000;
    let taken = Setup { tb: Tb::Us200, h_pos_ps: 5 * div, ..Setup::default() };
    let centred = Setup { h_pos_ps: 0, ..taken };
    a.set_phase(&mut bus, 0);
    assert!(matches!(a.start(&mut bus, &p, &taken), Outcome::Started));
    a.shot_hold(&mut bus, Some(&taken));
    assert!(a.run_stop(&mut bus, &taken));
    assert!(!a.run_stop(&mut bus, &centred));
    assert!(a.run_stop(&mut bus, &centred));
    a.shot_release(&mut bus);
    bus.take();
    assert!(!a.run_stop(&mut bus, &taken));
    assert_eq!(i32::from(a.record().split), taken.acq().split);
    assert_eq!(
        bus.take(),
        writes(|b| {
            taken.acq().derive().regs.write(b);
            crate::start::resume(b);
        })
    );
}

/// A segmented sequence held, a segment picked, then RUN/STOP inside a screenshot save writes no
/// SEG_SEL: the segment named is the one picked and shown.
#[test]
fn a_shot_resume_key_keeps_the_picked_segment() {
    let p = port();
    let (mut a, mut bus) = (Acquire::new(), fpga());
    let setup = Setup {
        sweep: scope_core::acq::Sweep::Normal,
        seg_lp: scope_core::setup::SegLp::of_segments(3),
        ..Setup::default()
    };
    a.set_phase(&mut bus, 0);
    assert!(matches!(a.start(&mut bus, &p, &setup), Outcome::Started));
    bus.answer(regs::addr::SEG_COUNT, 8);
    a.shot_hold(&mut bus, Some(&setup));
    assert_eq!(a.run_state(), RunState::ShotHold);
    assert!(a.run_stop(&mut bus, &setup));
    bus.answer(regs::addr::STATUS, regs::status::STOPPED);
    let mut claim = scope_core::readout::test_claim(Holder::Console);
    assert!(a.select_segment(&mut bus, &setup, 2, &mut claim));
    assert_eq!(a.segment_view(&mut bus, &setup).index, 2);
    bus.take();
    assert!(!a.run_stop(&mut bus, &setup));
    assert_eq!(a.run_state(), RunState::ShotHold);
    assert!(!bus.take().iter().any(|w| w.0 == regs::addr::SEG_SEL), "SEG_SEL stays at the pick");
    assert_eq!(a.segment_view(&mut bus, &setup).index, 2, "the segment named is the segment shown");
}

/// The split belongs to the record: a pan of a held record past its range leaves it, so the reads
/// of the record keep its trigger sample, and RUN writes the record shape of the panned h_pos.
#[test]
fn a_held_record_keeps_its_split_over_a_pan_until_run() {
    use crate::WriteRegs;
    let (mut a, mut bus, p) = (Acquire::new(), fpga(), port());
    let div = Tb::Us200.ns() as i64 * 1000;
    let taken = Setup { tb: Tb::Us200, h_pos_ps: 5 * div, ..Setup::default() };
    a.set_phase(&mut bus, 0);
    assert!(matches!(a.start(&mut bus, &p, &taken), Outcome::Started));
    assert!(a.run_stop(&mut bus, &taken));
    let split = a.record().split;
    assert_eq!(i32::from(split), taken.acq().split);
    let centred = Setup { h_pos_ps: 0, ..taken };
    let h_pos_ps = a.pan(&mut stopped_fpga(), &taken, &centred).expect("held");
    let shown = Setup { h_pos_ps, ..taken };
    assert_ne!(shown.acq().split, taken.acq().split, "h_pos left the split of the record");
    assert_eq!(a.record().split, split);
    assert_eq!(shown.record_acq(a.record().split), taken.acq());
    bus.take();
    assert!(!a.run_stop(&mut bus, &shown));
    assert_eq!(i32::from(a.record().split), shown.acq().split);
    assert_eq!(
        bus.take(),
        writes(|b| {
            shown.acq().derive().regs.write(b);
            crate::start::resume(b);
        })
    );
}

/// AC trigger coupling: the FPGA adds the running mean to both thresholds. A band at the edge of
/// the screen stays inside the codes the samples reach at every mean and keeps its width; it
/// follows the mean while the scope runs, by a write only past the dead band.
#[test]
fn a_relative_band_follows_the_running_mean() {
    use scope_core::acq::{MEAN_DEAD_BAND, TrigKind, TrigQual, band_codes};
    let (mut bus, p) = (fpga(), port());
    let setup = |level: i32, band: u8| Setup {
        trig_ac: true,
        trig_level_px: level,
        trig_qual: TrigQual { kind: TrigKind::Window, band, ..TrigQual::EDGE },
        ..Setup::default()
    };
    let set_mean = |a: &mut Acquire, bus: &mut Fpga, mean: i16| {
        bus.answer(regs::addr::TRIG_MEAN_CH1, (mean << 8) as u16);
        a.read_trig_means(bus);
    };
    let level_writes = |bus: &mut Fpga| -> Vec<i16> {
        let rows = [regs::addr::TRIG_HI_CH1, regs::addr::TRIG_LO_CH1];
        bus.take().iter().filter(|w| rows.contains(&w.0)).map(|w| w.1 as i16).collect()
    };
    for (mean, screen, band) in (-100..=100)
        .flat_map(|m| [-100, -50, 0, 50, 100].map(|l| (m, l)))
        .flat_map(|(m, l)| [0, 1, 2, 3].map(|b| (m, l, b)))
    {
        let s = setup(screen - i32::from(mean), band);
        let mut a = Acquire::new();
        a.set_phase(&mut bus, 0);
        // the start before the first mean is read, then the mean
        assert!(matches!(a.start(&mut bus, &p, &s), Outcome::Started));
        let top = a.last_fe().unwrap().top_code();
        let mut rows = level_writes(&mut bus);
        set_mean(&mut a, &mut bus, mean);
        a.follow_trig(&mut bus, &s);
        let moved = level_writes(&mut bus);
        if !moved.is_empty() {
            rows = moved;
        }
        // the next start places the band for the mean at once
        assert!(matches!(a.start(&mut bus, &p, &s), Outcome::Started));
        for r in [rows, level_writes(&mut bus)] {
            let what = (mean, screen, band, top, &r);
            assert_eq!(r[0] - r[1], band_codes(band), "width {what:?}");
            assert!(r[0] + mean <= top && r[1] + mean >= -top, "{what:?}");
        }
    }

    // level 50 at mean 0, band 4 div: no clamp; the mean moves the band's top past the codes
    let s = setup(50, 3);
    let mut a = Acquire::new();
    a.set_phase(&mut bus, 0);
    assert!(matches!(a.start(&mut bus, &p, &s), Outcome::Started));
    assert_eq!(level_writes(&mut bus), [100, 0]);
    set_mean(&mut a, &mut bus, 50);
    a.follow_trig(&mut bus, &s);
    assert_eq!(level_writes(&mut bus), [62, -38]);
    for mean in [50 - MEAN_DEAD_BAND, 50 + MEAN_DEAD_BAND] {
        set_mean(&mut a, &mut bus, mean);
        a.follow_trig(&mut bus, &s);
        assert_eq!(level_writes(&mut bus), [], "inside the dead band");
    }
    // stopped: nothing is written; running again: the band follows
    let shown = s;
    set_mean(&mut a, &mut bus, 20);
    assert!(a.run_stop(&mut bus, &shown));
    a.follow_trig(&mut bus, &shown);
    assert_eq!(level_writes(&mut bus), []);
    assert!(!a.run_stop(&mut bus, &shown));
    a.follow_trig(&mut bus, &shown);
    assert_eq!(level_writes(&mut bus), [92, -8]);
    // a finished Single holds its record: nothing is written
    set_mean(&mut a, &mut bus, 50);
    let single = Setup { sweep: scope_core::acq::Sweep::Single, ..shown };
    bus.answer(regs::addr::STATUS, regs::status::STOPPED);
    a.follow_trig(&mut bus, &single);
    assert_eq!(level_writes(&mut bus), []);
    bus.answer(regs::addr::STATUS, 0);

    // a band clear of the ends, and an absolute one, are never written again
    for s in [setup(0, 1), Setup { trig_ac: false, ..setup(100, 3) }] {
        assert!(matches!(a.start(&mut bus, &p, &s), Outcome::Started));
        bus.take();
        for mean in [-80, 80] {
            set_mean(&mut a, &mut bus, mean);
            a.follow_trig(&mut bus, &s);
            assert_eq!(bus.take(), [], "mean {mean}");
        }
    }
}

#[test]
fn an_ac_edge_level_follows_the_running_mean() {
    use scope_core::acq::Slope;
    let (mut bus, p) = (fpga(), port());
    let set_mean = |a: &mut Acquire, bus: &mut Fpga, mean: i16| {
        bus.answer(regs::addr::TRIG_MEAN_CH1, (mean << 8) as u16);
        a.read_trig_means(bus);
    };
    // the words written since the last call, as (hi, lo)
    let words = |bus: &mut Fpga, now: &mut [i16; 2]| {
        for w in bus.take() {
            match w.0 {
                a if a == regs::addr::TRIG_HI_CH1 => now[0] = w.1 as i16,
                a if a == regs::addr::TRIG_LO_CH1 => now[1] = w.1 as i16,
                _ => {}
            }
        }
    };
    for (slope, level) in [Slope::Rising, Slope::Falling]
        .into_iter()
        .flat_map(|s| [-100, -60, 0, 60, 100].map(|l| (s, l)))
    {
        let s = Setup { trig_ac: true, trig_level_px: level, slope, ..Setup::default() };
        let mut a = Acquire::new();
        a.set_phase(&mut bus, 0);
        // the start before the first mean is read (mean 0), then the mean moves
        assert!(matches!(a.start(&mut bus, &p, &s), Outcome::Started));
        let top = a.last_fe().unwrap().top_code();
        let mut now = [0i16; 2];
        words(&mut bus, &mut now);
        for mean in (-100..=100).chain((-100..=100).rev()) {
            set_mean(&mut a, &mut bus, mean);
            a.follow_trig(&mut bus, &s);
            words(&mut bus, &mut now);
            let what = (slope, level, mean, top, now);
            assert!(now[0] + mean <= top && now[0] + mean >= -top, "hi {what:?}");
            assert!(now[1] + mean <= top && now[1] + mean >= -top, "lo {what:?}");
        }
    }
}

const THRESHOLD_ROWS: [[u8; 2]; 2] = [
    [regs::addr::TRIG_HI_CH1, regs::addr::TRIG_LO_CH1],
    [regs::addr::TRIG_HI_CH2, regs::addr::TRIG_LO_CH2],
];

/// The threshold words `[channel][hi, lo]` after the writes `w` over the state `at`.
fn threshold_words(w: Vec<(u8, u16)>, mut at: [[i16; 2]; 2]) -> [[i16; 2]; 2] {
    for (row, v) in w {
        for (ch, rows) in THRESHOLD_ROWS.iter().enumerate() {
            for (k, a) in rows.iter().enumerate() {
                if *a == row {
                    at[ch][k] = v as i16;
                }
            }
        }
    }
    at
}

type DecodeCase = (&'static str, bool, scope_core::decode::menu::DecodeOptions);

/// Serial decode setups: the name, whether the type is async (no clock lane), the options. I2C and
/// SPI with both lane orders, UART on both inputs.
fn serial_decode_cases() -> [DecodeCase; 6] {
    use scope_core::decode::menu::{self as dm, DecodeOptions, Protocol};
    let lanes = |p, swapped| dm::with_lanes_swapped(dm::with_protocol(dm::DEFAULT, p), swapped);
    let uart =
        |ch2| dm::with_protocol(DecodeOptions { input_ch2: ch2, ..dm::DEFAULT }, Protocol::Uart);
    [
        ("I2C", false, lanes(Protocol::I2c, false)),
        ("I2C swapped", false, lanes(Protocol::I2c, true)),
        ("SPI", false, lanes(Protocol::Spi, false)),
        ("SPI swapped", false, lanes(Protocol::Spi, true)),
        ("UART CH1", true, uart(false)),
        ("UART CH2", true, uart(true)),
    ]
}

/// The rows of both lanes after a mean move are the rows a new start with that mean writes. The
/// FPGA adds the mean of each channel to its own words (the `_thresholds` of the fpga trigger,
/// `mean["b"]` for the clock lane `~source`) and the start writes the one word pair to the clock
/// lane of I2C / SPI (`TrigRegs::write`), so a move that writes only the data lane leaves the clock
/// lane at the old words. Async types have no clock lane: the other channel's rows stay as the
/// start left them.
#[test]
fn a_serial_ac_mean_move_writes_both_lanes_like_a_new_start() {
    use scope_core::acq::{TrigKind, TrigQual};
    use scope_core::decode::menu::PackedOptions;
    use scope_core::serial_rows::{SerialValue, source_ch2};
    let mut moved = 0;
    for (name, async_type, opts) in serial_decode_cases() {
        let data_ch2 = source_ch2(opts);
        let (data, clock) = (usize::from(data_ch2), usize::from(!data_ch2));
        let mean_rows = [regs::addr::TRIG_MEAN_CH1, regs::addr::TRIG_MEAN_CH2];
        for level in [-100, -60, 0, 60, 100] {
            let s = Setup {
                trig_ac: true,
                trig_level_px: level,
                trig_qual: TrigQual { kind: TrigKind::Serial, ..TrigQual::EDGE }
                    .with_serial_value(SerialValue::default()),
                trig_decode: PackedOptions::new(opts),
                ..Setup::default()
            };
            let p = port();
            // a start with the data lane's mean `m`: the model, its bus and the words it wrote
            let start_at = |m: i16| {
                let mut bus = fpga();
                for r in mean_rows {
                    bus.answer(r, (m << 8) as u16);
                }
                let mut a = Acquire::new();
                a.set_phase(&mut bus, 0);
                a.read_trig_means(&mut bus);
                assert!(matches!(a.start(&mut bus, &p, &s), Outcome::Started));
                let rows = threshold_words(bus.take(), [[0; 2]; 2]);
                (a, bus, rows)
            };
            for (m0, m1) in [(0, 60), (0, -60), (0, 100), (0, -100), (60, -60), (-100, 100)] {
                let (mut a, mut bus, before) = start_at(m0);
                for r in mean_rows {
                    bus.answer(r, (m1 << 8) as u16);
                }
                a.read_trig_means(&mut bus);
                a.follow_trig(&mut bus, &s);
                let after = threshold_words(bus.take(), before);
                let fresh = start_at(m1).2;
                let what = (name, level, m0, m1, before, after, fresh);
                if after[data] != before[data] {
                    moved += 1;
                    assert_eq!(after[data], fresh[data], "data lane {what:?}");
                    assert!(async_type || after == fresh, "both lanes {what:?}");
                }
                if async_type {
                    assert_eq!(after[clock], before[clock], "other channel stays {what:?}");
                } else {
                    assert_eq!(after[clock], after[data], "clock lane = data lane {what:?}");
                }
            }
        }
    }
    assert!(moved > 20, "the cases move the thresholds: {moved}");
}

/// A started `Acquire` over a fresh bus whose means of both channels read `means`: it, the bus, the
/// codes `top` and the threshold words the start wrote.
fn start_with_means(s: &Setup, means: [i16; 2]) -> (Acquire, Fpga, i16, [[i16; 2]; 2]) {
    let mut bus = fpga();
    set_means(&mut bus, means);
    let mut a = Acquire::new();
    a.set_phase(&mut bus, 0);
    a.read_trig_means(&mut bus);
    assert!(matches!(a.start(&mut bus, &port(), s), Outcome::Started));
    let top = a.last_fe().unwrap().top_code();
    let words = threshold_words(bus.take(), [[0; 2]; 2]);
    (a, bus, top, words)
}

/// The records of a ripple bring the thresholds together around the level, in the run and in the
/// next start; a slow tall signal, of which a short record shows a part only, does not: its noise
/// would trigger on both edges. A steady height writes nothing.
#[test]
fn the_hysteresis_follows_the_records() {
    use scope_core::measure::{StatsRaw, Update};
    let s = Setup::default();
    let levels = scope_core::meas_stream::SignalLevels {
        n: 4000,
        min: -3,
        max: 3,
        top: 2,
        base: -2,
        rest: None,
        sum: 0,
        sq: 0,
        tone: None,
        rail: scope_core::meas_stream::Rail::HIGHEST,
    };
    // counts per 1 s: a period longer (10 Hz) or shorter (10 kHz) than the record of 10 ms
    let seen = |hz| {
        let stats =
            StatsRaw { events: hz, ticks: if hz == 0 { 0 } else { 125_000_000 }, extremes: None };
        [Update::of(Some(levels), None, None, stats); 2]
    };
    for (hz, words) in [(0, [2, -3]), (10_000, [2, -3]), (10, [0, -12])] {
        let (mut a, mut bus, _, before) = start_with_means(&s, [0; 2]);
        assert_eq!(before[0], [0, -12], "a start without a record");
        a.see_heights(&s, &seen(hz));
        a.follow_trig(&mut bus, &s);
        assert_eq!(threshold_words(bus.take(), before)[0], words, "{hz} Hz");
        a.see_heights(&s, &seen(hz));
        a.follow_trig(&mut bus, &s);
        assert_eq!(threshold_words(bus.take(), [[99; 2]; 2])[0], [99; 2], "{hz} Hz, again");
        assert!(matches!(a.start(&mut bus, &port(), &s), Outcome::Started));
        assert_eq!(threshold_words(bus.take(), before)[0], words, "{hz} Hz, the next start");
    }
}

/// A trace that leaves the screen at one end shows a part of the signal: at a larger V/div the
/// height of that part gives no finer hysteresis, with which the noise of the whole signal would
/// trigger on both edges.
#[test]
fn a_trace_clipped_at_one_end_gives_no_finer_hysteresis_at_a_larger_vdiv() {
    let mut s = Setup::default();
    s.ch[0].range = 7;
    let mut up = s;
    up.ch[0].range = 10;
    let (_, _, top, _) = start_with_means(&s, [0; 2]);
    let top = top as i8;
    for (min, max, words) in
        [(-20, 20, [2, -3]), (top - 40, top, [0, -12]), (-top, 40 - top, [0, -12])]
    {
        let (mut a, mut bus, _, before) = start_with_means(&s, [0; 2]);
        a.see_heights(&s, &seen_record(min, max));
        assert!(matches!(a.start(&mut bus, &port(), &up), Outcome::Started));
        assert_eq!(threshold_words(bus.take(), before)[0], words, "{min} to {max}");
    }
}

/// In Normal sweep a low signal after a tall one gives no record but the forced one: its height
/// counts at once, so that the signal triggers again. A record that no Force asked for lowers
/// nothing alone, nor does one after a start, a stop and resume, or a Force of a stopped scope.
#[test]
fn a_forced_low_record_sets_the_hysteresis_at_once() {
    let s = Setup { sweep: scope_core::acq::Sweep::Normal, ..Setup::default() };
    type Press = fn(&mut Acquire, &mut Fpga, &Setup);
    let cases: [(&str, Press, [i16; 2]); 5] = [
        ("no Force", |_, _, _| {}, [0, -12]),
        ("Force", |a, bus, _| a.force(bus), [2, -3]),
        (
            "Force, then a start",
            |a, bus, s| {
                a.force(bus);
                assert!(matches!(a.start(bus, &port(), s), Outcome::Started));
            },
            [0, -12],
        ),
        (
            "Force, then stop and resume",
            |a, bus, s| {
                a.force(bus);
                assert!(a.run_stop(bus, s));
                assert!(!a.run_stop(bus, s));
            },
            [0, -12],
        ),
        (
            "Force while stopped, then resume",
            |a, bus, s| {
                assert!(a.run_stop(bus, s));
                a.force(bus);
                assert!(!a.run_stop(bus, s));
            },
            [0, -12],
        ),
    ];
    for (name, press, words) in cases {
        let (mut a, mut bus, _, before) = start_with_means(&s, [0; 2]);
        for _ in 0..4 {
            a.see_heights(&s, &seen_record(-50, 50));
            a.follow_trig(&mut bus, &s);
        }
        press(&mut a, &mut bus, &s);
        a.see_heights(&s, &seen_record(-3, 3));
        a.follow_trig(&mut bus, &s);
        assert_eq!(threshold_words(bus.take(), before)[0], words, "{name}");
    }
}

/// The measured values of a record from code `min` to code `max` on both channels, without a count.
fn seen_record(min: i8, max: i8) -> [Option<scope_core::measure::Update>; 2] {
    use scope_core::measure::{StatsRaw, Update};
    let levels = scope_core::meas_stream::SignalLevels {
        n: 4000,
        min,
        max,
        top: max,
        base: min,
        rest: None,
        sum: 0,
        sq: 0,
        tone: None,
        rail: scope_core::meas_stream::Rail::HIGHEST,
    };
    [Update::of(Some(levels), None, None, StatsRaw { events: 0, ticks: 0, extremes: None }); 2]
}

fn set_means(bus: &mut Fpga, means: [i16; 2]) {
    for (row, m) in [regs::addr::TRIG_MEAN_CH1, regs::addr::TRIG_MEAN_CH2].into_iter().zip(means) {
        bus.answer(row, (m << 8) as u16);
    }
}

/// Each channel's own words plus its own mean stay inside the codes, hi above lo, with I2C / SPI in
/// AC: the FPGA adds each lane's own mean to its words (`_thresholds` of the fpga trigger), so the
/// clock lane's words are clamped with the clock channel's mean, not the data lane's. Swept over
/// levels and the pairs of means, at the start and after a mean move of either channel alone (the
/// clock channel's move alone writes its rows). With equal means both lanes carry the words of
/// `levels_within` (the one level); UART (async) writes its input only, and DC ignores the means.
#[test]
fn a_serial_ac_words_with_each_channels_mean_stay_in_the_codes() {
    use scope_core::acq::{MEAN_DEAD_BAND, TrigKind, TrigQual};
    use scope_core::decode::menu::PackedOptions;
    use scope_core::serial_rows::{SerialValue, source_ch2};
    let levels = (-100..=100).step_by(20).chain([-127, -110, 110, 127]);
    let mean_pairs: Vec<[i16; 2]> = [-110, -100, -60, 0, 60, 100, 110]
        .iter()
        .flat_map(|&a| [-110, -60, 0, 60, 110].map(|b| [a, b]))
        .collect();
    let mut checked = 0;
    for (name, async_type, opts) in serial_decode_cases() {
        let data = usize::from(source_ch2(opts));
        for (ac, level) in
            [true, false].into_iter().flat_map(|a| levels.clone().map(move |l| (a, l)))
        {
            let s = Setup {
                trig_ac: ac,
                trig_level_px: level,
                trig_qual: TrigQual { kind: TrigKind::Serial, ..TrigQual::EDGE }
                    .with_serial_value(SerialValue::default()),
                trig_decode: PackedOptions::new(opts),
                ..Setup::default()
            };
            for m0 in [[0, 0], [60, -60]] {
                for &m1 in &mean_pairs {
                    let (mut a, mut bus, top, before) = start_with_means(&s, m0);
                    set_means(&mut bus, m1);
                    a.read_trig_means(&mut bus);
                    a.follow_trig(&mut bus, &s);
                    let after = threshold_words(bus.take(), before);
                    let fresh = start_with_means(&s, m1).3;
                    let what = (name, ac, level, m0, m1, top, before, after, fresh);
                    for (words, means) in [(before, m0), (fresh, m1)] {
                        for ch in (0..2).filter(|&ch| !async_type || ch == data) {
                            let [hi, lo] = words[ch];
                            let m = if ac { means[ch] } else { 0 };
                            // DC places the level as set (no mean): not clamped to the codes
                            assert!(hi >= lo, "order ch{ch} {what:?}");
                            assert!(
                                !ac || (hi + m <= top && lo + m >= -top),
                                "codes ch{ch} {what:?}"
                            );
                            checked += 1;
                        }
                    }
                    if async_type {
                        assert_eq!(fresh[1 - data], [0; 2], "async: other rows untouched {what:?}");
                    } else if m1[0] == m1[1] || !ac {
                        // equal means (or DC): the one level, the same words on both lanes
                        let t = s.trig().levels_within(
                            s.trig_channel(),
                            top,
                            if ac { m1[0] } else { 0 },
                        );
                        assert_eq!([fresh[0], fresh[1]], [t; 2], "equal means {what:?}");
                    }
                    for ch in (0..2).filter(|&ch| !async_type || ch == data) {
                        // a move within the dead band keeps the old rows: still near the codes
                        let [hi, lo] = after[ch];
                        let m = if ac { m1[ch] } else { 0 };
                        let near =
                            hi + m <= top + MEAN_DEAD_BAND && lo + m >= -top - MEAN_DEAD_BAND;
                        assert!(!ac || (near && hi >= lo), "after the move ch{ch} {what:?}");
                        assert!(after == before || after[ch] == fresh[ch], "moved rows {what:?}");
                    }
                }
            }
        }
    }
    assert!(checked > 5000, "{checked}");
}

/// An edge trigger with a wanted level of the other channel, in AC: that channel's words are the
/// level line placed for its own mean, at the start and after its mean alone moved, and stay inside
/// the codes. Without a wanted level no word of the other channel is written.
#[test]
fn the_qualifier_words_follow_the_mean_of_the_other_channel() {
    use scope_core::acq::{OtherLevel, TrigQual};
    use scope_core::channel::ChannelId;
    let mut moved = 0;
    for (source, level) in [ChannelId::Ch1, ChannelId::Ch2]
        .into_iter()
        .flat_map(|c| [-120, -110, 0, 110, 120].map(|l| (c, l)))
    {
        let other = source.other().index();
        for (wanted, mean) in [OtherLevel::High, OtherLevel::Low, OtherLevel::Any]
            .into_iter()
            .flat_map(|w| [-110, -60, 60, 110].map(|m| (w, m)))
        {
            let s = Setup {
                trig_source: source,
                trig_ac: true,
                trig_level_px: level,
                trig_qual: TrigQual { other: wanted, ..TrigQual::EDGE },
                ..Setup::default()
            };
            let mut means = [0; 2];
            let (mut a, mut bus, top, before) = start_with_means(&s, means);
            means[other] = mean;
            set_means(&mut bus, means);
            a.read_trig_means(&mut bus);
            a.follow_trig(&mut bus, &s);
            let after = threshold_words(bus.take(), before);
            let what = (source, level, wanted, mean, top, before, after);
            assert_eq!(after[source.index()], before[source.index()], "source {what:?}");
            if wanted == OtherLevel::Any {
                assert_eq!([before[other], after[other]], [[0; 2]; 2], "not used {what:?}");
                continue;
            }
            assert_eq!(before[other], before[source.index()], "equal means {what:?}");
            let trig = s.trig();
            assert_eq!(
                after[other],
                trig.levels_within(source.other(), top, mean),
                "placed {what:?}"
            );
            assert_eq!(after, start_with_means(&s, means).3, "as a new start {what:?}");
            let [hi, lo] = after[other];
            assert!(hi >= lo && hi + mean <= top && lo + mean >= -top, "codes {what:?}");
            moved += u32::from(after != before);
        }
    }
    assert!(moved > 10, "the moves write the words: {moved}");
}

/// A port whose clock is set by the test (ms = stamp).
struct Timed {
    port: Port,
    ms: core::cell::Cell<u32>,
}

impl ScanHost for Timed {
    fn poll(&self) {}
    fn kick(&self) {}
    fn stamp(&self) -> u32 {
        self.ms.get()
    }
    fn ms_since(&self, t0: u32) -> u32 {
        self.ms.get() - t0
    }
    fn log(&self, _n: u32, _entry: u32, _ms: u32) {}
}

impl StartPort for Timed {
    fn cal(&self, bw_limit: [bool; 2]) -> Option<Cal> {
        self.port.cal(bw_limit)
    }
    fn stored(&self, key: PhaseKey) -> Stored {
        self.port.stored(key)
    }
    fn readout(&self) -> &ReadOut {
        &self.port.readout
    }
    fn host(&self) -> &dyn ScanHost {
        self
    }
    fn adc_down(&self) -> Option<BoardAdcDown> {
        None
    }
}

/// A user's Single after a change of the position records the input at its new place, not on the
/// way there: no CMD_ARM and no trigger event before the analog side has settled, then the trigger
/// of the setup and CMD_ARM; a take that waits goes on. Without a change the start arms, and so
/// does a knob in a running Auto. A STOP inside the wait does not lose the trigger of the setup.
#[test]
fn a_start_from_stop_arms_when_the_changed_analog_side_has_settled() {
    let t = Timed { port: port(), ms: 0.into() };
    let (mut a, mut bus) = (Acquire::new(), fpga());
    a.set_phase(&mut bus, 0);
    let auto = Setup::default();
    let mut single = Setup { sweep: scope_core::acq::Sweep::Single, ..auto };
    let start = |a: &mut Acquire, bus: &mut Fpga, s: &Setup| {
        bus.take();
        assert!(matches!(a.start(bus, &t, s), Outcome::Started));
        bus.take()
    };
    let arms = |w: &[(u8, u16)]| w.iter().any(|w| w.0 == regs::addr::CMD_ARM);
    let kind = |w: &[(u8, u16)]| w.iter().rfind(|w| w.0 == regs::addr::TRIG_TYPE).map(|w| w.1);
    assert!(arms(&start(&mut a, &mut bus, &auto)));
    t.ms.set(1000);
    a.arm_settled(&mut bus, &t, false);
    assert!(!a.is_settling());
    assert!(arms(&start(&mut a, &mut bus, &single)), "same analog words");
    single.ch[1].pos += 20;
    let moved_auto = Setup { sweep: auto.sweep, ..single };
    assert!(arms(&start(&mut a, &mut bus, &moved_auto)), "a running Auto follows the knob");
    // the same position, but the input still moves from the knob
    t.ms.set(1100);
    assert!(!arms(&start(&mut a, &mut bus, &single)), "Single right after the knob");
    t.ms.set(1249);
    a.arm_settled(&mut bus, &t, false);
    assert!(!arms(&bus.take()));
    t.ms.set(1250);
    a.arm_settled(&mut bus, &t, false);
    assert!(arms(&bus.take()) && !a.is_settling());
    t.ms.set(2000);
    single.ch[1].pos += 20;
    let w = start(&mut a, &mut bus, &single);
    assert!(!arms(&w) && a.is_settling());
    assert_eq!(kind(&w), Some(7), "no signal event");
    t.ms.set(2200);
    a.arm_settled(&mut bus, &t, false);
    assert_eq!(bus.take(), []);
    // STOP and RUN inside the wait: still no trigger event
    a.run_stop(&mut bus, &single);
    assert!(!a.is_settling());
    a.run_stop(&mut bus, &single);
    assert!(a.is_settling() && kind(&bus.take()).is_none());
    let _waiting = t.port.readout.claim(Holder::Screen).unwrap();
    t.ms.set(2250);
    a.arm_settled(&mut bus, &t, false);
    assert_eq!(
        bus.take(),
        [
            (regs::addr::TRIG_SWEEP, 2),
            (regs::addr::TRIG_TYPE, 0),
            (regs::addr::CMD_ARM, 0),
            (regs::addr::CMD_TAKE, 1)
        ]
    );
    assert!(!a.is_settling());
}

/// Up / Down on a stopped record: the picture takes the time base, the record stays, and the next
/// start shows the acquisition at its own time base again. A running record takes no view.
#[test]
fn a_held_record_is_looked_at_closer_until_the_next_start() {
    use scope_core::setup::display_window;
    let (mut a, mut bus, p) = (Acquire::new(), fpga(), port());
    let taken =
        Setup { tb: Tb::Ms2, depth: scope_core::acq::Depth::K32, h_pos_ps: 0, ..Setup::default() };
    a.set_phase(&mut bus, 0);
    assert!(matches!(a.start(&mut bus, &p, &taken), Outcome::Started));
    assert!(!a.view(&mut bus, &taken, Tb::Us10), "running");
    assert!(!a.run_stop(&mut bus, &taken), "the stop waits for the whole record");
    assert!(a.view(&mut bus, &taken, Tb::Us10), "the record that the stop waits for");
    assert!(a.view(&mut bus, &taken, Tb::Ms2));
    a.finish_stop(&mut bus, &taken, true, 0);
    let (mut held, whole) = (stopped_fpga(), a.record());
    assert!(!a.view(&mut held, &taken, Tb::Ms5), "slower than the record");
    assert!(!a.view(&mut held, &taken, Tb::Ns5), "more than 20 points per sample");
    assert_eq!(a.record(), whole);
    assert!(a.view(&mut held, &taken, Tb::Us10));
    let closer = a.record();
    assert_eq!((closer.view, closer.split), (Some(Tb::Us10), whole.split));
    assert_ne!(closer.gen, whole.gen, "the traces are taken again");
    let (near, all) = (display_window(&taken, &closer), display_window(&taken, &whole));
    assert!(near.span() * 100 < all.span(), "{near:?} {all:?}");
    assert!(a.view(&mut held, &taken, Tb::Us10));
    assert_eq!(a.record(), closer, "the same view again changes nothing");
    assert!(a.view(&mut held, &taken, Tb::Ms2));
    assert_eq!(display_window(&taken, &a.record()), all);
    assert!(a.view(&mut held, &taken, Tb::Us10));
    assert!(matches!(a.start(&mut bus, &p, &taken), Outcome::Started));
    assert_eq!(a.record().view, None);
}
