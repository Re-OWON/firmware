//! Replies of keys and acquisition control: `KEY`, `KEY HOLD`, `ACQ`, `MEAS?`, `FFT`, `SETUP?`.
use super::names::write_event;
use super::{line, raw};
use crate::{Line, ReplyText};
use core::fmt::{self, Write};
use fpgamap::start::Setup;
use ui::menu::Event;
use ui::refs::Missing;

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

/// `KEY <name> <menu event><note>` (event = the `ui::menu::Event` text, or `done` = `RunStop` / `Autoset` (`app::command::KeyReply::done`) for a key the app handled outside the menu, `` = none; note `` or ` Wake`).
pub fn key<'a>(name: &'a str, event: Event, done: &'a str, note: &'a str) -> impl ReplyText + 'a {
    line(move |out| {
        let _ = write!(out, "KEY {name} ");
        if done.is_empty() || event != Event::Ignored {
            let _ = write_event(out, event);
        } else {
            let _ = out.write_str(done);
        }
        let _ = out.write_str(note);
    })
}

/// How a `GEN` command ended (fw acquire set_gen: `Ok(Some(regs))`, `Ok(None)`, `Err(image id)`; id 0 = no master).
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
    /// An arbitrary-wave file load runs; a setting that only writes settings waits (nothing written).
    Busy,
}

/// `GEN on band <hex4> ref <n> gain <n> phase <hex12>`, `GEN off`, `GEN no master`, `GEN not clean image <hex4>`, `GEN busy`.
pub fn gen(o: GenOutcome) -> impl ReplyText {
    line(move |out| {
        let _ = match o {
            GenOutcome::On { band_word, band_ref, gain, phase } => {
                write!(
                    out,
                    "GEN on band {:04x} ref {} gain {} phase {:012x}",
                    band_word,
                    u32::from(band_ref),
                    u32::from(gain),
                    phase
                )
            }
            GenOutcome::Off => write!(out, "GEN off"),
            GenOutcome::NoMaster => write!(out, "GEN no master"),
            GenOutcome::NotClean { id } => write!(out, "GEN not clean image {id:04x}"),
            GenOutcome::Busy => write!(out, "GEN busy"),
        };
    })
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
/// `GENUI sel <row> alt <bits> sc <first row> dg <digit per Field, comma-separated> md <hex byte x4> nt <note|->`
/// (`dg` in `Field` order Freq .. HighZ; `nt` last: the note has spaces, it runs to the line end).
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
            m[0],
            m[1],
            m[2],
            m[3],
            if st.note.is_empty() { "-" } else { st.note }
        );
    })
}

/// How an `ACQ` start ended (fw acquire::Outcome).
pub enum AcqOutcome {
    Started { tb: u8 },
    NoCal,
    NotClean { id: u16, map_rev: u16 },
}

pub fn acq(o: AcqOutcome) -> impl ReplyText {
    line(move |out| {
        let _ = match o {
            AcqOutcome::Started { tb } => write!(out, "ACQ started tb {}", u32::from(tb)),
            AcqOutcome::NoCal => write!(out, "ACQ ERR calibration record"),
            AcqOutcome::NotClean { id, map_rev } => {
                write!(out, "ACQ ERR image id {:04x} map_rev {}", id, u32::from(map_rev))
            }
        };
    })
}

/// `MEAS? ..` with the report text `report` writes (fpgamap::measure::report: no line end).
pub fn meas_report<'a>(report: impl FnOnce(&mut Line) -> fmt::Result + 'a) -> impl ReplyText + 'a {
    line(move |out| {
        let _ = report(out);
    })
}

/// `MEAS ERR channel off or no step yet`.
pub fn meas_channel_off() -> impl ReplyText {
    crate::reply_lit(lit!(b"MEAS ERR channel off or no step yet"))
}

/// `MEAS ERR no clean-image acquisition`.
pub fn meas_no_acq() -> impl ReplyText {
    crate::reply_lit(lit!(b"MEAS ERR no clean-image acquisition"))
}

