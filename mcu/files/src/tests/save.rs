//! Host tests of the screenshot save (files::shot) and the reference slot save / load (files::refs)
//! on the RAM drive of tests/mod.rs (refused lends, no drive) and fpga-model register files.
use super::{NoWait, Ram, file, ram, readout, without};
use crate::refs::{RefIo, TakeRunView};
use crate::shot::ShotIo;
use crate::{FileName, FileResult, LEND_DEADLINE_MS, Outcome, SECTOR};
use fat::Volume;
use fpgamap::glass::shot::{FILE_BYTES, Shot};
use fpgamap::regs::addr::{SHOT_ADDR_HI, SHOT_ADDR_LO, SHOT_FIFO, SHOT_READY, SHOT_STROBE};
use scope_core::channel::ChannelId;
use scope_core::ref_shown::{Missing, RefSaved};
use scope_core::refwave::{COLS, SLOTS};
use scope_core::setup::Setup;
use scope_core::spans::{SPAN_COLS, Span};
use scope_core::user::{Setting, UserSettings};
extern crate std;
use std::vec::Vec;

// ---- screenshot ---------------------------------------------------------------------------------

/// The glass read-back as fpgamap::glass::readback::read_window drives it (protocol in that
/// module's doc): the 0x60 strobe requests the window at 0x61 | 0x62 << 16; the first 0x64 read
/// after it is 0 (the stale "done" gone), then 1; 0x63 pops the window's words in order. Pixel p =
/// `pixel(p)`.
#[derive(Default)]
pub(super) struct Glass {
    start: usize,
    popped: usize,
    ready_reads: u32,
}

fn pixel(p: usize) -> u16 {
    (p as u32).wrapping_mul(40503) as u16 ^ (p >> 7) as u16
}

impl fpga_model::Behaviour for Glass {
    fn write(&mut self, reg: u8, _: u16, w: &fpga_model::Written) {
        if reg == SHOT_STROBE {
            self.start = w.or(SHOT_ADDR_LO, 0) as usize | (w.or(SHOT_ADDR_HI, 0) as usize) << 16;
            self.popped = 0;
            self.ready_reads = 0;
        }
    }
    fn read(&mut self, reg: u8, _: &fpga_model::Written) -> Option<u16> {
        if reg == SHOT_READY {
            self.ready_reads += 1;
            return Some(u16::from(self.ready_reads > 1));
        }
        (reg == SHOT_FIFO).then(|| {
            self.popped += 1;
            pixel(self.start + self.popped - 1)
        })
    }
}

pub(super) type GlassBus = fpga_model::RegFile<Glass>;

/// The BMP fpgamap::glass::shot builds from the same read-back (Shot::fill per cluster, cut to
/// FILE_BYTES).
fn bmp() -> Vec<u8> {
    let mut b = GlassBus::with(Glass::default());
    let mut shot = Shot::new();
    shot.start(0);
    let mut out = Vec::new();
    for n in 0..FILE_BYTES.div_ceil(SECTOR) {
        let mut s = [0u8; fat::SECTOR];
        shot.fill(&mut b, n, &mut s, &mut NoWait).unwrap();
        out.extend_from_slice(&s);
    }
    out.truncate(FILE_BYTES as usize);
    out
}

fn run_shot(
    io: &mut ShotIo,
    b: &mut GlassBus,
    d: &mut Ram,
    mut ms: u32,
    step_ms: u32,
) -> (Outcome, u32) {
    for _ in 0..10_000 {
        if let Some(o) = io.poll(b, ms, &mut NoWait, d) {
            assert!(!io.active());
            return (o, ms);
        }
        ms += step_ms;
    }
    panic!("the shot never answered");
}

/// Every free cluster taken: files of halving length until one cluster does not fit.
pub(super) fn fill_up(d: &mut Ram) {
    let v = Volume::mount(d).unwrap();
    let mut s = [0u8; fat::SECTOR];
    let (mut len, mut i) = (16u32 << 20, 0);
    while len >= SECTOR {
        match v.create_len(d, &mut s, "", &std::format!("FILL{i}.BIN"), len) {
            Ok(_) => i += 1,
            Err(_) => len /= 2,
        }
    }
}

