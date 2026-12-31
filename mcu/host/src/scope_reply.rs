//! The `SETUP?` / `SETUP2?` / `SETUP3?` replies as the state `--scope` draws. A `%SETUP2` /
//! `%SETUP3` record and its keyword text (saved logs) are read by the same field table of the
//! console crate (reply/keys.rs `Setup2`, `Setup3`); a `%SETUP` record is read as its text.
use crate::raw_record;
use console::reply::fields::{BadWord, Fields, Rows, Source, of_record};
use console::reply::keys::{ImagePanel, Setup2, Setup3};
use scope_core::acq::{Depth, Slope, Sweep};
use scope_core::channel::ChannelId;
use scope_core::decode::job::Idle;
use scope_core::fe::Coupling;
use scope_core::fft::{Fft, Peak, RunPeak, Size, Source as FftSource, Window};
use scope_core::refwave::SLOTS;
use scope_core::setup::{AcqMode, Setup};
use scope_core::timebase::Tb;
use std::str::FromStr;
use ui::menu::{Act, SegShown, Setting, UserSettings};
use ui::refs::{Missing, RefShown};

/// The states the unit shows over the closed scope page (the `ui` flags of `SETUP2?`; `confirm` is
/// added by the replay of an armed prompt it cannot press). `Display` is the `held=` word of the
/// `SCOPE` line: `-` or the names in this field order, comma-joined.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Held {
    pub menu: bool,
    pub list: bool,
    pub seg: bool,
    pub about: bool,
    pub image: bool,
    pub selfcal: bool,
    pub note: bool,
    pub confirm: bool,
}

impl Held {
    /// No state is held.
    pub fn is_empty(&self) -> bool {
        *self == Held::default()
    }
}

impl std::fmt::Display for Held {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names = [
            (self.menu, "menu"),
            (self.list, "list"),
            (self.seg, "seg"),
            (self.about, "about"),
            (self.image, "image"),
            (self.selfcal, "selfcal"),
            (self.note, "note"),
            (self.confirm, "confirm"),
        ];
        if self.is_empty() {
            return f.write_str("-");
        }
        let up: Vec<&str> = names.iter().filter(|n| n.0).map(|n| n.1).collect();
        f.write_str(&up.join(","))
    }
}

/// The state of the three replies.
pub struct ScopeState {
    pub setup: Setup,
    pub running: bool,
    pub user: UserSettings,
    /// The decode job's idle reason.
    pub idle: Option<Idle>,
    pub cursors: ui::cursor::Cursors,
    /// `SETUP2?`: the FFT view, the REF slots, Hold = Mask runs.
    pub fft: Option<Fft>,
    pub refs: RefShown,
    pub mask: bool,
    /// The Mask readout (failed, tested), the FFT run's peak, each CH1+CH2 lane's peak, the counter
    /// (channel it measured, mHz).
    pub mask_counts: Option<scope_core::hold::MaskCounts>,
    pub fft_peak: Option<RunPeak>,
    pub fft_lanes: [Option<Peak>; 2],
    pub counter: (usize, Option<u64>),
    /// Names of the states the unit shows over the closed scope page.
    pub held: Held,
    /// `SETUP3?`: the detail of the held states (a caller reads it only while one is up).
    pub ui3: Option<Ui3>,
}

/// (serial, firmware, image id, v3 (map_rev, build), turned-on ms) of the About panel.
pub type AboutNote = (String, String, u16, Option<(u16, u16)>, u64);

/// The `SETUP3?` reply in the types of the ui crate, its texts owned.
pub struct Ui3 {
    pub path: [u8; 6],
    pub on_ms: u64,
    pub seg: SegShown,
    pub about: Option<AboutNote>,
    pub image: Option<ui::fpga_image::ImageNote>,
    /// (error tone, text).
    pub note: Option<(bool, String)>,
    /// The slot whose confirm prompt is up.
    pub armed: Option<u8>,
    pub item_note: Option<(Act, String)>,
}

/// The keyword whose value is refused.
type BadKey = String;