/// `FFT on|off`.
pub fn fft(on: bool) -> impl ReplyText {
    line(move |out| {
        let _ = write!(out, "FFT {}", if on { "on" } else { "off" });
    })
}

/// `FFT on view`.
pub fn fft_view() -> impl ReplyText {
    crate::reply_lit(lit!(b"FFT on view"))
}

/// What `SETUP?` appends to the user setup: the rest of what the scope page's chrome draws (the sample rate /
/// trigger delay / volts-per-div slots), so the host render (`uirender --scope`) matches a unit at any setting.
pub struct SetupMore<'a> {
    /// The Trigger Coupling menu value is AC.
    pub trig_ac: bool,
    /// The Math option index (chan_math::MATH_OPTIONS).
    pub math: u8,
    /// Probe factor per channel (1 / 10).
    pub probe: [u16; 2],
    /// The overlay state the scope page draws outside the plot area (the rest of what `uirender --scope` needs).
    pub overlay: SetupOverlay<'a>,
}

/// The overlay inputs of `ui::screen::draw` that live in the user settings, plus the decode job's idle reason.
pub struct SetupOverlay<'a> {
    /// `UserSettings::decode` (`decode_menu::DecodeOptions::pack`).
    pub decode: u16,
    /// `DECODE?`'s `why` word of the job (`-|off|hold|nosetup|peak|inputoff|rate`, decode_job::Idle::tag).
    pub decode_why: &'a str,
    /// `UserSettings::show` (0 Off, 1 On, 2 Stats, 3 All) and `measures` (chosen types, bit k = type k) and the measure source.
    pub show: u8,
    pub measures: u16,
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

/// What `SETUP2?` reads back, the rest of the scope page's overlay inputs (a second query: the `SETUP?` line is at LINE_CAP).
pub struct Setup2 {
    /// The FFT view the label draws: None = off; else (source option 0..3, window 0 Rect / 1 Hann / 2 Flat top, size code 0..4, zoom, start bin).
    pub fft: Option<[u16; 5]>,
    /// The shown REF slots R1..R4: (source 0 / 1, range, tb, probe option) of each (`refwave::Info`), None = not shown.
    pub refs: [Option<[u8; 4]>; 4],
    /// The last Display On that found nothing: (slot, `ui::refs::Missing`).
    pub missing: Option<(u8, Missing)>,
    /// Hold = Mask runs (the readout "Mask failed/tested" shows).
    pub mask: bool,
    /// Invert per channel, the Hold option index (hold::HOLD_OPTIONS) and the Refresh setting (`UserSettings::get`).
    pub invert: [u8; 2],
    pub hold: u8,
    pub refresh: u8,
    /// The menu-held state the scope page draws but `uirender --scope` renders closed.
    pub held: Held,
    /// The values the readouts print (`ui::screen::Screen`): the Mask readout (failed, tested; None = not running), the last finished FFT run's
    /// peak ((bin, dBFS code), the run's view is the shown one), each CH1+CH2 trace's peak, the counter (trigger channel it measured, frequency in mHz; None = '-').
    pub mask_counts: Option<(u32, u32)>,
    pub fft_peak: Option<((u16, i16), bool)>,
    pub fft_lanes: [Option<(u16, i16)>; 2],
    pub counter: (usize, Option<u64>),
}

/// What is up over / on the scope page besides the readouts the other fields carry (all false / 0 = the closed page `uirender --scope` draws).
#[derive(Clone, Copy, Default)]
pub struct Held {
    /// A menu level is open (`Menu::is_open`: bar, boxes, confirm question).
    pub menu: bool,
    /// The Type list popup is open (`Menu::list_open`).
    pub list: bool,
    /// The segment readout "Seg k/N" / "k/N +t" is drawn (`measure_view::seg_line`).
    pub seg: bool,
    /// The panel over the lower right: 0 none, 1 About, 2 FPGA image mismatch.
    pub overlay: u8,
    /// The running Self-cal's panel (`menu::selfcal_running`).
    pub selfcal: bool,
    /// The note line is up (`note::Note::text`).
    pub note: bool,
}