#[test]
fn shot_writes_the_fpgamap_bmp() {
    let (mut b, mut d, mut io) = (GlassBus::with(Glass::default()), ram(), ShotIo::new());
    without(&mut d, "IMAGE2.BMP");
    assert!(io.request(1, readout()));
    assert!(io.active());
    let (o, _) = run_shot(&mut io, &mut b, &mut d, 0, 10);
    assert_eq!((o.note, o.name), (FileResult::Saved, FileName::Image(1)));
    let f = file(&mut d, "IMAGE2.BMP").unwrap();
    // the header as bytes, independent of Shot::fill: 320 x 240, bottom-up, 16 bit, 565 masks
    let header: [u8; 66] = [
        b'B', b'M', 0x42, 0x58, 0x02, 0, 0, 0, 0, 0, 0x42, 0, 0,
        0, // file 153666 B, pixels at 66
        0x28, 0, 0, 0, 0x40, 0x01, 0, 0, 0xF0, 0, 0, 0, 1, 0, 0x10,
        0, // 40 B info, 320, 240, 1 plane, 16 bit
        3, 0, 0, 0, 0, 0x58, 0x02, 0, 0x13, 0x0B, 0, 0, 0x13, 0x0B, 0,
        0, // BITFIELDS, 153600 B, 72 dpi
        0, 0, 0, 0, 0, 0, 0, 0, // no palette
        0x00, 0xF8, 0, 0, 0xE0, 0x07, 0, 0, 0x1F, 0, 0, 0, // red, green, blue masks
    ];
    assert_eq!(&f[..66], &header[..]);
    assert!(f == bmp(), "the file = Shot::fill of the read-back");
    assert!(d.changed >= 2, "UNIT ATTENTION on create and at the end");
    // a second shot rewrites the file in place
    assert!(io.request(1, readout()));
    assert_eq!(run_shot(&mut io, &mut b, &mut d, 0, 10).0.note, FileResult::Saved);
    assert!(file(&mut d, "IMAGE2.BMP").unwrap() == bmp());
}

#[test]
fn shot_lend_refused_past_the_deadline_is_busy() {
    let (mut b, mut d, mut io) = (GlassBus::with(Glass::default()), ram(), ShotIo::new());
    let image = d.d.clone();
    d.refuse = true;
    assert!(io.request(0, readout()));
    let (o, ms) = run_shot(&mut io, &mut b, &mut d, 0, 100);
    assert_eq!((o.note, o.name), (FileResult::Busy, FileName::Image(0)));
    assert_eq!(ms, LEND_DEADLINE_MS);
    assert!(d.d == image, "no lend, no write");
}

#[test]
fn shot_no_drive_exists_full() {
    let ro = readout();
    let (mut b, mut d, mut io) = (GlassBus::with(Glass::default()), ram(), ShotIo::new());
    d.present = false;
    assert!(io.request(9, ro)); // past image8: IMAGE8.BMP
    let (o, _) = run_shot(&mut io, &mut b, &mut d, 0, 10);
    assert_eq!((o.note, o.name.text(&mut [0; 12])), (FileResult::NoDrive, "IMAGE8.BMP"));
    d.present = true;
    without(&mut d, "IMAGE4.BMP");
    let v = Volume::mount(&mut d).unwrap();
    let mut s = [0u8; fat::SECTOR];
    v.mkdir(&mut d, &mut s, "", "IMAGE4.BMP").unwrap();
    assert!(io.request(3, ro));
    let (o, _) = run_shot(&mut io, &mut b, &mut d, 0, 10);
    assert_eq!((o.note, o.name), (FileResult::Exists, FileName::Image(3)));
    without(&mut d, "IMAGE5.BMP");
    fill_up(&mut d);
    let image = d.d.clone();
    assert!(io.request(4, ro));
    assert_eq!(run_shot(&mut io, &mut b, &mut d, 0, 10).0.note, FileResult::Full);
    assert!(d.d == image, "nothing written");
}

// ---- reference slots ----------------------------------------------------------------------------

/// A take loop as fpgamap::take_run::TakeRunner shows it to a Save (refs.rs `impl TakeRunView for
/// TakeRunner`: no frame owed, the setup of the newest finished run, the shown spans).
struct Run {
    settled: bool,
    setup: Option<Setup>,
    spans: [[Span; SPAN_COLS]; 2],
}

