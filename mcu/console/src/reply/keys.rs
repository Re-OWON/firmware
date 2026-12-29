//! Replies of keys and acquisition control: `KEY`, `KEY HOLD`, `ACQ`, `MEAS?`, `FFT`, `SETUP?`,
//! `AUTO?`.
use super::fields::{record, record_fields};
use super::line;
use super::names::write_event;
use super::raw::{self, words};
use crate::{Line, ReplyText, reply_lit};
use core::fmt::{self, Write};
use fpgamap::image::ImageId;
use scope_core::autoset::Seen;
use scope_core::fft::{Peak, RunPeak};
use scope_core::hold::MaskCounts;
use scope_core::ref_shown::Missing;
use scope_core::refwave::Info;
use scope_core::setup::Setup;
use scope_core::slow_str;
use scope_core::timebase::Tb;
use ui::menu::{Event, SegShown};

/// `KEY <name> Cancel(SelfCal)`: the key cancelled a running Self-cal.
pub fn key_cancel(name: &str) -> impl ReplyText + '_ {
    line(move |out| {
        let _ = write!(out, "KEY {name} Cancel(SelfCal)");
    })
}

/// `KEY <name> HOLD <ms> started|refused`.
pub fn key_hold(name: &str, hold_ms: u32, started: bool) -> impl ReplyText + '_ {
    line(move |out| {
        let _ = write!(
            out,
            "KEY {} HOLD {} {}",
            name,
            hold_ms,
            if started { "started" } else { "refused" }
        );
    })
}

/// What the `KEY` reply says after the event.
pub enum KeyNote {
    None,
    /// The press only woke the backlight.
    Wake,
}

impl KeyNote {
    fn write(self, out: &mut Line) -> fmt::Result {
        let words = match self {
            KeyNote::None => return Ok(()),
            KeyNote::Wake => slow_str!(" Wake"),
        };
        out.write_str(words)
    }
}

/// `KEY <name> <menu event><note>` (event = the `ui::menu::Event` text, or `done` = `RunStop` /
/// `Autoset` (`app::command::KeyReply::done`) for a key the app handled outside the menu, `` =
/// none).
pub fn key<'a>(name: &'a str, event: Event, done: &'a str, note: KeyNote) -> impl ReplyText + 'a {
    line(move |out| {
        let _ = write!(out, "KEY {name} ");
        if done.is_empty() || event != Event::Ignored {
            let _ = write_event(out, event);
        } else {
            let _ = out.write_str(done);
        }
        let _ = note.write(out);
    })
}

/// How a `GEN` command ended (fw acquire set_gen: `Ok(Some(regs))`, `Ok(None)`, `Err(image id)`; id
/// 0 = no master).
pub enum GenOutcome {
    On {
        band_word: u16,
        band_ref: u16,
        gain: u16,
        phase: u64,
    },
    Off,
    NoMaster,
    NotClean {
        id: u16,
    },
    /// An arbitrary-wave file load runs; a setting that only writes settings waits (nothing
    /// written).
    Busy,
}

/// `GEN on band <hex4> ref <n> gain <n> phase <hex12>`, `GEN off`, `GEN no master`,
/// `GEN not clean image <hex4>`, `GEN busy`.
pub fn gen(o: GenOutcome) -> impl ReplyText {
    move |out: &mut Line| match o {
        GenOutcome::On { band_word, band_ref, gain, phase } => out.say(line(move |out| {
            let _ = write!(
                out,
                "GEN on band {:04x} ref {} gain {} phase {:012x}",
                u32::from(band_word),
                u32::from(band_ref),
                u32::from(gain),
                phase
            );
        })),
        GenOutcome::Off => out.say(reply_lit(lit!(b"GEN off"))),
        GenOutcome::NoMaster => out.say(reply_lit(lit!(b"GEN no master"))),
        GenOutcome::NotClean { id } => out.say(line(move |out| {
            let _ = write!(out, "GEN not clean image {:04x}", u32::from(id));
        })),
        GenOutcome::Busy => out.say(reply_lit(lit!(b"GEN busy"))),
    }
}

/// `NOTE <tag|-> <text|->` (`tag` empty = none).
pub fn note<'a>(tag: &'a str, text: Option<&'a str>) -> impl ReplyText + 'a {
    line(move |out| {
        let _ =
            write!(out, "NOTE {} {}", if tag.is_empty() { "-" } else { tag }, text.unwrap_or("-"));
    })
}

/// `FOCUS <CH1|CH2|HOR|TRIG|CURSOR|FFT>`.
pub fn focus(name: &str) -> impl ReplyText + '_ {
    line(move |out| {
        let _ = write!(out, "FOCUS {name}");
    })
}

/// `GENUI?`: the GEN page's own state (`ui::gen_screen::GenUiState`):
/// `GENUI sel <row> alt <bits> sc <first row> dg <digit per Field, comma-separated>`
/// `md <hex byte x4> nt <note|->` (`dg` in `Field` order Freq .. HighZ; `nt` last: the note has
/// spaces, it runs to the line end).
pub fn gen_ui(st: &ui::gen_screen::GenUiState) -> impl ReplyText + '_ {
    line(move |out| {
        let _ = write!(
            out,
            "GENUI sel {} alt {} sc {} dg ",
            u32::from(st.sel),
            u32::from(st.alt),
            u32::from(st.scroll)
        );
        for (i, d) in st.digit.iter().enumerate() {
            let _ = write!(out, "{}{}", if i == 0 { "" } else { "," }, i32::from(*d));
        }
        let m = st.mdig;
        let _ = write!(
            out,
            " md {:02x},{:02x},{:02x},{:02x} nt {}",
            u32::from(m[0]),
            u32::from(m[1]),
            u32::from(m[2]),
            u32::from(m[3]),
            match st.note.text() {
                "" => "-",
                t => t,
            }
        );
    })
}