/// The text up to the closing quote of `s` (after the opening one), unescaped, and the rest.
fn take_quoted(s: &str) -> Option<(String, &str)> {
    let mut chars = s.char_indices();
    let mut out = String::new();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => return Some((out, &s[i + 1..])),
            '\\' => out.push(chars.next()?.1),
            c => out.push(c),
        }
    }
    None
}

/// The words of a `SETUP3` text, a quoted text as one; they end at a quote that is not closed.
fn words_of(text: &str) -> Vec<String> {
    let (mut words, mut rest) = (Vec::new(), text.trim_start());
    while !rest.is_empty() {
        let (word, after) = match rest.strip_prefix('"') {
            Some(quoted) => match take_quoted(quoted) {
                Some(t) => t,
                None => break,
            },
            None => {
                let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
                (rest[..end].to_string(), &rest[end..])
            }
        };
        words.push(word);
        rest = after.trim_start();
    }
    words
}

/// The words of a text reply as the source of a field table.
struct Words<'a> {
    words: &'a [String],
    at: usize,
    /// Marks around a name that are not part of it.
    quotes: &'static [char],
}

impl<'a> Words<'a> {
    fn next(&mut self) -> Result<&'a str, BadWord> {
        let w = self.words.get(self.at).ok_or(BadWord { field: "", value: 0 })?;
        self.at += 1;
        Ok(w)
    }
    fn num<T: FromStr>(&mut self) -> Result<T, BadWord> {
        self.next()?.parse().map_err(|_| BadWord { field: "", value: 0 })
    }
    /// A two-word flag: `yes` = true, `no` = false, any other word is refused (a typing error
    /// such as `True` must not read as the other state).
    fn flag(&mut self, yes: &str, no: &str) -> Result<bool, BadWord> {
        match self.next()? {
            w if w == yes => Ok(true),
            w if w == no => Ok(false),
            _ => Err(BadWord { field: "", value: 0 }),
        }
    }
    /// The value the next word names, by the `from_name` table of its type.
    fn named<T>(&mut self, from_name: fn(&str) -> Option<T>) -> Result<T, BadWord> {
        let name = self.next()?.trim_matches(self.quotes);
        from_name(name).ok_or(BadWord { field: "", value: 0 })
    }
}

impl<'a> Source<'a> for Words<'a> {
    fn word(&mut self) -> Result<u32, BadWord> {
        self.num()
    }
    fn signed(&mut self) -> Result<i32, BadWord> {
        self.num()
    }
    fn long(&mut self) -> Result<u64, BadWord> {
        self.num()
    }
    fn bytes(&mut self) -> Result<[u8; 4], BadWord> {
        Ok([self.num()?, self.num()?, self.num()?, self.num()?])
    }
    fn missing(&mut self) -> Result<Missing, BadWord> {
        self.named(Missing::from_name)
    }
    fn text(&mut self) -> Result<&'a str, BadWord> {
        self.next()
    }
    /// `-` = absent; the FFT view says `off` / `on`.
    fn present(&mut self) -> bool {
        let next = self.words.get(self.at).map_or("", String::as_str);
        self.at += usize::from(matches!(next, "-" | "off" | "on"));
        !matches!(next, "-" | "off")
    }
    fn skip<T: Fields<'a>>(&mut self) {}
}

/// The rows of the table `F` in `words` (any order, the last of a key counts); a row that lacks is
/// absent / 0, those from `required` on are an error.
fn rows_of_text<'a, F: Rows<'a>>(words: &'a [String], required: &str) -> Result<F, BadKey> {
    let absent = of_record(&vec![""; F::TEXTS], 0, &vec![0; F::WORDS]);
    let mut rows: F = absent.and_then(Result::ok).ok_or("reply")?;
    let mut from = Words { words, at: 0, quotes: &['"'] };
    let (mut key, mut seen) = (String::new(), Vec::new());
    while let Some(word) = words.get(from.at) {
        if F::KEYS.contains(&word.as_str()) {
            key.clone_from(word);
            from.at += 1;
        } else {
            key.push('+'); // the row that continues the value of the key before it
        }
        match rows.take_row(&key, &mut from) {
            Some(Ok(())) => seen.push(key.clone()),
            _ => return Err(word.clone()),
        }
    }
    let mut needed = F::KEYS.iter().skip_while(|k| **k != required).filter(|k| !k.ends_with('+'));
    match needed.find(|k| !seen.iter().any(|s| s == *k)) {
        Some(lacks) => Err((*lacks).to_string()),
        None => Ok(rows),
    }
}