impl TakeRunView for Run {
    fn settled(&self) -> bool {
        self.settled
    }
    fn setup(&self) -> Option<&Setup> {
        self.setup.as_ref()
    }
    fn picture_tb(&self) -> Option<scope_core::timebase::Tb> {
        self.setup.map(|s| s.tb)
    }
    fn trace(&self, ch: ChannelId) -> &[Span] {
        &self.spans[ch as usize]
    }
    fn tips(&self) -> &[Span] {
        &[]
    }
    fn spectrum(
        &self,
        _: ChannelId,
    ) -> Option<(scope_core::fft::Source, scope_core::refwave::SpectrumView)> {
        None
    }
    fn view_key(&self) -> fpgamap::take_run::ViewKey {
        fpgamap::take_run::ViewKey::default()
    }
}

fn run_of(setup: &Setup) -> Run {
    let mut spans = [[Span { top: 0, bottom: 0 }; SPAN_COLS]; 2];
    for (c, s) in spans[0].iter_mut().enumerate() {
        *s = Span { top: (c % 50) as i8, bottom: -((c % 40) as i8) };
    }
    Run { settled: true, setup: Some(*setup), spans }
}

/// The v3 image of this map (fpgamap acquire_tests.rs `fpga`): scope_image true, REF rows writable.
fn ref_fpga() -> fpga_model::RegFile<fpga_model::Answers> {
    use fpgamap::regs;
    fpga_model::RegFile::with(fpga_model::Answers::new(&[
        (regs::addr::FPGA_READY, 1),
        (regs::addr::IMAGE_ID, regs::IMAGE_ID_V3),
        (regs::addr::MAP_REV, regs::MAP_REV_V3),
        (regs::addr::IMAGE_KIND, regs::image_kind::PRODUCT_WORD),
    ]))
}

fn ref_io(d: &mut Ram) -> RefIo {
    let mut io = RefIo::new();
    let mut buf = [0u8; fat::SECTOR];
    io.open(d, &mut buf);
    io
}

/// The words of `slot` read back from NREF.BIN by a RefIo opened afresh (None: empty slot).
pub(super) fn slot_words(d: &mut Ram, slot: usize) -> Option<Vec<u16>> {
    let mut words: fpgamap::take_run::RefWords = [[0u16; COLS]; SLOTS];
    let refs = ref_io(d).ref_words_into_arena(1 << slot, &mut words, d).unwrap();
    refs[slot].map(|w| w.to_vec())
}

#[test]
fn ref_save_to_a_slot_and_load_back() {
    let (mut d, mut f) = (ram(), ref_fpga());
    let mut io = ref_io(&mut d);
    let mut u = UserSettings::new();
    u.set(Setting::RefSlot, 2);
    let setup = Setup::default();
    let run = run_of(&setup);
    assert!(io.request_save(&u, 0, readout()));
    assert!(io.save_waiting());
    // a finished frame is on its way to the screen: the save waits
    let busy = Run { settled: false, ..run_of(&setup) };
    assert_eq!(io.poll_save(&busy, Some(&setup), &u, 5, &mut d, &mut f).map(|e| e.note), None);
    let end = io.poll_save(&run, Some(&setup), &u, 10, &mut d, &mut f).expect("the save ended");
    assert_eq!(end.note, RefSaved::Shown);
    end.menu.expect("the saved slot is shown").apply(&mut u);
    assert!(!io.save_waiting());
    assert_eq!(io.shown().mask(), 1 << 2, "the recall path shows the saved slot");
    let info = io.shown().info(2).unwrap();
    assert_eq!((info.source, info.range, info.tb), (0, setup.ch[0].range, setup.tb));
    assert_eq!(u.get(Setting::RefDisplay), 1, "the menu value = the mask bit");
    let want: Vec<u16> =
        run.spans[0].iter().take(COLS).map(|&s| scope_core::refwave::word(s)).collect();
    assert_eq!(slot_words(&mut d, 2), Some(want), "the slot read back = the spans' words");
    assert_eq!(slot_words(&mut d, 1), None, "another slot stays empty");
}

