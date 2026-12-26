//! ---- UI frame lists (fpga/verify/v3stim/v3/ui_*.lst + <list>_<n>.rgb565 expected frames)
//! ----------------------- The fw's own display functions (glass::display::write_palette /
//! upload_all / upload_band, spans::FrameUpload::pass, glass::shot_stream::capture) run on a
//! recording bus that writes the replay list text; the expected frame of every `L` capture =
//! glass::compose::Layers::row over the overlay words the bus holds (overlay_ptr model: The
//! register
//! map row 0x03, the stream wraps 19199 -> 0). truth UIFRAME / UISHOT judge the replayed LCD pins /
//! read-back against these files. The frame itself is a screen-like test pattern (the ui crate
//! depends on fpgamap, so the product main screen is not reachable from here): all 13 palette codes
//! in a status strip, a menu strip, a boxed block, two cursor lines, the rest key.
use crate::Bus;
use crate::glass::readback::Waiter;
use crate::glass::{
    self, BAND_BYTES, BAND_ROWS, BandFrame, FRAME_WORDS, HEIGHT, WIDTH, compose, display,
    shot_stream,
};
use crate::regs::addr;
use crate::spans::FrameUpload;
use scope_core::spans::{EMPTY, SPAN_COLS, Span};
use scope_core::timebase::Tb;
use std::cell::RefCell;
use std::rc::Rc;

/// Longest simulated settle before the first window (fw SETTLE_MS = 100 ms; the RTL holds the
/// composite within one LCD frame, tb_chip.v 'shot ready within one LCD frame'): ops stay
/// within the wall-time bound of a test run.
const SETTLE_US_MAX: u32 = 40_000;
type Log = Rc<RefCell<Vec<String>>>;

/// The recording bus: writes -> `W rr vvvv`, the first 0x64 read after a 0x60 strobe -> `Q`,
/// consecutive 0x63 pops -> `N`.
struct UiBus {
    log: Log,
    words: Vec<u16>,
    ptr: usize,
    pops: usize,
    ready_reads: Option<u32>,
}

impl UiBus {
    fn new(log: Log) -> Self {
        UiBus { log, words: vec![0; FRAME_WORDS], ptr: 0, pops: 0, ready_reads: None }
    }
    fn flush_pops(&mut self) {
        if self.pops > 0 {
            self.log.borrow_mut().push(format!("N {:02x} {}", addr::SHOT_FIFO, self.pops));
            self.pops = 0;
        }
    }
}

impl Bus for UiBus {
    fn write_raw(&mut self, reg: u8, value: u16) {
        self.flush_pops();
        match reg {
            addr::OVERLAY_PTR => self.ptr = value as usize,
            addr::OVERLAY_DATA => {
                assert!(self.ptr < FRAME_WORDS, "overlay_ptr past the stream");
                self.words[self.ptr] = value;
                self.ptr = (self.ptr + 1) % FRAME_WORDS;
            }
            addr::SHOT_STROBE => self.ready_reads = Some(0),
            _ => {}
        }
        self.log.borrow_mut().push(format!("W {reg:02x} {value:04x}"));
    }
    fn read_raw(&mut self, reg: u8) -> u16 {
        if reg == addr::SHOT_FIFO {
            self.pops += 1;
            return 0;
        }
        self.flush_pops();
        if reg == addr::SHOT_READY {
            // the fw loop: a 0 first (the stale done gone), then ready; the replay polls once for
            // the ready
            // before the first strobe and after a ready no request is open: not in the log
            let Some(reads) = &mut self.ready_reads else { return 1 };
            *reads += 1;
            if *reads == 1 {
                self.log.borrow_mut().push(format!(
                    "Q {:02x} ffff {}",
                    addr::SHOT_READY,
                    glass::readback::READY_TIMEOUT_US
                ));
                return 0;
            }
            self.ready_reads = None;
            return 1;
        }
        0
    }
}