impl Ui3 {
    fn of(r: &Setup3) -> Result<Self, BadKey> {
        let image = |p: &ImagePanel| ui::fpga_image::ImageNote {
            missing: p.missing,
            ready: p.ready,
            id: p.id,
            map_rev: p.map_rev,
            expect: p.expect,
            kind: r.image_kind,
        };
        let item_note = match r.item_note {
            Some((act, text)) => Some((Act::from_code(act).ok_or("bx")?, text.to_string())),
            None => None,
        };
        Ok(Ui3 {
            path: r.path,
            on_ms: r.on_ms,
            seg: r.seg,
            about: r
                .about
                .as_ref()
                .map(|a| (a.serial.into(), a.firmware.into(), a.image_id, a.v3, a.on_ms)),
            image: r.image.as_ref().map(image),
            note: r.note.map(|(error, text)| (error, text.to_string())),
            armed: r.armed,
            item_note,
        })
    }

    /// The text `SETUP3 mp .. bx ..`. The texts of saved logs have `up <n>` after the six numbers
    /// of `mp` and the one of `on`, the state of an Upgrade menu item: it is not read.
    fn of_text(raw: &str) -> Result<Self, String> {
        let mut words = words_of(raw);
        if words.len() > 11 && words[10] == "up" {
            words.drain(10..12);
        }
        rows_of_text(&words[1..], "mp")
            .and_then(|r| Ui3::of(&r))
            .map_err(|k| format!("SETUP3? reply: bad {k} in {raw:?}"))
    }
}

/// The FFT view of its option numbers.
fn fft_of(f: &console::reply::keys::FftView) -> Option<Fft> {
    Some(Fft {
        on: true,
        source: FftSource::Ch1.with_option(u8::try_from(f.source).ok()?),
        window: *[Window::Rect, Window::Hann, Window::FlatTop].get(usize::from(f.window))?,
        size: Size::from_code(u8::try_from(f.size).ok()?)?,
        zoom: u8::try_from(f.zoom).ok()?,
        start_bin: f.start_bin,
        ..Default::default()
    })
}

impl ScopeState {
    /// Takes the `SETUP2?` reply over.
    fn set_setup2(&mut self, r: &Setup2) -> Result<(), BadKey> {
        if let Some(f) = &r.fft {
            self.fft = Some(fft_of(f).ok_or("fft")?);
        }
        // a slot the unit has not wraps into another slot in `reported`: refuse it here
        if r.missing.is_some_and(|(slot, _)| usize::from(slot) >= SLOTS) {
            return Err("miss".to_string());
        }
        // the unit's shown state (no REF words are drawn here)
        self.refs = RefShown::reported(r.refs, r.missing);
        self.mask = r.mask;
        for (c, invert) in ChannelId::BOTH.into_iter().zip(r.invert) {
            self.user.set_invert(c, invert == 1);
            self.setup.ch[c.index()].invert = invert == 1;
        }
        if !self.setup.ch[1].on {
            // before Hold: with channel 2 on, Mask would end Trend
            self.user.set(Setting::Ch2Switch, 1);
        }
        self.user.set_hold(r.hold);
        self.user.set(Setting::Refresh, r.refresh);
        let h = &r.held;
        if usize::from(h.overlay) > 2 {
            return Err("ui".to_string());
        }
        self.held = Held {
            menu: h.menu,
            list: h.list,
            seg: h.seg,
            about: h.overlay == 1,
            image: h.overlay == 2,
            selfcal: h.selfcal,
            note: h.note,
            confirm: false,
        };
        self.mask_counts = r.mask_counts;
        self.fft_peak = r.fft_peak;
        self.fft_lanes = r.fft_lanes;
        self.counter = r.counter;
        Ok(())
    }