/// How an `ACQ` start ended (fw acquire::Outcome).
pub enum AcqOutcome {
    Started { tb: Tb },
    NoCal,
    NotClean { id: u16, map_rev: u16 },
}

pub fn acq(o: AcqOutcome) -> impl ReplyText {
    move |out: &mut Line| match o {
        AcqOutcome::Started { tb } => out.say(line(move |out| {
            let _ = write!(out, "ACQ started tb {}", u32::from(tb as u8));
        })),
        AcqOutcome::NoCal => out.say(reply_lit(lit!(b"ACQ ERR calibration record"))),
        AcqOutcome::NotClean { id, map_rev } => out.say(line(move |out| {
            let _ = write!(
                out,
                "ACQ ERR image id {:04x} map_rev {}",
                u32::from(id),
                u32::from(map_rev)
            );
        })),
    }
}

/// `MEAS? ..` with the report text `report` writes (scope_core::measure::report: no line end).
pub fn meas_report<'a>(report: impl FnOnce(&mut Line) -> fmt::Result + 'a) -> impl ReplyText + 'a {
    line(move |out| {
        let _ = report(out);
    })
}

/// `MEAS ERR channel off or no step yet`.
pub fn meas_channel_off() -> impl ReplyText {
    reply_lit(lit!(b"MEAS ERR channel off or no step yet"))
}

/// `MEAS ERR no clean-image acquisition`.
pub fn meas_no_acq() -> impl ReplyText {
    reply_lit(lit!(b"MEAS ERR no clean-image acquisition"))
}

/// `FFT on|off`.
pub fn fft(on: bool) -> impl ReplyText {
    line(move |out| {
        let _ = write!(out, "FFT {}", if on { "on" } else { "off" });
    })
}

/// `FFT on view`.
pub fn fft_view() -> impl ReplyText {
    reply_lit(lit!(b"FFT on view"))
}

/// What `SETUP?` appends to the user setup: the rest of what the scope page's chrome draws (the
/// sample rate / trigger delay / volts-per-div slots), so the host render (`uirender --scope`)
/// matches a unit at any setting.
pub struct SetupMore<'a> {
    /// The Trigger Coupling menu value is AC.
    pub trig_ac: bool,
    /// The Math option index (chan_math::MATH_OPTIONS).
    pub math: u8,
    /// Probe factor per channel (1 / 10).
    pub probe: [u16; 2],
    /// The overlay state the scope page draws outside the plot area (the rest of what
    /// `uirender --scope` needs).
    pub overlay: SetupOverlay<'a>,
}

/// The overlay inputs of `ui::screen::draw` that live in the user settings, plus the decode job's
/// idle reason.
pub struct SetupOverlay<'a> {
    /// `UserSettings::decode` (`decode::menu::DecodeOptions::pack`).
    pub decode: u16,
    /// `DECODE?`'s `why` word of the job (`-|off|hold|nosetup|peak|inputoff|rate`,
    /// decode::job::Idle::tag).
    pub decode_why: &'a str,
    /// `UserSettings::show` (0 Off, 1 On, 2 Stats, 3 All) and `measures` (chosen types, bit k =
    /// type k) and the measure source.
    pub show: u8,
    pub measures: u32,
    pub measure_source: u8,
    /// The Counter menu value is On.
    pub counter: bool,
    /// Cursor type and active (Setting::CursorType / CursorActive).
    pub cursor: [u8; 2],
    /// `ui::cursor::Cursors` rows A, B then columns a, b (screen pixels).
    pub cursor_pos: [i32; 4],
    /// Measure Trend on.
    pub trend: bool,
    /// The HOR page 3 Segments choice (`UserSettings::seg_choice`).
    pub seg: u8,
}

record_fields! {
/// What `SETUP2?` reads back, the rest of the scope page's overlay inputs (a second query: the
/// `SETUP?` line is at LINE_CAP). The rows are the record's words (reply/fields.rs); the text form
/// is `SETUP2 <key> <value> ..`, `-` = None, the FFT view `off` or `on` and its numbers, the reason
/// of `missing` its `Debug` name.
pub struct Setup2 {
    /// The FFT view the label draws, None = off.
    pub fft: Option<FftView> => "fft",
    /// The shown REF slots R1..R4, None = not shown.
    pub refs: [Option<Info>; 4] => "r1" "r2" "r3" "r4",
    /// The last Display On that found nothing: (slot, why).
    pub missing: Option<(u8, Missing)> => "miss",
    /// Hold = Mask runs (the readout "Mask failed/tested" shows).
    pub mask: bool => "mask",
    /// Invert per channel.
    pub invert: [u8; 2] => "inv",
    /// The Hold option index (hold::HOLD_OPTIONS).
    pub hold: u8 => "hold",
    /// The Refresh setting (`UserSettings::get`).
    pub refresh: u8 => "rfr",
    pub held: Held => "ui",
    /// The Mask readout (failed, tested), None = not running.
    pub mask_counts: Option<MaskCounts> => "mres",
    /// The last finished FFT run's peak.
    pub fft_peak: Option<RunPeak> => "pk",
    /// The peak of each CH1+CH2 trace.
    pub fft_lanes: [Option<Peak>; 2] => "ln1" "ln2",
    /// The counter (trigger channel it measured, frequency in mHz; None = '-').
    pub counter: (usize, Option<u64>) => "cf",
}
}