/// `SETUP2?` as the raw record (console reply::raw) `%SETUP2 <has> <fft src win n zoom start>
/// <r1..r4: one word each, the 4 bytes src | range << 8 | tb << 16 | probe << 24> <miss slot> <miss
/// why = ui::refs::Missing index> <mask> <inv c1> <inv c2> <hold> <rfr> <ui menu list seg overlay
/// selfcal note> <mres failed tested> <pk bin code view> <ln1 bin code> <ln2 bin code> <cf ch> <cf
/// milli_hz lo hi>` (`has`: bit 0 fft on, bits 1..4 r1..r4 shown, 5 miss, 6 mres, 7 pk, 8 ln1, 9
/// ln2, 10 cf value; an absent value's words are 0). The host decoder rebuilds the text `SETUP2 fft
/// <off|on <src> <win> <n> <zoom> <start>> r1 <-|<src> <range> <tb> <probe>> .. r4 .. miss
/// <-|<slot> <why>> mask <0|1> inv <c1> <c2> hold <n> rfr <n> ui <menu> <list> <seg> <overlay 0..2>
/// <selfcal> <note> mres <-|<failed> <tested>> pk <-|<bin> <code> <view>> ln1 <-|<bin> <code>> ln2
/// .. cf <ch> <-|<milli_hz>>`.
pub fn setup2(s: &Setup2) -> impl ReplyText + '_ {
    move |out: &mut Line| {
        let mut has = 0u32;
        let mut w = [0u32; 37];
        if let Some(f) = s.fft {
            has |= 1;
            for k in 0..5 {
                w[1 + k] = u32::from(f[k]);
            }
        }
        for (k, r) in s.refs.iter().enumerate() {
            if let Some(i) = r {
                has |= 2 << k;
                w[6 + k] = u32::from_le_bytes(*i);
            }
        }
        if let Some((slot, why)) = s.missing {
            has |= 1 << 5;
            w[10] = u32::from(slot);
            w[11] = why as u32;
        }
        let h = &s.held;
        w[12..23].copy_from_slice(&[
            u32::from(s.mask),
            u32::from(s.invert[0]),
            u32::from(s.invert[1]),
            u32::from(s.hold),
            u32::from(s.refresh),
            u32::from(h.menu),
            u32::from(h.list),
            u32::from(h.seg),
            u32::from(h.overlay),
            u32::from(h.selfcal),
            u32::from(h.note),
        ]);
        if let Some((failed, tested)) = s.mask_counts {
            has |= 1 << 6;
            w[23] = failed;
            w[24] = tested;
        }
        if let Some(((bin, code), view)) = s.fft_peak {
            has |= 1 << 7;
            w[25] = u32::from(bin);
            w[26] = i32::from(code) as u32;
            w[27] = u32::from(view);
        }
        for (k, l) in s.fft_lanes.iter().enumerate() {
            if let Some((bin, code)) = l {
                has |= 1 << (8 + k);
                w[28 + 2 * k] = u32::from(*bin);
                w[29 + 2 * k] = i32::from(*code) as u32;
            }
        }
        w[32] = s.counter.0 as u32;
        if let Some(hz) = s.counter.1 {
            has |= 1 << 10;
            w[33] = hz as u32;
            w[34] = (hz >> 32) as u32;
        }
        w[0] = has;
        raw::put_words(out, "SETUP2", &w[..35]);
    }
}