#[test]
fn ref_save_no_drive_busy_no_wave() {
    let setup = Setup::default();
    let run = run_of(&setup);
    let u = UserSettings::new();
    // no drive: no store at open
    let (mut d, mut f) = (ram(), ref_fpga());
    d.present = false;
    let mut io = ref_io(&mut d);
    assert!(io.request_save(&u, 0, readout()));
    assert_eq!(
        io.poll_save(&run, Some(&setup), &u, 0, &mut d, &mut f).map(|e| e.note),
        Some(RefSaved::Missing(Missing::NoDrive))
    );
    // a host transfer holds the block: next pass until SAVE_WAIT_MS (1000 ms), then "USB busy",
    // nothing written
    d.present = true;
    let mut io = ref_io(&mut d);
    let image = d.d.clone();
    d.refuse = true;
    assert!(io.request_save(&u, 0, readout()));
    assert_eq!(io.poll_save(&run, Some(&setup), &u, 999, &mut d, &mut f).map(|e| e.note), None);
    assert_eq!(
        io.poll_save(&run, Some(&setup), &u, 1000, &mut d, &mut f).map(|e| e.note),
        Some(RefSaved::Missing(Missing::UsbBusy))
    );
    assert!(d.d == image);
    d.refuse = false;
    assert_eq!(slot_words(&mut d, 0), None);
    // the source channel is off: "No wave"
    let mut other = setup;
    other.ch[0].on = false;
    assert!(io.request_save(&u, 0, readout()));
    assert_eq!(
        io.poll_save(&run, Some(&other), &u, 0, &mut d, &mut f).map(|e| e.note),
        Some(RefSaved::NoWave)
    );
    // the frame does not reach the screen within SAVE_WAIT_MS: "No wave"
    assert!(io.request_save(&u, 0, readout()));
    let busy = Run { settled: false, ..run_of(&setup) };
    assert_eq!(
        io.poll_save(&busy, Some(&setup), &u, 1000, &mut d, &mut f).map(|e| e.note),
        Some(RefSaved::NoWave)
    );
    assert_eq!(slot_words(&mut d, 0), None);
}

/// Source and Probe as they were when Save was pressed: a change while the save waits does not
/// reach the record.
#[test]
fn ref_save_keeps_the_source_and_probe_of_the_press() {
    let (mut d, mut f) = (ram(), ref_fpga());
    let mut io = ref_io(&mut d);
    let mut u = UserSettings::new();
    u.set(Setting::RefSource, 0);
    u.set(Setting::Ch1Probe, 1);
    let mut setup = Setup::default();
    setup.ch[1].on = true;
    assert!(io.request_save(&u, 0, readout()));
    u.set(Setting::RefSource, 1);
    u.set(Setting::Ch1Probe, 0);
    let end =
        io.poll_save(&run_of(&setup), Some(&setup), &u, 5, &mut d, &mut f).expect("the save ended");
    assert_eq!(end.note, RefSaved::Shown);
    let (saved, _) = io.query(&mut d).slots[0].expect("a record");
    assert_eq!((saved.source, saved.probe), (0, 1));
}

/// The trace on the screen is saved with the range and time base it was taken with, also when the
/// running setup is another one and no run of it finished yet (Normal sweep without a trigger).
#[test]
fn ref_save_takes_the_shown_trace_with_its_own_setup() {
    let (mut d, mut f) = (ram(), ref_fpga());
    let mut io = ref_io(&mut d);
    let u = UserSettings::new();
    let shown = Setup::default();
    let running = Setup { tb: shown.tb.slower(1), ..shown };
    assert!(io.request_save(&u, 0, readout()));
    let end = io.poll_save(&run_of(&shown), Some(&running), &u, 5, &mut d, &mut f);
    assert_eq!(end.expect("the save ended").note, RefSaved::Shown);
    let (saved, _) = io.query(&mut d).slots[0].expect("a record");
    assert_eq!((saved.tb, saved.range), (shown.tb, shown.ch[0].range));
}

/// Nothing on the screen (XY, cleared, no run finished yet): "No wave", nothing written.
#[test]
fn ref_save_without_a_shown_trace_is_no_wave() {
    let setup = Setup::default();
    let u = UserSettings::new();
    let empty = [[scope_core::spans::EMPTY; SPAN_COLS]; 2];
    let none = Run { setup: None, ..run_of(&setup) };
    for run in [none, Run { spans: empty, ..run_of(&setup) }] {
        let (mut d, mut f) = (ram(), ref_fpga());
        let mut io = ref_io(&mut d);
        assert!(io.request_save(&u, 0, readout()));
        let end = io.poll_save(&run, Some(&setup), &u, 5, &mut d, &mut f);
        assert_eq!(end.expect("the save ended").note, RefSaved::NoWave);
        assert_eq!(slot_words(&mut d, 0), None);
    }
}