record_fields! {
/// The FFT view as option numbers.
pub struct FftView {
    /// `Source::option` 0..3.
    pub source: u16,
    /// 0 Rect, 1 Hann, 2 Flat top.
    pub window: u16,
    /// `Size` code 0..4.
    pub size: u16,
    pub zoom: u16,
    pub start_bin: u16,
}
}

record_fields! {
/// What is up over / on the scope page besides the readouts the other fields carry (all false / 0 =
/// the closed page `uirender --scope` draws).
#[derive(Clone, Copy, Default)]
pub struct Held {
    /// A menu level is open (`Menu::is_open`: bar, boxes, confirm question).
    pub menu: bool,
    /// The Type list popup is open (`Menu::list_open`).
    pub list: bool,
    /// The segment readout "Seg k/N" / "k/N +t" is drawn (`readouts::seg_line`).
    pub seg: bool,
    /// The panel over the lower right: 0 none, 1 About, 2 FPGA image mismatch.
    pub overlay: u8,
    /// The running Self-cal's panel (`menu::selfcal_running`).
    pub selfcal: bool,
    /// The note line is up (`note::Note::text`).
    pub note: bool,
}
}

/// `SETUP2?` as the raw record `%SETUP2 <has> <words>` of the table `Setup2`.
pub fn setup2(s: &Setup2) -> impl ReplyText + '_ {
    record::<_, 34, 0>("SETUP2", s)
}

record_fields! {
/// What `SETUP3?` reads back, the detail of the held states `SETUP2?` flags (each is its default
/// while the state is not up). The rows are the record's words (reply/fields.rs); the text form is
/// `SETUP3 <key> <value> ..`, `-` = None, the note texts quoted with `"` and `\` escaped by a
/// backslash.
pub struct Setup3<'a> {
    /// `ui::menu::Menu::path_code`.
    pub path: [u8; 6] => "mp",
    /// The menu's uptime (the System menu's "Turned on" item).
    pub on_ms: u64 => "on",
    /// `Menu::segments`.
    pub seg: SegShown => "sg",
    /// The About panel, None = not up.
    pub about: Option<AboutPanel<'a>> => "ab",
    /// The FPGA image panel, None = not up.
    pub image: Option<ImagePanel> => "im",
    /// The note line (error tone, text), None = no note.
    pub note: Option<(bool, &'a str)> => "nt",
    /// The slot (0..3) of the item whose confirm prompt "Again?" is up, None = none.
    pub armed: Option<u8> => "ar",
    /// The item-box note (`ui::menu::Act::code` of the item's act, text), None = none.
    pub item_note: Option<(u8, &'a str)> => "bx",
    /// The image kind the image panel shows, None = not read or no panel.
    pub image_kind: Option<u16> => "im+",
}
}

record_fields! {
/// The About panel.
pub struct AboutPanel<'a> {
    pub serial: &'a str,
    pub firmware: &'a str,
    pub image_id: u16,
    /// (map_rev, build) of a v3 image.
    pub v3: Option<(u16, u16)>,
    pub on_ms: u64,
}
}

record_fields! {
/// The FPGA image panel (`ui::fpga_image::ImageNote`; its kind is the last row of `Setup3`).
pub struct ImagePanel {
    pub missing: bool,
    pub ready: u16,
    pub id: u16,
    pub map_rev: u16,
    /// The (id, map_rev) this app expects.
    pub expect: ImageId,
}
}

record_fields!(impl ImageId {
    id: u16,
    map_rev: u16,
});

record_fields!(impl SegShown {
    count: u8,
    max: u8,
    held: bool,
    finished: u8,
    k: u8,
    ts_clocks: u64,
});

/// `SETUP3?` as the raw record `%SETUP3 <serial> <fw> <note> <box note> <has> <words>` of the table
/// `Setup3` (the texts first, so a text ending in blanks is not at the line end). A control byte of
/// a text is sent as `?` (Rec::text), so the record stays one line.
pub fn setup3<'a>(s: &'a Setup3<'a>) -> impl ReplyText + 'a {
    record::<_, 30, 4>("SETUP3", s)
}