/// What `SETUP3?` reads back, the detail of the held states `SETUP2?` flags (each is its default while the state is not up).
#[expect(
    clippy::type_complexity,
    reason = "the tuple / closure type is the shape of one table row or callback, read once at this place; an alias used once only adds an indirection"
)]
pub struct Setup3<'a> {
    /// `ui::menu::Menu::path_code`.
    pub path: [u8; 6],
    /// The menu's uptime (ms, the System menu's "Turned on" item) and the Upgrade item state (`ui::menu::UpgradeState`: 0 idle, 1 armed, 2 error).
    pub on_ms: u64,
    pub upgrade: u8,
    /// `Menu::segments`: (count, max, held, finished, k, ts in recorder clocks).
    pub seg: (u8, u8, bool, u8, u8, u64),
    /// The About panel (serial, firmware, FPGA image id, (map_rev, build) of a v3 image, turned-on ms), None = not up.
    pub about: Option<(&'a str, &'a str, u16, Option<(u16, u16)>, u64)>,
    /// The FPGA image panel (missing, 0x49, id, map_rev, expected id, expected map_rev, image kind read), None = not up.
    pub image: Option<(bool, u16, u16, u16, u16, u16, Option<u16>)>,
    /// The note line: (error tone, text), None = no note.
    pub note: Option<(bool, &'a str)>,
    /// The slot (0..3) of the item whose confirm prompt "Again?" is up, None = none.
    pub armed: Option<u8>,
    /// The item-box note (`ui::menu::Act::code` of the item's act, text), None = none.
    pub item_note: Option<(u8, &'a str)>,
}

/// `SETUP3?` as the raw record (console reply::raw) `%SETUP3 <serial> <fw> <note> <box note>` (four
/// text fields, the ab / nt / bx texts, empty when absent; first, so a text ending in blanks is not
/// at the line end) `<has> <mp 6 path numbers> <on ms lo hi> <up> <sg count max held fin k> <sg ts
/// lo hi> <ab id rev build> <ab ms lo hi> <im missing ready id rev exp_id exp_rev> <nt tone> <ar
/// slot> <bx act> <im kind>` (`has`: bit 0 ab, 1 ab v3 (rev, build), 2 im, 3 nt, 4 ar, 5 bx, 6 im
/// kind read; an absent value's words are 0). The host decoder rebuilds the text `SETUP3 mp <6 path
/// numbers> on <ms> up <n> sg <count> <max> <held> <fin> <k> <ts> ab <-|<serial> <fw> <id> <-|<rev>
/// <build>> <ms>> im <-|<missing> <ready> <id> <rev> <exp id> <exp rev> <kind|->> nt <-|<tone>
/// "<text>"> ar <-|<slot>> bx <-|<act> "<text>">`, the texts quoted there (`"` and `\` escaped by a
/// backslash, at most 44 / 32 written characters: ui::note::MAX_CHARS, the longest fw item-box note
/// "Write error - not saved" has 23; an escape pair is never split; read back by `uirender --scope`
/// `take_quoted`). A control byte of a text is sent as `?` (Rec::text), so the record stays one
/// line.
pub fn setup3<'a>(s: &'a Setup3<'a>) -> impl ReplyText + 'a {
    let mut has = 0u32;
    let mut w = [0u32; 36];
    let (mut serial, mut fw, mut note, mut box_note) = ("", "", "", "");
    for (k, p) in s.path.iter().enumerate() {
        w[1 + k] = u32::from(*p);
    }
    let g = s.seg;
    w[7..18].copy_from_slice(&[
        s.on_ms as u32,
        (s.on_ms >> 32) as u32,
        u32::from(s.upgrade),
        u32::from(g.0),
        u32::from(g.1),
        u32::from(g.2),
        u32::from(g.3),
        u32::from(g.4),
        g.5 as u32,
        (g.5 >> 32) as u32,
        0,
    ]);
    if let Some((sn, f, id, v3, ms)) = s.about {
        has |= 1;
        serial = sn;
        fw = f;
        w[17] = u32::from(id);
        if let Some((rev, build)) = v3 {
            has |= 2;
            w[18] = u32::from(rev);
            w[19] = u32::from(build);
        }
        w[20] = ms as u32;
        w[21] = (ms >> 32) as u32;
    }
    if let Some((missing, ready, id, rev, exp_id, exp_rev, kind)) = s.image {
        has |= 4;
        w[22..28].copy_from_slice(&[
            u32::from(missing),
            u32::from(ready),
            u32::from(id),
            u32::from(rev),
            u32::from(exp_id),
            u32::from(exp_rev),
        ]);
        if let Some(kind) = kind {
            has |= 64;
            w[31] = u32::from(kind);
        }
    }
    if let Some((error, text)) = s.note {
        has |= 8;
        w[28] = u32::from(error);
        note = text;
    }
    if let Some(slot) = s.armed {
        has |= 16;
        w[29] = u32::from(slot);
    }
    if let Some((act, text)) = s.item_note {
        has |= 32;
        w[30] = u32::from(act);
        box_note = text;
    }
    w[0] = has;
    raw::rec("SETUP3", move |r| {
        r.text(serial);
        r.text(fw);
        r.text(note);
        r.text(box_note);
        r.ws(&w[..32]);
    })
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
    let w = [
        u32::from(s.tb),
        u32::from(running),
        s.sweep as u32,
        u32::from(s.trig_source),
        s.trig_level_px as u32,
        u32::from(c1.on),
        u32::from(c1.range),
        c1.pos as u32,
        u32::from(c2.on),
        u32::from(c2.range),
        c2.pos as u32,
        s.depth as u32,
        s.h_pos_ps as u32,
        (s.h_pos_ps >> 32) as u32,
        s.slope as u32,
        u32::from(s.xy),
        s.mode as u32,
        u32::from(more.trig_ac),
        u32::from(more.math),
        c1.coupling as u32,
        c2.coupling as u32,
        u32::from(more.probe[0]),
        u32::from(more.probe[1]),
        u32::from(o.decode),
        u32::from(o.show),
        u32::from(o.measures),
        u32::from(o.measure_source),
        u32::from(o.counter),
        u32::from(o.cursor[0]),
        u32::from(o.cursor[1]),
        p[0] as u32,
        p[1] as u32,
        p[2] as u32,
        p[3] as u32,
        u32::from(o.trend),
        u32::from(o.seg),
    ];
    raw::rec("SETUP", move |r| {
        r.tok(o.decode_why);
        r.ws(&w);
    })
}

/// What `SLOT?` reads of one slot: `U` a saved setting, `E` empty, `?` unreadable (no drive, USB busy, read error).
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

/// `SLOT CLR <1..8> ok|err`: err = the clear was refused (no drive, or an earlier slot change not written yet).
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
    use fpgamap::acq::{Depth, Slope, Sweep};
    use fpgamap::fe::{Channel, Coupling};
    use fpgamap::start::AcqMode;
    extern crate alloc;
    use alloc::format;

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
        assert_eq!(text(key("F1", Event::Ignored, "", " Wake")), "KEY F1 Ignored Wake\r\n");
        assert_eq!(
            text(key("F1", Event::Set(fpgamap::user::Setting::Ch1Coupling, 2), "", "")),
            "KEY F1 Set(Ch1Coupling, 2)\r\n"
        );
        assert_eq!(
            text(key("F1", Event::Do(ui::menu::Act::SaveFile), "", "")),
            "KEY F1 Do(SaveFile)\r\n"
        );
        assert_eq!(text(key("RUN", Event::Ignored, "RunStop", "")), "KEY RUN RunStop\r\n");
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
        // DMM page: the session note (dmm_ui.note: log start / stop, hold, REL) answers without a tag, spaces kept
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
        st.note = "No gen cal";
        assert_eq!(
            text(gen_ui(&st)),
            "GENUI sel 3 alt 5 sc 0 dg 3,-3,0,-1,-1,-1,1,-4,1,-9,-9,0,1,0 md 23,12,13,30 nt No gen cal\r\n"
        );
        let worst = ui::gen_screen::GenUiState {
            sel: 255,
            alt: 255,
            scroll: 255,
            digit: [i8::MIN; fpgamap::gen_settings::FIELDS],
            mdig: [255; 4],
            note: "Not clean image xxxx",
        };
        let t = text(gen_ui(&worst));
        assert!(t.len() < LINE_CAP && !t.contains('~'), "{t}");
    }

    #[test]
    fn acq_texts() {
        assert_eq!(text(acq(AcqOutcome::Started { tb: 15 })), "ACQ started tb 15\r\n");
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
            tb: 15,
            sweep: Sweep::Auto,
            trig_source: 0,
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
            tb: u8::MAX,
            sweep: Sweep::Normal,
            trig_source: u8::MAX - 1,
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
            // the overlay fields at their menu maxima (Show 3, 12 measure kinds, source CH1 / CH2 / Math, cursor type 3 / active 2 and positions on the 320 x 240 screen, Segments choice 4)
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
        // the enum fields are their variant index (Sweep Normal 1, Depth S16K 3, Slope Falling 1, AcqMode HiRes 2, Coupling Gnd 2)
        assert_eq!(
            text(setup(&worst, true, &wm)),
            "%SETUP inputoff ff 1 1 fe -80000000 1 ff -80000000 1 ff -80000000 3 0 -80000000 1 1 2 1 ff 2 2 ffff ffff ffff 3 fff 2 1 3 2 -64 ef 13f -64 1 4\r\n"
        );
    }

    #[test]
    fn setup2_records_and_worst_case() {
        let s = Setup2 {
            fft: Some([3, 2, 3, 3, 4095]),
            refs: [Some([0, 9, 15, 1]), None, Some([1, 3, 7, 0]), None],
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
            mask_counts: Some((3, 40)),
            fft_peak: Some(((1234, -57), true)),
            fft_lanes: [Some((10, -3)), None],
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
        // the worst case (all four REF slots shown at their menu maxima, the longest Missing text, FFT at its maxima) is far below LINE_CAP
        let w = Setup2 {
            fft: Some([u16::MAX; 5]),
            refs: [Some([u8::MAX; 4]); 4],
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
            mask_counts: Some((u32::MAX, u32::MAX)),
            fft_peak: Some(((u16::MAX, i16::MIN), true)),
            fft_lanes: [Some((u16::MAX, i16::MIN)); 2],
            counter: (u32::MAX as usize, Some(u64::MAX)),
        };
        assert_eq!(
            text(setup2(&w)),
            "%SETUP2 7ff ffff ffff ffff ffff ffff -1 -1 -1 -1 ff 3 1 ff ff ff ff 1 1 1 ff 1 1 -1 -1 ffff -8000 1 ffff -8000 ffff -8000 -1 -1 -1\r\n"
        );
        // the wire code of a Missing is its position: the first five keep their values, new causes follow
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
            upgrade: 0,
            seg: (1, 1, false, 0, 0, 0),
            about: None,
            image: None,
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
            upgrade: 1,
            seg: (8, 16, true, 5, 2, 123_456),
            about: Some(("12345", "product", 0x1234, Some((1, 2)), 65_000)),
            image: Some((false, 1, 0x55, 3, 0x1234, 4, Some(4))),
            note: Some((true, "Saved \"x\"")),
            armed: Some(2),
            item_note: Some((11, "Run\\ning")),
        };
        assert_eq!(
            text(setup3(&s)),
            "%SETUP3 5 12345 7 product 9 Saved \"x\" 8 Run\\ning 7f 4 1 2 0 ff 0 fde8 0 1 8 10 1 5 2 1e240 0 1234 1 2 fde8 0 0 1 55 3 1234 4 1 2 b 4\r\n"
        );
        assert_eq!(
            text(setup3(&n_setup())),
            "%SETUP3 0  0  0  0  0 0 0 ff 0 ff 0 0 0 0 1 1 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0\r\n"
        );
        // the worst case: every field at its maximum, the note at ui::note::MAX_CHARS (44), the box note longer than the host's 32-character cut
        let w = Setup3 {
            path: [u8::MAX; 6],
            on_ms: u64::MAX,
            upgrade: u8::MAX,
            seg: (u8::MAX, u8::MAX, true, u8::MAX, u8::MAX, u64::MAX),
            about: Some((
                "123456789012",
                "0.0.0-product",
                u16::MAX,
                Some((u16::MAX, u16::MAX)),
                u64::MAX,
            )),
            image: Some((true, u16::MAX, u16::MAX, u16::MAX, u16::MAX, u16::MAX, Some(u16::MAX))),
            note: Some((true, &"\"".repeat(44))),
            armed: Some(u8::MAX),
            item_note: Some((u8::MAX, &"\"".repeat(40))),
        };
        let l = text(setup3(&w));
        assert!(l.len() < LINE_CAP && !l.contains('~'), "{}", l.len());
        assert_eq!(
            l,
            format!(
                "%SETUP3 c 123456789012 d 0.0.0-product 2c {} 28 {} 7f ff ff ff ff ff ff -1 -1 ff ff ff 1 ff ff -1 -1 ffff ffff ffff -1 -1 1 ffff ffff ffff ffff ffff 1 ff ff ffff\r\n",
                "\"".repeat(44),
                "\"".repeat(40)
            )
        );
        // texts with spaces (also doubled), quotes and backslashes go raw; the host quotes and cuts them
        let c = Setup3 {
            item_note: Some((1, "ab\"\"c")),
            note: Some((false, "a  b \\ c")),
            ..n_setup()
        };
        assert_eq!(
            text(setup3(&c)),
            "%SETUP3 0  0  8 a  b \\ c 5 ab\"\"c 28 0 0 ff 0 ff 0 0 0 0 1 1 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 1 0\r\n"
        );
        let c =
            Setup3 { item_note: Some((1, &format!("{}\"{}", "a".repeat(31), "b"))), ..n_setup() };
        assert_eq!(
            text(setup3(&c)),
            "%SETUP3 0  0  0  21 aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"b 20 0 0 ff 0 ff 0 0 0 0 1 1 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 1 0\r\n"
        );
        // a control character never breaks the record line (sent as `?`, Rec::text)
        let c =
            Setup3 { item_note: Some((1, "a\r\nb\tc")), note: Some((false, "x\ny")), ..n_setup() };
        assert_eq!(
            text(setup3(&c)),
            "%SETUP3 0  0  3 x?y 6 a??b?c 28 0 0 ff 0 ff 0 0 0 0 1 1 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 1 0\r\n"
        );
    }

    /// A value of its own in every field; `setup_reply_tests` of the host crate read the same
    /// bytes back.
    #[test]
    fn setup_records_with_distinct_values() {
        let two = Setup2 {
            fft: Some([2, 1, 3, 4, 0x155]),
            refs: [[0, 9, 15, 1], [1, 5, 16, 0], [1, 7, 17, 1], [0, 6, 18, 0]].map(Some),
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
            mask_counts: Some((37, 4100)),
            fft_peak: Some(((1234, -57), true)),
            fft_lanes: [Some((10, -3)), Some((700, -99))],
            counter: (1, Some(0x1_2a05_f200)),
        };
        assert_eq!(
            text(setup2(&two)),
            "%SETUP2 7ff 2 1 3 4 155 10f0900 100501 1110701 120600 3 9 1 0 1 4 1 1 0 1 2 0 1 25 1004 4d2 -39 1 a -3 2bc -63 1 2a05f200 1\r\n"
        );
        let three = Setup3 {
            path: [4, 1, 2, 0, 255, 3],
            on_ms: 0x1_0000_fde8,
            upgrade: 1,
            seg: (8, 16, true, 5, 2, 0x2_0001_e240),
            about: Some(("12345", "product", 0x1234, Some((7, 9)), 0x3_0000_0064)),
            image: Some((false, 0x51, 0x55, 3, 0x1235, 6, Some(4))),
            note: Some((true, "Saved \"x\"")),
            armed: Some(2),
            item_note: Some((11, "Run\\ning")),
        };
        assert_eq!(
            text(setup3(&three)),
            "%SETUP3 5 12345 7 product 9 Saved \"x\" 8 Run\\ning 7f 4 1 2 0 ff 3 fde8 1 1 8 10 1 5 2 1e240 2 1234 7 9 64 3 0 51 55 3 1235 6 1 2 b 4\r\n"
        );
    }
}