/// The RefSave claim is taken by someone else: the save is refused with a word for the user and
/// nothing waits.
#[test]
fn ref_save_without_the_read_out_claim_is_refused() {
    let mut d = ram();
    let mut io = ref_io(&mut d);
    let arbiter = readout();
    let other = arbiter.claim(scope_core::readout::Holder::RefSave).expect("free");
    let u = UserSettings::new();
    let taken = io.request_save(&u, 0, arbiter);
    assert!(!io.save_waiting(), "no save waits without the claim");
    assert!(!taken, "the caller shows a note");
    drop(other);
    assert!(io.request_save(&u, 0, arbiter));
    assert!(io.request_save(&u, 1, arbiter), "a second press keeps the claim");
    assert!(io.save_waiting());
}

/// A refused lend at ms = u32::MAX, u32::MAX - 1 and 0 (the stored ms + 1 is 0 / MAX / 1) ends
/// after LEND_DEADLINE_MS, not at once; the struct stays 4 bytes. (u32::MAX is kept as ms 0: the
/// deadline is 1 ms late.)
#[test]
fn the_lend_deadline_holds_at_the_counter_wrap() {
    use crate::{LendDeadline, NotLent};
    assert_eq!(core::mem::size_of::<LendDeadline>(), 4);
    for first in [u32::MAX, u32::MAX - 1, 0, 1, u32::MAX / 2] {
        let mut dl = LendDeadline::new();
        let refused = |dl: &mut LendDeadline, ms: u32| dl.settle(Err::<(), _>(NotLent::Busy), ms);
        assert_eq!(refused(&mut dl, first), Err(false), "first = {first}: not at once");
        assert_eq!(refused(&mut dl, first.wrapping_add(1)), Err(false), "first = {first}");
        assert_eq!(
            refused(&mut dl, first.wrapping_add(LEND_DEADLINE_MS - 1)),
            Err(false),
            "first = {first}"
        );
        assert_eq!(
            refused(&mut dl, first.wrapping_add(LEND_DEADLINE_MS + 1)),
            Err(true),
            "first = {first}"
        );
        // the deadline restarted: a new refusal series
        assert_eq!(
            refused(&mut dl, first.wrapping_add(LEND_DEADLINE_MS + 2)),
            Err(false),
            "first = {first}"
        );
    }
}

// ---- a drive that is there but holds no volume --------------------------------------------------

/// Every save says that the drive cannot be used, not that there is none, and writes nothing.
#[test]
fn unmountable_drive_is_not_called_no_drive() {
    let mut d = ram();
    d.d.fill(0);
    let (mut shot, mut glass) = (ShotIo::new(), GlassBus::with(Glass::default()));
    assert!(shot.request(0, readout()));
    let (o, _) = run_shot(&mut shot, &mut glass, &mut d, 0, 10);
    assert_eq!(super::save_fields(&o), "IMAGE1.BMP Drive not usable ms 0");

    struct Text;
    impl crate::Source for Text {
        fn len(&mut self) -> u32 {
            1
        }
        fn fill(&mut self, _: u32, _: &mut fat::Sector) -> usize {
            panic!("no file is open")
        }
    }
    let mut save = crate::FileSave::new(FileName::Wave(0));
    save.begin(FileName::Wave(0), 0);
    save.open();
    let crate::Pass::End { note, len } = save.poll(&mut d, 20, &mut Text) else {
        panic!("the save goes on")
    };
    let o = save.outcome(note, 20, crate::SaveTail::Bytes(len));
    assert_eq!(super::save_fields(&o), "WAVE1.CSV Drive not usable ms 20 bytes 0");

    let mut log = crate::log::LogWriter::new();
    log.start("LOG1.CSV").unwrap();
    let crate::log::LogPass::End { note, written } = log.poll(&mut d, 0) else {
        panic!("the log goes on")
    };
    let o = Outcome::new(note, FileName::Log(0), 0, 0, crate::SaveTail::Bytes(written));
    assert_eq!(super::save_fields(&o), "LOG1.CSV Drive not usable ms 0 bytes 0");
    assert!(d.d.iter().all(|b| *b == 0), "nothing written");
}