/// `SETUP?` as the raw record (console reply::raw) `%SETUP <why> <tb> <running> <sweep> <trig
/// 0-based> <lv> <ch1 on range pos> <ch2 on range pos> <depth> <hpos ps lo hi> <slope> <xy> <mode>
/// <tac> <math> <cpl1> <cpl2> <probe1> <probe2> <dec> <show> <meas> <msrc> <cnt> <cur type active>
/// <cur A B a b> <trend> <seg>` (`why` a string token, the enums as their variant index: fpgamap
/// Sweep / Depth / Slope / AcqMode / Coupling). The host decoder rebuilds the text `SETUP tb <n>
/// running <true|false> sweep <Auto|..> trig <1-based> lv <px> ch1 <on|off> r<range> p<pos> ch2 ..
/// depth <K4|..> hpos <ps> slope <Rising|Falling> xy <0|1> mode <Sample|..> tac <0|1> math <n> cpl1
/// <Dc|Ac|Gnd> cpl2 .. probe1 <n> probe2 <n> dec <n> why <w> show <n> meas <n> msrc <n> cnt <0|1>
/// cur <type> <active> <A> <B> <a> <b> trend <0|1> seg <n>`.
pub fn setup<'a>(s: &'a Setup, running: bool, more: &'a SetupMore) -> impl ReplyText + 'a {
    let o = &more.overlay;
    let [c1, c2] = &s.ch;
    let p = &o.cursor_pos;
    let w = words![
        s.tb as u8,
        running,
        s.sweep.wire_code(),
        s.trig_source.index() as u32,
        s.trig_level_px,
        c1.on,
        c1.range,
        c1.pos,
        c2.on,
        c2.range,
        c2.pos,
        s.depth.wire_code(),
        s.h_pos_ps as u32,
        (s.h_pos_ps >> 32) as u32,
        s.slope.wire_code(),
        s.xy,
        s.mode.wire_code(),
        more.trig_ac,
        more.math,
        c1.coupling.wire_code(),
        c2.coupling.wire_code(),
        more.probe[0],
        more.probe[1],
        o.decode,
        o.show,
        o.measures,
        o.measure_source,
        o.counter,
        o.cursor[0],
        o.cursor[1],
        p[0],
        p[1],
        p[2],
        p[3],
        o.trend,
        o.seg,
    ];
    raw::rec("SETUP", move |r| {
        r.tok(o.decode_why);
        r.ws(&w);
    })
}

/// What `SLOT?` reads of one slot: `U` a saved setting, `E` empty, `?` unreadable (no drive, USB
/// busy, read error).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotState {
    Used,
    Empty,
    Unknown,
}

/// `SLOT?`: `SLOT <8 chars>`, one per slot S1..S8 (`U` used, `E` empty, `?` unreadable); read-only.
pub fn slot_query<'a>(slots: &'a [SlotState; 8]) -> impl ReplyText + 'a {
    line(move |out| {
        let _ = out.write_str("SLOT ");
        for s in slots {
            let _ = out.write_char(match s {
                SlotState::Used => 'U',
                SlotState::Empty => 'E',
                SlotState::Unknown => '?',
            });
        }
    })
}

/// One look of the AUTO key, for `AUTO?`.
pub struct AutosetLook {
    /// 1 = the first look of a press.
    pub pass: u32,
    /// The time since the key and since the start with the Setup of this look (ms).
    pub elapsed_ms: u32,
    pub wait_ms: u32,
    /// The ranges it was taken with.
    pub ranges: [u8; 2],
    /// None = the channel is off or has no reading.
    pub seen: [Option<Seen>; 2],
    /// What followed: `next` (a further look) or the end of AUTO.
    pub next: &'static str,
}

/// `AUTO <pass> ms <since key> wait <ms> <next> r <r1>/<r2> ch1 <min>/<max> <mHz|-> ch2 ..`,
/// `ch<n> -` without a reading; `AUTO -` before the first look.
pub fn autoset(look: Option<AutosetLook>) -> impl ReplyText {
    line(move |out| {
        let Some(AutosetLook { pass, elapsed_ms, wait_ms, ranges, seen, next }) = look else {
            let _ = out.write_str("AUTO -");
            return;
        };
        let [r1, r2] = ranges.map(u32::from);
        let _ = write!(out, "AUTO {pass} ms {elapsed_ms} wait {wait_ms} {next} r {r1}/{r2}");
        for (n, seen) in (1u32..).zip(seen) {
            let Some(Seen { max, min, milli_hz }) = seen else {
                let _ = write!(out, " ch{n} -");
                continue;
            };
            let _ = write!(out, " ch{n} {}/{} ", i32::from(min), i32::from(max));
            let _ = match milli_hz {
                Some(f) => write!(out, "{f}"),
                None => out.write_str("-"),
            };
        }
    })
}