    /// The words of a `SETUP?` text after its tag; every key of a whole fw reply (`SETUP_KEYS`) is
    /// required, a cut text is refused naming the first key it lacks.
    fn of_setup(words: &[String]) -> Result<Self, BadKey> {
        let mut state = ScopeState {
            setup: Setup::default(),
            running: false,
            user: UserSettings::new(),
            idle: None,
            cursors: ui::cursor::Cursors::default(),
            fft: None,
            refs: RefShown::new(),
            mask: false,
            mask_counts: None,
            fft_peak: None,
            fft_lanes: [None; 2],
            counter: (0, None),
            held: Held::default(),
            ui3: None,
        };
        let mut from = Words { words, at: 0, quotes: &[] };
        let mut seen = Vec::new();
        while let Ok(key) = from.next() {
            let known = setup_value(&mut state.setup, key, &mut from)
                .and_then(|known| Ok(known || state.menu_value(key, &mut from)?));
            if known != Ok(true) {
                return Err(format!("bad {key}"));
            }
            seen.push(key);
        }
        match SETUP_KEYS.iter().find(|k| !seen.contains(k)) {
            Some(key) => Err(format!("missing {key}")),
            None => Ok(state),
        }
    }

    /// A `SETUP?` key of the run flag, the decode job, the cursors or the user settings;
    /// `false` = another key.
    fn menu_value(&mut self, key: &str, v: &mut Words) -> Result<bool, BadWord> {
        let user = &mut self.user;
        match key {
            "running" => self.running = v.flag("true", "false")?,
            "tac" => user.set(Setting::TriggerCoupling, u8::from(v.flag("1", "0")?)),
            "math" => user.set_math(v.num()?),
            "probe1" | "probe2" => {
                let option = match v.next()? {
                    "1" => 0,
                    "10" => 1,
                    _ => return Err(BadWord { field: "", value: 0 }),
                };
                let c = if key == "probe1" { Setting::Ch1Probe } else { Setting::Ch2Probe };
                user.set(c, option);
            }
            "dec" => {
                user.set_decode(scope_core::decode::menu::DecodeOptions::unpack(v.num()?));
            }
            "why" => {
                let word = v.next()?;
                // every `Idle` the firmware names in `SETUP?` (decode/job.rs `Idle::word`)
                let reasons = [
                    Idle::Off,
                    Idle::LoopHold,
                    Idle::NoSetup,
                    Idle::Peak,
                    Idle::InputOff,
                    Idle::Rate,
                    Idle::Flat,
                    Idle::NoFrames,
                ];
                let reason = reasons.into_iter().map(Some).chain([None]);
                let mut found = reason.filter(|r| Idle::word(*r) == word);
                self.idle = found.next().ok_or(BadWord { field: "", value: 0 })?;
            }
            "show" => user.set_show(v.num()?),
            "meas" => user.set_measures(v.num()?),
            "msrc" => user.set(Setting::MeasureSource, v.num()?),
            "cnt" => user.set(Setting::Counter, u8::from(v.flag("1", "0")?)),
            "cur" => {
                user.set(Setting::CursorType, v.num()?);
                user.set(Setting::CursorActive, v.num()?);
                let (rows, cols) = ([v.num()?, v.num()?], [v.num()?, v.num()?]);
                self.cursors = ui::cursor::Cursors { rows, cols };
            }
            "trend" => user.set_trend(v.flag("1", "0")?),
            "seg" => user.set_seg_choice(v.num()?),
            _ => return Ok(false),
        }
        Ok(true)
    }
}