/// One band of the test frame (the fw's `BandFrame` seam; `ui::Frame` is the product
/// implementation).
struct TestFrame {
    bytes: [u8; BAND_BYTES],
    band: usize,
}

impl BandFrame for TestFrame {
    fn begin(&mut self, band: usize) {
        self.band = band;
        self.bytes.fill(0);
    }
    fn band(&self) -> usize {
        self.band
    }
    fn words(&self) -> impl Iterator<Item = u16> + '_ {
        self.bytes.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes([b[0], b[1]]))
    }
    fn code(&self, x: usize, y: usize) -> u8 {
        let p = (y - self.band * BAND_ROWS) * WIDTH + x;
        (self.bytes[p / 2] >> (4 * (p % 2))) & 0xF
    }
}

/// Overlay code of the test screen at (x, y); `alt` = the changed band of the second capture.
fn pattern(x: usize, y: usize, alt: bool) -> u8 {
    if alt {
        return if (x + y) % 6 < 3 { 15 } else { 1 + (x / 40 % 2) as u8 };
    }
    let edge = |lo: usize, hi: usize, v: usize| v == lo || v == hi;
    if y < 16 {
        3 + ((x / 6 + y / 4) % 13) as u8 // status strip: every palette code
    } else if y >= 224 {
        if (x / 5 + y) % 3 == 0 { 1 } else { 2 } // menu strip
    } else if x >= 312 {
        1 + (y / 8 % 2) as u8 // side strip
    } else if (100..140).contains(&x) && (60..80).contains(&y) {
        if edge(100, 139, x) || edge(60, 79, y) { 1 } else { 2 } // boxed block
    } else if x == 200 && (19..=219).contains(&y) {
        glass::CODE_CH1 // cursor lines
    } else if y == 150 && (20..60).contains(&x) {
        glass::CODE_CH2
    } else {
        0
    }
}

fn draw(f: &mut TestFrame, alt: bool) {
    for y in f.band * BAND_ROWS..(f.band + 1) * BAND_ROWS {
        for x in 0..WIDTH {
            let (p, c) = ((y - f.band * BAND_ROWS) * WIDTH + x, pattern(x, y, alt));
            let b = &mut f.bytes[p / 2];
            *b = if p % 2 == 0 { (*b & 0xF0) | c } else { (*b & 0x0F) | c << 4 };
        }
    }
}

struct Sess {
    bus: UiBus,
    log: Log,
    frames: Vec<Vec<u16>>,
}

impl Sess {
    fn new() -> Self {
        let log: Log = Rc::new(RefCell::new(Vec::new()));
        Sess { bus: UiBus::new(log.clone()), log, frames: Vec::new() }
    }
    fn op(&self, s: impl Into<String>) {
        self.log.borrow_mut().push(s.into());
    }
    /// The palette, a settle, then the whole screen through `upload_all`.
    fn boot_screen(&mut self) {
        display::write_palette(&mut self.bus);
        self.op("D 200");
        let mut f = TestFrame { bytes: [0; BAND_BYTES], band: 0 };
        display::upload_all(&mut self.bus, &mut f, &mut |f| draw(f, false));
    }
    /// `L 198000` + the expected frame of the overlay words now held.
    fn capture(&mut self, layers: &compose::Layers) {
        self.op("L 198000");
        let mut out = Vec::with_capacity(WIDTH * HEIGHT);
        let mut row = [0u16; WIDTH];
        for y in 0..HEIGHT {
            let w = &self.bus.words;
            let code =
                |x: usize| (w[(y * WIDTH + x) / 4] >> (4 * ((y * WIDTH + x) % 4)) & 0xF) as u8;
            layers.row(y, code, &mut row);
            out.extend_from_slice(&row);
        }
        self.frames.push(out);
    }
    fn finish(self) -> (Vec<String>, Vec<Vec<u16>>) {
        (self.log.borrow().clone(), self.frames)
    }
}