/// `SLOT CLR <1..8> ok|err`: err = the clear is refused (no drive, or an earlier slot change not
/// written yet).
pub fn slot_clear(slot: u8, ok: bool) -> impl ReplyText {
    line(move |out| {
        let _ = write!(out, "SLOT CLR {} {}", u32::from(slot) + 1, if ok { "ok" } else { "err" });
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LINE_CAP;
    use crate::reply::text;
    use scope_core::acq::{Depth, Slope, Sweep};
    use scope_core::fe::{Channel, Coupling};
    use scope_core::setup::AcqMode;
    extern crate alloc;
    use alloc::format;

    /// `AUTO?` without a look, with a channel without a reading or a frequency, and at its longest.
    #[test]
    fn autoset_texts_and_worst_case() {
        assert_eq!(text(autoset(None)), "AUTO -\r\n");
        let slow = AutosetLook {
            pass: 3,
            elapsed_ms: 2100,
            wait_ms: 1400,
            ranges: [4, 10],
            seen: [Some(Seen { max: 34, min: -12, milli_hz: None }), None],
            next: "NoFrequency",
        };
        let want = "AUTO 3 ms 2100 wait 1400 NoFrequency r 4/10 ch1 -12/34 - ch2 -\r\n";
        assert_eq!(text(autoset(Some(slow))), want);
        let longest = AutosetLook {
            pass: u32::MAX,
            elapsed_ms: u32::MAX,
            wait_ms: u32::MAX,
            ranges: [u8::MAX; 2],
            seen: [Some(Seen { max: i8::MIN, min: i8::MIN, milli_hz: Some(u64::MAX) }); 2],
            next: "NoFrequency",
        };
        assert!(text(autoset(Some(longest))).ends_with(" 18446744073709551615\r\n"));
    }

    #[test]
    fn slot_texts() {
        use SlotState::{Empty as E, Unknown as Q, Used as U};
        assert_eq!(text(slot_query(&[U, E, E, E, E, E, E, E])), "SLOT UEEEEEEE\r\n");
        assert_eq!(text(slot_query(&[E, E, E, E, E, E, E, E])), "SLOT EEEEEEEE\r\n");
        assert_eq!(text(slot_query(&[Q; 8])), "SLOT ????????\r\n");
        assert_eq!(text(slot_clear(7, true)), "SLOT CLR 8 ok\r\n");
        assert_eq!(text(slot_clear(0, false)), "SLOT CLR 1 err\r\n");
    }

    #[test]
    fn key_texts() {
        assert_eq!(text(key_cancel("MENU")), "KEY MENU Cancel(SelfCal)\r\n");
        assert_eq!(text(key_hold("UP", 1500, true)), "KEY UP HOLD 1500 started\r\n");
        assert_eq!(text(key_hold("UP", u32::MAX, false)), "KEY UP HOLD 4294967295 refused\r\n");
        assert_eq!(text(key("F1", Event::Ignored, "", KeyNote::Wake)), "KEY F1 Ignored Wake\r\n");
        assert_eq!(
            text(key(
                "F1",
                Event::Set(scope_core::user::Setting::Ch1Coupling, 2),
                "",
                KeyNote::None
            )),
            "KEY F1 Set(Ch1Coupling, 2)\r\n"
        );
        assert_eq!(
            text(key("F1", Event::Do(ui::menu::Act::SaveFile), "", KeyNote::None)),
            "KEY F1 Do(SaveFile)\r\n"
        );
        assert_eq!(
            text(key("RUN", Event::Ignored, "RunStop", KeyNote::None)),
            "KEY RUN RunStop\r\n"
        );
    }

    #[test]
    fn gen_note_focus_texts() {
        let on = GenOutcome::On { band_word: 0xab, band_ref: 7, gain: 1234, phase: 0x1_2345_6789 };
        assert_eq!(text(gen(on)), "GEN on band 00ab ref 7 gain 1234 phase 000123456789\r\n");
        assert_eq!(text(gen(GenOutcome::Off)), "GEN off\r\n");
        assert_eq!(text(gen(GenOutcome::NoMaster)), "GEN no master\r\n");
        assert_eq!(text(gen(GenOutcome::Busy)), "GEN busy\r\n");
        assert_eq!(text(gen(GenOutcome::NotClean { id: 0xab })), "GEN not clean image 00ab\r\n");
        text(gen(GenOutcome::On {
            band_word: u16::MAX,
            band_ref: u16::MAX,
            gain: u16::MAX,
            phase: u64::MAX,
        }));
        assert_eq!(text(note("", None)), "NOTE - -\r\n");
        assert_eq!(text(note("T1", Some("hello"))), "NOTE T1 hello\r\n");
        text(note("TAGTAGTAG", Some(&"x".repeat(44)))); // ui::note::MAX_CHARS = 44
        // DMM page: the session note (dmm_ui.note: log start / stop, hold, REL) answers without a
        // tag, spaces kept
        assert_eq!(text(note("", Some("Log started"))), "NOTE - Log started\r\n");
        assert_eq!(text(focus("CH2")), "FOCUS CH2\r\n");
    }

    #[test]
    fn gen_ui_text_and_worst_case() {
        let g = ui::gen_screen::GenUi::new();
        assert_eq!(
            text(gen_ui(&g.state())),
            "GENUI sel 0 alt 0 sc 0 dg 3,-3,0,-1,-1,-1,1,-4,1,-9,-9,0,1,0 md 23,12,13,30 nt -\r\n"
        );
        let mut st = g.state();
        st.sel = 3;
        st.alt = 0x05;
        st.note = ui::gen_screen::GenNote::NoCal;
        assert_eq!(
            text(gen_ui(&st)),
            "GENUI sel 3 alt 5 sc 0 dg 3,-3,0,-1,-1,-1,1,-4,1,-9,-9,0,1,0 md 23,12,13,30 nt No gen cal\r\n"
        );
        // every number at its widest: 3 + 3 + 3 digits, 14 x "-128" with commas, 4 x "ff"
        let numbers = "GENUI sel 255 alt 255 sc 255 dg ".len()
            + scope_core::gen_settings::FIELDS * "-128,".len()
            - 1
            + " md ff,ff,ff,ff nt ".len();
        let note_room = LINE_CAP - numbers - "\r\n".len();
        for note in ui::gen_screen::GenNote::ALL {
            let worst = ui::gen_screen::GenUiState {
                sel: 255,
                alt: 255,
                scroll: 255,
                digit: [i8::MIN; scope_core::gen_settings::FIELDS],
                mdig: [255; 4],
                note,
            };
            let t = text(gen_ui(&worst));
            let shown = note.text().len().max("-".len());
            assert_eq!(t.len(), numbers + shown + "\r\n".len(), "{t}");
            assert!(shown < note_room && !t.contains('~'), "{t}");
        }
    }

    #[test]
    fn acq_texts() {
        assert_eq!(text(acq(AcqOutcome::Started { tb: Tb::Us500 })), "ACQ started tb 15\r\n");
        assert_eq!(text(acq(AcqOutcome::NoCal)), "ACQ ERR calibration record\r\n");
        assert_eq!(
            text(acq(AcqOutcome::NotClean { id: 0xab, map_rev: 3 })),
            "ACQ ERR image id 00ab map_rev 3\r\n"
        );
    }

    #[test]
    fn meas_fft_texts() {
        assert_eq!(text(meas_report(|o| write!(o, "MEAS 1"))), "MEAS 1\r\n");
        assert_eq!(text(meas_channel_off()), "MEAS ERR channel off or no step yet\r\n");
        assert_eq!(text(meas_no_acq()), "MEAS ERR no clean-image acquisition\r\n");
        assert_eq!(text(fft(true)), "FFT on\r\n");
        assert_eq!(text(fft(false)), "FFT off\r\n");
        assert_eq!(text(fft_view()), "FFT on view\r\n");
    }

    // SETUP? / SETUP2? / SETUP3? are raw records (console reply::raw); the text forms of these
    // values are pinned in the host decoder's CASES, rebuilt from these records.
    #[test]
    fn setup_records_and_worst_case() {
        let chan = |on, coupling, range, pos| Channel { on, coupling, range, pos, invert: false };
        let user = Setup {
            tb: Tb::Us500,
            sweep: Sweep::Auto,
            trig_source: scope_core::channel::ChannelId::Ch1,
            trig_level_px: -33,
            ch: [chan(true, Coupling::Ac, 9, -12), chan(false, Coupling::Dc, 0, 0)],
            depth: Depth::K8,
            h_pos_ps: -2_500_000,
            slope: Slope::Falling,
            xy: false,
            mode: AcqMode::Peak,
            ..Setup::default()
        };
        let more = SetupMore {
            trig_ac: true,
            math: 2,
            probe: [10, 1],
            overlay: SetupOverlay {
                decode: 0x0123,
                decode_why: "peak",
                show: 2,
                measures: 0x0805,
                measure_source: 2,
                counter: true,
                cursor: [3, 2],
                cursor_pos: [60, 150, 100, 220],
                trend: true,
                seg: 3,
            },
        };
        assert_eq!(
            text(setup(&user, true, &more)),
            "%SETUP peak f 1 0 0 -21 1 9 -c 0 0 0 1 -2625a0 -1 1 0 1 1 2 1 0 a 1 123 2 805 2 1 3 2 3c 96 64 dc 1 3\r\n"
        );
        let worst = Setup {
            tb: Tb::SLOWEST,
            sweep: Sweep::Normal,
            trig_source: scope_core::channel::ChannelId::Ch2,
            trig_level_px: i32::MIN,
            ch: [chan(true, Coupling::Gnd, u8::MAX, i32::MIN); 2],
            depth: Depth::S16K,
            h_pos_ps: i64::MIN,
            slope: Slope::Falling,
            xy: true,
            mode: AcqMode::HiRes,
            ..Setup::default()
        };
        let wm = SetupMore {
            trig_ac: true,
            math: u8::MAX,
            probe: [u16::MAX; 2],
            // the overlay fields at their menu maxima (Show 3, 12 measure kinds, source CH1 / CH2 /
            // Math, cursor type 3 / active 2 and positions on the 320 x 240 screen, Segments choice
            // 4)
            overlay: SetupOverlay {
                decode: u16::MAX,
                decode_why: "inputoff",
                show: 3,
                measures: 0x0fff,
                measure_source: 2,
                counter: true,
                cursor: [3, 2],
                cursor_pos: [-100, 239, 319, -100],
                trend: true,
                seg: 4,
            },
        };
        // the enum fields are their variant index (Sweep Normal 1, Depth S16K 3, Slope Falling 1,
        // AcqMode HiRes 2, Coupling Gnd 2)
        assert_eq!(
            text(setup(&worst, true, &wm)),
            "%SETUP inputoff 22 1 1 1 -80000000 1 ff -80000000 1 ff -80000000 3 0 -80000000 1 1 2 1 ff 2 2 ffff ffff ffff 3 fff 2 1 3 2 -64 ef 13f -64 1 4\r\n"
        );
    }

    fn slot([source, range, tb, probe]: [u8; 4]) -> Info {
        Info { source, range, tb: Tb::from_index(tb.into()).unwrap(), probe }
    }

    #[test]
    fn setup2_records_and_worst_case() {
        let s = Setup2 {
            fft: Some(FftView { source: 3, window: 2, size: 3, zoom: 3, start_bin: 4095 }),
            refs: [Some(slot([0, 9, 15, 1])), None, Some(slot([1, 3, 7, 0])), None],
            missing: Some((3, Missing::Empty)),
            mask: true,
            invert: [1, 0],
            hold: 4,
            refresh: 1,
            held: Held {
                menu: true,
                list: false,
                seg: true,
                overlay: 2,
                selfcal: false,
                note: true,
            },
            mask_counts: Some(MaskCounts { failed: 3, tested: 40 }),
            fft_peak: Some(RunPeak { peak: Peak { bin: 1234, code: -57 }, of_view: true }),
            fft_lanes: [Some(Peak { bin: 10, code: -3 }), None],
            counter: (1, Some(1_000_500)),
        };
        assert_eq!(
            text(setup2(&s)),
            "%SETUP2 5eb 3 2 3 3 fff 10f0900 0 70301 0 3 0 1 1 0 4 1 1 0 1 2 0 1 3 28 4d2 -39 1 a -3 0 0 1 f4434 0\r\n"
        );
        let n = Setup2 {
            fft: None,
            refs: [None; 4],
            missing: None,
            mask: false,
            invert: [0, 0],
            hold: 0,
            refresh: 0,
            held: Held::default(),
            mask_counts: None,
            fft_peak: None,
            fft_lanes: [None; 2],
            counter: (0, None),
        };
        assert_eq!(
            text(setup2(&n)),
            "%SETUP2 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0\r\n"
        );
        // the worst case (all four REF slots shown at their menu maxima, the longest Missing text,
        // FFT at its maxima) is far below LINE_CAP
        let w = Setup2 {
            fft: Some(FftView {
                source: u16::MAX,
                window: u16::MAX,
                size: u16::MAX,
                zoom: u16::MAX,
                start_bin: u16::MAX,
            }),
            refs: [Some(Info { tb: Tb::SLOWEST, ..slot([u8::MAX, u8::MAX, 0, u8::MAX]) }); 4],
            missing: Some((u8::MAX, Missing::ReadError)),
            mask: true,
            invert: [u8::MAX; 2],
            hold: u8::MAX,
            refresh: u8::MAX,
            held: Held {
                menu: true,
                list: true,
                seg: true,
                overlay: u8::MAX,
                selfcal: true,
                note: true,
            },
            mask_counts: Some(MaskCounts { failed: u32::MAX, tested: u32::MAX }),
            fft_peak: Some(RunPeak { peak: Peak { bin: u16::MAX, code: i16::MIN }, of_view: true }),
            fft_lanes: [Some(Peak { bin: u16::MAX, code: i16::MIN }); 2],
            counter: (u32::MAX as usize, Some(u64::MAX)),
        };
        assert_eq!(
            text(setup2(&w)),
            "%SETUP2 7ff ffff ffff ffff ffff ffff -dd0001 -dd0001 -dd0001 -dd0001 ff 3 1 ff ff ff ff 1 1 1 ff 1 1 -1 -1 ffff -8000 1 ffff -8000 ffff -8000 -1 -1 -1\r\n"
        );
        // the wire code of a Missing is its position: the first five keep their values, new causes
        // follow
        let all = [
            Missing::Empty,
            Missing::NoDrive,
            Missing::UsbBusy,
            Missing::ReadError,
            Missing::NoLayer,
            Missing::OtherFormat,
            Missing::Lost,
            Missing::DriveError,
            Missing::DriveFull,
            Missing::BadFile,
        ];
        for (i, m) in all.into_iter().enumerate() {
            assert_eq!(m as usize, i, "{m:?}");
        }
    }

    fn n_setup() -> Setup3<'static> {
        Setup3 {
            path: [0, 0, 255, 0, 255, 0],
            on_ms: 0,
            seg: SegShown { count: 1, max: 1, held: false, finished: 0, k: 0, ts_clocks: 0 },
            about: None,
            image: None,
            image_kind: None,
            note: None,
            armed: None,
            item_note: None,
        }
    }

    #[test]
    fn setup3_records_and_worst_case() {
        let s = Setup3 {
            path: [4, 1, 2, 0, 255, 0],
            on_ms: 65_000,
            seg: SegShown { count: 8, max: 16, held: true, finished: 5, k: 2, ts_clocks: 123_456 },
            about: Some(AboutPanel {
                serial: "12345",
                firmware: "product",
                image_id: 0x1234,
                v3: Some((1, 2)),
                on_ms: 65_000,
            }),
            image: Some(ImagePanel {
                missing: false,
                ready: 1,
                id: 0x55,
                map_rev: 3,
                expect: ImageId { id: 0x1234, map_rev: 4 },
            }),
            image_kind: Some(4),
            note: Some((true, "Saved \"x\"")),
            armed: Some(2),
            item_note: Some((11, "Run\\ning")),
        };
        assert_eq!(
            text(setup3(&s)),
            "%SETUP3 5 12345 7 product 9 Saved \"x\" 8 Run\\ning 7f 4 1 2 0 ff 0 fde8 0 8 10 1 5 2 1e240 0 1234 1 2 fde8 0 0 1 55 3 1234 4 1 2 b 4\r\n"
        );
        assert_eq!(
            text(setup3(&n_setup())),
            "%SETUP3 0  0  0  0  0 0 0 ff 0 ff 0 0 0 1 1 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0\r\n"
        );
        // the worst case: every field at its maximum, the note at ui::note::MAX_CHARS (44), the box
        // note longer than the host's 32-character cut
        let w = Setup3 {
            path: [u8::MAX; 6],
            on_ms: u64::MAX,
            seg: SegShown {
                count: u8::MAX,
                max: u8::MAX,
                held: true,
                finished: u8::MAX,
                k: u8::MAX,
                ts_clocks: u64::MAX,
            },
            about: Some(AboutPanel {
                serial: "123456789012",
                firmware: "0.0.0-product",
                image_id: u16::MAX,
                v3: Some((u16::MAX, u16::MAX)),
                on_ms: u64::MAX,
            }),
            image: Some(ImagePanel {
                missing: true,
                ready: u16::MAX,
                id: u16::MAX,
                map_rev: u16::MAX,
                expect: ImageId { id: u16::MAX, map_rev: u16::MAX },
            }),
            image_kind: Some(u16::MAX),
            note: Some((true, &"\"".repeat(44))),
            armed: Some(u8::MAX),
            item_note: Some((u8::MAX, &"\"".repeat(40))),
        };
        let l = text(setup3(&w));
        assert!(l.len() < LINE_CAP && !l.contains('~'), "{}", l.len());
        assert_eq!(
            l,
            format!(
                "%SETUP3 c 123456789012 d 0.0.0-product 2c {} 28 {} 7f ff ff ff ff ff ff -1 -1 ff ff 1 ff ff -1 -1 ffff ffff ffff -1 -1 1 ffff ffff ffff ffff ffff 1 ff ff ffff\r\n",
                "\"".repeat(44),
                "\"".repeat(40)
            )
        );
        // texts with spaces (also doubled), quotes, backslashes go raw; the host quotes, cuts them
        let c = Setup3 {
            item_note: Some((1, "ab\"\"c")),
            note: Some((false, "a  b \\ c")),
            ..n_setup()
        };
        assert_eq!(
            text(setup3(&c)),
            "%SETUP3 0  0  8 a  b \\ c 5 ab\"\"c 28 0 0 ff 0 ff 0 0 0 1 1 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 1 0\r\n"
        );
        let c =
            Setup3 { item_note: Some((1, &format!("{}\"{}", "a".repeat(31), "b"))), ..n_setup() };
        assert_eq!(
            text(setup3(&c)),
            "%SETUP3 0  0  0  21 aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"b 20 0 0 ff 0 ff 0 0 0 1 1 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 1 0\r\n"
        );
        // a control character never breaks the record line (sent as `?`, Rec::text)
        let c =
            Setup3 { item_note: Some((1, "a\r\nb\tc")), note: Some((false, "x\ny")), ..n_setup() };
        assert_eq!(
            text(setup3(&c)),
            "%SETUP3 0  0  3 x?y 6 a??b?c 28 0 0 ff 0 ff 0 0 0 1 1 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 1 0\r\n"
        );
    }

    /// A value of its own in every field; `setup_reply_tests` of the host crate read the same bytes
    /// back.
    #[test]
    fn setup_records_with_distinct_values() {
        let two = Setup2 {
            fft: Some(FftView { source: 2, window: 1, size: 3, zoom: 4, start_bin: 0x155 }),
            refs: [[0, 9, 15, 1], [1, 5, 16, 0], [1, 7, 17, 1], [0, 6, 18, 0]]
                .map(|r| Some(slot(r))),
            missing: Some((3, Missing::BadFile)),
            mask: true,
            invert: [0, 1],
            hold: 4,
            refresh: 1,
            held: Held {
                menu: true,
                list: false,
                seg: true,
                overlay: 2,
                selfcal: false,
                note: true,
            },
            mask_counts: Some(MaskCounts { failed: 37, tested: 4100 }),
            fft_peak: Some(RunPeak { peak: Peak { bin: 1234, code: -57 }, of_view: true }),
            fft_lanes: [Some(Peak { bin: 10, code: -3 }), Some(Peak { bin: 700, code: -99 })],
            counter: (1, Some(0x1_2a05_f200)),
        };
        assert_eq!(
            text(setup2(&two)),
            "%SETUP2 7ff 2 1 3 4 155 10f0900 100501 1110701 120600 3 9 1 0 1 4 1 1 0 1 2 0 1 25 1004 4d2 -39 1 a -3 2bc -63 1 2a05f200 1\r\n"
        );
        let three = Setup3 {
            path: [4, 1, 2, 0, 255, 3],
            on_ms: 0x1_0000_fde8,
            seg: SegShown {
                count: 8,
                max: 16,
                held: true,
                finished: 5,
                k: 2,
                ts_clocks: 0x2_0001_e240,
            },
            about: Some(AboutPanel {
                serial: "12345",
                firmware: "product",
                image_id: 0x1234,
                v3: Some((7, 9)),
                on_ms: 0x3_0000_0064,
            }),
            image: Some(ImagePanel {
                missing: false,
                ready: 0x51,
                id: 0x55,
                map_rev: 3,
                expect: ImageId { id: 0x1235, map_rev: 6 },
            }),
            image_kind: Some(4),
            note: Some((true, "Saved \"x\"")),
            armed: Some(2),
            item_note: Some((11, "Run\\ning")),
        };
        assert_eq!(
            text(setup3(&three)),
            "%SETUP3 5 12345 7 product 9 Saved \"x\" 8 Run\\ning 7f 4 1 2 0 ff 3 fde8 1 8 10 1 5 2 1e240 2 1234 7 9 64 3 0 51 55 3 1235 6 1 2 b 4\r\n"
        );
    }
}