/// The keys of a whole `SETUP?` text, in the order the fw writes them (console reply/keys.rs
/// `setup`, host raw_record.rs `setup`).
const SETUP_KEYS: [&str; 27] = [
    "tb", "running", "sweep", "trig", "lv", "ch1", "ch2", "depth", "hpos", "slope", "xy", "mode",
    "tac", "math", "cpl1", "cpl2", "probe1", "probe2", "dec", "why", "show", "meas", "msrc", "cnt",
    "cur", "trend", "seg",
];

/// A `SETUP?` key of the acquisition setup; `false` = another key.
fn setup_value(s: &mut Setup, key: &str, v: &mut Words) -> Result<bool, BadWord> {
    match key {
        "tb" => {
            s.tb = Tb::from_index(v.num::<u8>()?.into()).ok_or(BadWord { field: "", value: 0 })?;
        }
        "sweep" => s.sweep = v.named(Sweep::from_name)?,
        "trig" => {
            let c = v.num::<usize>()?.checked_sub(1).and_then(ChannelId::from_index);
            s.trig_source = c.ok_or(BadWord { field: "", value: 0 })?;
        }
        "lv" => s.trig_level_px = v.num()?,
        "ch1" | "ch2" => {
            let c = &mut s.ch[usize::from(key == "ch2")];
            c.on = v.flag("on", "off")?;
            let mut after = |mark: char| v.next().map(|w| w.strip_prefix(mark).unwrap_or(""));
            let bad = BadWord { field: "", value: 0 };
            let (Ok(range), Ok(pos)) = (after('r')?.parse(), after('p')?.parse()) else {
                return Err(bad);
            };
            (c.range, c.pos) = (range, pos);
        }
        "depth" => s.depth = v.named(Depth::from_name)?,
        "hpos" => s.h_pos_ps = v.num()?,
        "slope" => s.slope = v.named(Slope::from_name)?,
        "xy" => s.xy = v.flag("1", "0")?,
        "mode" => s.mode = v.named(AcqMode::from_name)?,
        "cpl1" | "cpl2" => {
            s.ch[usize::from(key == "cpl2")].coupling = v.named(Coupling::from_name)?;
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// The state of the reply operands of `--scope`: records and texts in any mix, the texts in the
/// order `SETUP`, `SETUP2`, `SETUP3` (one operand may hold all, or one word).
pub fn scope_state(operands: &[&str]) -> Result<ScopeState, String> {
    let (mut texts, mut setup2, mut ui3) = (Vec::new(), None, None);
    for op in operands {
        if op.starts_with("%SETUP2 ") {
            setup2 = Some((raw_record::table_of_record::<Setup2>(op)?, *op));
        } else if op.starts_with("%SETUP3 ") {
            let detail = Ui3::of(&raw_record::table_of_record(op)?);
            ui3 = Some(detail.map_err(|k| format!("SETUP3? reply: bad {k} in {op:?}"))?);
        } else {
            texts.push(raw_record::text_of_operand(op)?);
        }
    }
    let text = texts.join(" ");
    let (text, text3) = text.split_at(text.find("SETUP3 ").unwrap_or(text.len()));
    if !text3.is_empty() {
        ui3 = Some(Ui3::of_text(text3)?);
    }
    let words: Vec<String> = text.split_whitespace().map(String::from).collect();
    let (first, second) =
        words.split_at(words.iter().position(|w| w == "SETUP2").unwrap_or(words.len()));
    if first.first().is_none_or(|w| w != "SETUP") {
        return Err(format!("not a SETUP? reply: {text:?}"));
    }
    let mut state =
        ScopeState::of_setup(&first[1..]).map_err(|k| format!("SETUP? reply: {k} in {text:?}"))?;
    let (setup2, shown) = match setup2 {
        Some((r, op)) if second.is_empty() => (Ok(r), op),
        _ => (rows_of_text(second.get(1..).unwrap_or_default(), "mres"), text),
    };
    setup2
        .and_then(|r| state.set_setup2(&r))
        .map_err(|k| format!("SETUP2? reply: bad {k} in {shown:?}"))?;
    state.ui3 = ui3;
    Ok(state)
}