pub type UiList = (&'static str, Vec<String>, Vec<Vec<u16>>);

pub fn lists() -> Vec<UiList> {
    let empty = [[EMPTY; SPAN_COLS]; 2];
    let bare = compose::Layers { spans: &empty, refs: compose::NO_REFS, lane2: None };
    // ui_full: palette + full overlay -> capture 0; one changed band (upload_band) and a write run
    // across word 19199 -> 0
    // -> capture 1
    let mut s = Sess::new();
    s.boot_screen();
    s.op("D 17000");
    s.capture(&bare);
    let mut f = TestFrame { bytes: [0; BAND_BYTES], band: 5 };
    f.begin(5);
    draw(&mut f, true);
    display::upload_band(&mut s.bus, &f);
    s.bus.set_ptr(crate::regs::OVERLAY_PTR, (FRAME_WORDS - 4) as u16);
    for w in [0x2F1E, 0x3C4D, 0x5A6B, 0x7988, 0xA1B2, 0xC3D4, 0xE5F6, 0x0789u16] {
        s.bus.push(crate::regs::OVERLAY_DATA, w);
    }
    s.op("D 17000");
    s.capture(&bare);
    let (ops, frames) = s.finish();
    let full = ("ui_full", ops, frames);
    // ui_trace: the screen, then spans on lanes 0..2 over columns 25..299 (FrameUpload::pass =
    // span_ptr, 902 span_data
    // words, cmd_span_swap) -> capture
    let mut s = Sess::new();
    s.boot_screen();
    let mut fu = FrameUpload::new();
    fu.start();
    {
        let (fr, l2) = fu.cur_with_lane2().expect("no frame owed");
        let sp =
            |base: i32, half: i32| Span { top: (base + half) as i8, bottom: (base - half) as i8 };
        for c in 25..SPAN_COLS {
            let c = c as i32;
            fr[0][c as usize] = sp((c * 3) % 90 - 45, 4);
            fr[1][c as usize] = sp((c * 5) % 120 - 60, 3);
            l2[c as usize] = sp(60 - (c * 2) % 100, 2);
        }
    }
    fu.finished(true);
    assert!(fu.pass(&mut s.bus, true).uploaded);
    s.op("D 17000");
    let layers = compose::Layers {
        spans: fu.shown(),
        refs: compose::NO_REFS,
        lane2: Some(fu.shown_lane2()),
    };
    s.capture(&layers);
    let (ops, frames) = s.finish();
    let trace = ("ui_trace", ops, frames);
    // ui_shot: the screen, then the fw's screenshot capture (settle, 40 windows of 1920 pixels)
    // and an LCD capture of the same picture; truth UISHOT compares the 76800 popped words with
    // the LCD pins
    struct Null(Rc<RefCell<Vec<String>>>);
    impl Waiter for Null {
        fn wait_us(&mut self, us: u32) {
            if us >= 1000 {
                self.0.borrow_mut().push(format!("D {}", us.min(SETTLE_US_MAX)));
            }
        }
        fn kick(&mut self) {}
    }
    impl shot_stream::Port for Null {
        fn send(&mut self, _: &[u8]) -> bool {
            true
        }
    }
    let mut s = Sess::new();
    s.boot_screen();
    s.op("D 17000");
    let mut port = Null(s.log.clone());
    shot_stream::capture(&mut s.bus, &mut port).expect("capture");
    s.bus.flush_pops();
    s.capture(&bare);
    let (ops, frames) = s.finish();
    let shot = ("ui_shot", ops, frames);
    vec![full, trace, shot, boot_full(), xy()]
}

/// ui_xy (truth UIFRAME, XYDOTS): the screen, start() with the XY view on (K4 DUAL, one record
/// longer than a ramp
/// period), the empty span frame the fw shows in XY, two display frames, a capture. '# ramp bofs
/// 64': CH2 = CH1 + 64
/// codes, so exchanged axes show. The expected frame file holds the screen without the dots;
/// the truth script adds them (docs/38-render.md
/// section 1) from the list's own rows.
fn xy() -> UiList {
    use crate::start::start;
    use scope_core::setup::Setup;
    let cal = scope_core::fe::Cal::parse(crate::test_record::TABLE).unwrap();
    let setup = Tb::ALL
        .into_iter()
        .map(|tb| Setup { tb, xy: true, depth: scope_core::acq::Depth::K4, ..Setup::default() })
        .find(|s| {
            !s.acq().derive().regs.interleave
                && (150..=2048).contains(&s.acq().derive().regs.sample_div)
        })
        .expect("a record of more than one ramp period");
    let mut s = Sess::new();
    s.op("# ramp bofs 64");
    s.boot_screen();
    start(&mut s.bus, &cal, &setup);
    assert!(s.log.borrow().iter().any(|l| l == "W d0 0001"), "xy_on");
    let mut fu = FrameUpload::new();
    fu.start();
    fu.cur_with_lane2().expect("no frame owed");
    fu.finished(false);
    fu.pass(&mut s.bus, true);
    s.op("D 45000");
    let empty = [[EMPTY; SPAN_COLS]; 2];
    s.capture(&compose::Layers { spans: &empty, refs: compose::NO_REFS, lane2: None });
    let (ops, frames) = s.finish();
    ("ui_xy", ops, frames)
}

/// Capture phase the fw's boot scan ends on in the host harness (host_harness `Harness::boot_bare`
/// log: the last two
/// writes, 0xB0 = 0x0010, 0xB1 = 0x0001 = phase::apply(16); the host FPGA gives the scan no
/// record). The replay has no scan:
/// its phase scan would read the RTL's own records, which a fixed list cannot follow.
const BOOT_PHASE: u8 = 16;
/// Ramp, poll and image reads, ref layer, generator off, start rows, first redraw, one take, one
/// span upload with
/// swap, two LCD frames; then one take every `BOOT_TAKE_MS` up to `BOOT_END_MS` of simulated time.
const BOOT_TAKE_MS: u32 = 20;
const BOOT_END_MS: u32 = 500;
/// Simulated time of the first take's READY wait (boot_full.log of the base replay: 6133.7 us, the
/// pre-trigger fill included).
const TAKE_READY_US: u32 = 6_134;
/// The same for every later take (72.7 us: the memory kept filling during the wait before it).
const NEXT_TAKE_READY_US: u32 = 73;

/// (the list, simulated ms the ops add up to, the number of takes)
pub fn boot_full_with_time() -> (UiList, u32, usize) {
    use crate::regs::{BUILD, FPGA_READY, IMAGE_ID, IMAGE_KIND, MAP_REV};
    use crate::start::start;
    use crate::window;
    use scope_core::setup::Setup;
    use scope_core::window::Window;
    // the host drive's record
    let cal = scope_core::fe::Cal::parse(crate::test_record::TABLE).unwrap();
    let setup = Setup::default();
    let mut s = Sess::new();
    let mut us: u64 = 0;
    s.op("A ramp");
    // main.rs boot: boot_ready_wait (0x49), load_image (Loaded::read: 0x49, 0xBE, 0x04, 0x06,
    // 0x05), ref_io.image_loaded
    // (scope_image = the same five reads, then refwave::clear), GenOff (scope_check reads,
    // gen::off),
    // engine.start (Loaded::read once more)
    let image_reads = |s: &Sess| {
        for r in [FPGA_READY, IMAGE_ID, MAP_REV, BUILD, IMAGE_KIND] {
            s.op(format!("R {:02x}", r.addr()));
        }
    };
    s.op(format!("R {:02x}", FPGA_READY.addr()));
    image_reads(&s);
    image_reads(&s);
    crate::refwave::clear(&mut s.bus);
    image_reads(&s);
    crate::gen::off(&mut s.bus, &cal.gen_off);
    image_reads(&s);
    start(&mut s.bus, &cal, &setup);
    crate::phase::apply(&mut s.bus, BOOT_PHASE);
    let disp = scope_core::window::take_window(&Window::at(&setup.acq(), setup.h_pos_ps));
    let take = |s: &mut Sess| {
        window::write(&mut s.bus, &disp, setup.place(&crate::tests::started(&setup)));
        s.op(format!("T {}", disp.words(setup.place(&crate::tests::started(&setup)).fmt)));
    };
    // main_pass redraw: palette, settle, the whole screen
    s.boot_screen();
    us += 200;
    take(&mut s);
    us += u64::from(TAKE_READY_US);
    // the first take run's span upload and swap
    let mut fu = FrameUpload::new();
    fu.start();
    {
        let (fr, l2) = fu.cur_with_lane2().expect("no frame owed");
        let sp =
            |base: i32, half: i32| Span { top: (base + half) as i8, bottom: (base - half) as i8 };
        for c in 25..SPAN_COLS {
            let c = c as i32;
            fr[0][c as usize] = sp((c * 3) % 90 - 45, 4);
            fr[1][c as usize] = sp((c * 5) % 120 - 60, 3);
            l2[c as usize] = sp(60 - (c * 2) % 100, 2);
        }
    }
    fu.finished(true);
    assert!(fu.pass(&mut s.bus, true).uploaded);
    s.op("D 17000");
    us += 17_000;
    let layers = compose::Layers {
        spans: fu.shown(),
        refs: compose::NO_REFS,
        lane2: Some(fu.shown_lane2()),
    };
    s.capture(&layers);
    us += 198_000 * 154_084 / 1_000_000; // pixel clocks x 154.084 ns, in us (replay L)
    // the ramp runs on; one take every BOOT_TAKE_MS (window rows, take, release, then the rest of
    // the period)
    let mut takes = 1;
    while us / 1000 + u64::from(BOOT_TAKE_MS) <= u64::from(BOOT_END_MS) {
        take(&mut s);
        s.op(format!("D {}", (BOOT_TAKE_MS * 1000 - NEXT_TAKE_READY_US).max(1000)));
        us += u64::from(BOOT_TAKE_MS) * 1000;
        takes += 1;
    }
    let (ops, frames) = s.finish();
    (("boot_full", ops, frames), (us / 1000) as u32, takes)
}

fn boot_full() -> UiList {
    boot_full_with_time().0
}

/// The ui_* lists and their expected frames are checked in; a stale one fails, `V3STIM_WRITE=1`
/// rewrites.
#[test]
fn v3stim_ui_lists() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fpga/verify/v3stim/v3");
    let write = std::env::var_os("V3STIM_WRITE").is_some();
    for (name, ops, frames) in lists() {
        let text = format!(
            "# v3stim {name} (v3 map, fpgamap tests.rs ui_lists; V3STIM_WRITE=1 rewrites)\n{}\n",
            ops.join("\n")
        );
        let mut files = vec![(format!("{name}.lst"), text.into_bytes())];
        for (n, fr) in frames.iter().enumerate() {
            // expected frames: RGB565 big-endian, row-major, 320 x 240
            files.push((
                format!("{name}_{n}.rgb565"),
                fr.iter().flat_map(|w| w.to_be_bytes()).collect(),
            ));
        }
        for (file, bytes) in files {
            let path = dir.join(&file);
            if write {
                std::fs::write(&path, &bytes).unwrap();
            } else {
                assert!(
                    std::fs::read(&path).unwrap_or_default() == bytes,
                    "{file} stale: V3STIM_WRITE=1"
                );
            }
        }
    }
}

/// boot_full.lst adds up to BOOT_END_MS of simulated time (the ops' own waits: D, the take's READY
/// wait, the LCD capture) and
/// holds one take at the first redraw plus one every 20 ms after the first captured frame.
#[test]
fn boot_full_list_time_and_takes() {
    let ((_, ops, _), ms, takes) = boot_full_with_time();
    assert!((480..=500).contains(&ms), "boot_full: {ms} ms simulated");
    assert_eq!(takes, 23, "boot_full takes");
    // the takes counted are the takes in the list (the lines the FPGA replays)
    assert_eq!(ops.iter().filter(|l| l.starts_with("T ")).count(), takes, "T lines of boot_full");
}
