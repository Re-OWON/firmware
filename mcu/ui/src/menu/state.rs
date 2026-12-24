//! The `Menu` navigation state, its key handling and the instrument effects.
use super::*;
use fpgamap::chan_math::LaneOwner;

const MENU_TIME_MS: [u32; 5] = [5_000, 10_000, 20_000, 30_000, 60_000];

/// A confirming second press counts only this long after the first (key bounce / a nervous double tap
/// must not turn one press into arm + confirm; the keypad debounce is ~9 ms).
pub const CONFIRM_MIN_MS: u32 = 400;

/// Menu depth: top menu + two submenu levels (Measure > Decode > Setup; the others use one).
const DEPTH: usize = 3;

/// The path with only the top menu `def` open.
fn open_top(def: &'static MenuDef) -> [Option<(&'static MenuDef, u8)>; DEPTH] {
    let mut p = [None; DEPTH];
    p[0] = Some((def, 0));
    p
}

/// `Menu::path_code`: the slot of the last open level.
pub const PATH_END: u8 = 0xFF;

/// The menu's navigation state: the open path, the confirm prompt, notes, the selected channel, the arrow focus, the
/// Type list popup. The option values it shows and sets are the model's (`UserSettings`, R3) and the FFT items show
/// the FFT view's options (owner: the shadow's view config, R3): a key or a draw borrows them.
#[derive(Clone)]
pub struct Menu {
    path: [Option<(&'static MenuDef, u8)>; DEPTH],
    /// Slot (0..3) waiting for its confirming second press, and the time of the first press; or (the peek
    /// list) the Choice slot whose peek list is up and the time of its last step (one storage: the Menu size guard
    /// below has no slack, review).
    pub(super) armed: Option<Armed>,
    last_key_ms: u32,
    /// Result text of an action that runs on after the key (screenshot: "Saving", "Saved", an error), shown in the box
    /// of the item with that Act until the next key.
    note: Option<(Act, &'static str)>,
    /// The channel the vertical controls act on (0 = CH1, 1 = CH2): the last channel menu opened; it stays when the
    /// menu closes (manual p12: "press the CH1/CH2 key to select the channel", then the direction keys).
    channel: u8,
    /// What the arrows act on: set by the CH1/2, HOR, Trig keys and the Cursor / FFT rows, unchanged by
    /// a menu close, the Mode key and any other key; power-up CH1; not saved in the settings.
    focus: fpgamap::focus::FocusState,
    /// The Type list popup (`Item::Checklist`) is open over its box; the highlighted entry is `Setting::MeasureType`.
    pub(super) list_open: bool,
    /// Time since power-on in ms (fw uptime, `Info::TurnedOn`).
    pub(super) on_ms: u64,
    /// The update flag as the fw last read it (`set_upgrade`).
    pub(super) upgrade: UpgradeState,
    /// A confirm panel was cancelled by a key the menu hands back (`Ignored`): the caller redraws (`panel_cancelled`).
    cancelled: bool,
    /// The segmented record's state as the fw last gave it (`set_segments`).
    seg: SegState,
    /// The decode event list's selected entry (fpgamap::decode_table::Cursor::sel, little-endian bytes: the Menu's
    /// padding, no 2-byte alignment); the table shows its page, the fw asks the decode job for that page each pass.
    list_sel: [u8; 2],
}

/// What `Menu::armed` holds: a confirm prompt, or the peek list of a Choice slot (fresh look only); the slot
/// (0..3) and the time of the first press (Confirm) / of the last step (Peek).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Armed {
    Confirm(u8, u32),
    Peek(u8, u32),
}

/// How long a peek list stays up after the last step.
pub const PEEK_MS: u32 = 1500;

/// The Hold item's note when a press is refused (the FFT view shows CH1+CH2).
const HOLD_REFUSED: &str = "FFT CH1+2";

/// The F keys (cell k of the scope's status cells: CH1, CH2, HOR, TRIG) and the TOP key of each cell.
const CELL_KEYS: [(Key, Key); 4] =
    [(Key::F1, Key::Ch1), (Key::F2, Key::Ch2), (Key::F3, Key::Hor), (Key::F4, Key::Trigger)];

/// What the menu and the readout show of a segmented record, packed in 7 bytes of alignment 1 (RAM, the
/// menu is copied into the drawn state; 7 bytes fit the Menu's padding, 8 grew Menu and screen::Drawn by 8 each).
/// `bits` = a little-endian u16: held (bit 15), log2(effective count) (12..=14), log2(capacity) (9..=11), finished
/// segments 0..=16 (0x1C seg_count; 4..=8), the selected index k 0..=15 (0-based, held; 0..=3); `ts` = ts[k] in
/// recorder clocks, 40 bits little-endian.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct SegState {
    bits: [u8; 2],
    ts: [u8; 5],
}

impl SegState {
    const HELD: u16 = 1 << 15;
    const COUNT_SHIFT: u32 = 12;
    const MAX_SHIFT: u32 = 9;
    const FINISHED_SHIFT: u32 = 4;
    const NONE: SegState = SegState { bits: [0; 2], ts: [0; 5] };

    fn word(&self) -> u16 {
        u16::from_le_bytes(self.bits)
    }

    fn held(&self) -> bool {
        self.word() & Self::HELD != 0
    }

    /// log2 of the capacity (`SegShown::max`).
    fn max_log2(&self) -> u8 {
        (self.word() >> Self::MAX_SHIFT & 7) as u8
    }

    fn count_log2(&self) -> u8 {
        (self.word() >> Self::COUNT_SHIFT & 7) as u8
    }

    fn finished(&self) -> u8 {
        (self.word() >> Self::FINISHED_SHIFT & 0x1F) as u8
    }

    fn k(&self) -> u8 {
        (self.word() & 0xF) as u8
    }

    fn ts_clocks(&self) -> u64 {
        let mut b = [0u8; 8];
        b[..5].copy_from_slice(&self.ts);
        u64::from_le_bytes(b)
    }
}

// RAM guard (static budget, fw stack-frame check): the 7-byte segment state lives in the Menu's padding (the Menu is
// in the UI state and copied into screen::Drawn); 8 bytes made it 80.
#[cfg(target_pointer_width = "32")]
const _: () = assert!(core::mem::size_of::<Menu>() <= 72);

/// The recorder's core clock period in ns (8 ns timestamp resolution).
pub const SEG_CLOCK_NS: u64 = 8;

/// What the "Seg k/N" readout and the Segment item show (`Menu::segments`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SegShown {
    /// Effective segment count of the record in use (a power of two, 1 = segments inactive): the N of "Seg k/N"
    /// while filling.
    pub count: u8,
    /// The most segments the setup allows at the largest choice (`acq::seg_log2_of` with choice 16; a power of two, 1 =
    /// none, e.g. deep / roll): the "Segments" item shows its choice clamped to it and wraps at it.
    pub max: u8,
    pub held: bool,
    /// Finished segments (SEG_COUNT): the filling k is `finished + 1`, the held N.
    pub finished: u8,
    /// Held: the selected segment index (0-based, SEG_SEL; shown + 1).
    pub k: u8,
    /// Held: ts[k] in recorder clocks (`SEG_CLOCK_NS` each).
    pub ts_clocks: u64,
}

/// How the drawing of a menu differs from an earlier one (`Menu::drawn_change`, ui::screen::dirty).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuChange {
    Same,
    /// Only the open bar's text (the Turned-on minute, the Upgrade state): the bar rows.
    Bar,
    /// Anything else (path, values, focus, notes, panels): the menu reaches into the whole screen.
    All,
}

impl Menu {
    /// Compare what `draw` (and the widgets reading the menu) show against `old`; key times and the cancel flag are
    /// not drawn.
    /// The model the menu shows is compared by the caller (ui::screen::dirty: `UserSettings`, the FFT view).
    pub fn drawn_change(&self, old: &Menu) -> MenuChange {
        let path = self.path.iter().zip(&old.path).all(|(a, b)| match (a, b) {
            (None, None) => true,
            (Some((d, i)), Some((e, j))) => core::ptr::eq(*d, *e) && i == j,
            _ => false,
        });
        if !path
            || self.armed != old.armed
            || self.note != old.note
            || self.channel != old.channel
            || self.focus != old.focus
            || self.list_open != old.list_open
            || self.seg != old.seg
        {
            return MenuChange::All;
        }
        let minute = self.on_ms / 60_000 != old.on_ms / 60_000 && self.shows_turned_on();
        let upgrade = self.upgrade != old.upgrade && self.is_open();
        if minute || upgrade { MenuChange::Bar } else { MenuChange::Same }
    }
}

impl Default for Menu {
    fn default() -> Self {
        Self::new()
    }
}

impl Menu {
    /// Closed, focus CH1 (power-up).
    pub const fn new() -> Self {
        Self {
            path: [None; DEPTH],
            armed: None,
            last_key_ms: 0,
            note: None,
            channel: 0,
            focus: fpgamap::focus::FocusState::POWER_UP,
            list_open: false,
            on_ms: 0,
            upgrade: UpgradeState::Idle,
            cancelled: false,
            seg: SegState::NONE,
            list_sel: [0; 2],
        }
    }

    /// The fw's view of the segmented record (`SegShown`: counts are rounded down to powers of two, <= 16;
    /// `k` <= count - 1). True = it changed (the caller redraws; `drawn_change` says All).
    pub fn set_segments(&mut self, v: SegShown) -> bool {
        let log2 = |n: u8| (n.clamp(1, 16).ilog2() as u8) & 7;
        let (max, count) = (log2(v.max), log2(v.count).min(log2(v.max)));
        let (finished, k) = (v.finished.min(1 << count), v.k.min((1 << count) - 1));
        let word = if v.held { SegState::HELD } else { 0 }
            | u16::from(count) << SegState::COUNT_SHIFT
            | u16::from(max) << SegState::MAX_SHIFT
            | u16::from(finished) << SegState::FINISHED_SHIFT
            | u16::from(k);
        let ts = (v.ts_clocks & 0xFF_FFFF_FFFF).to_le_bytes();
        let new = SegState { bits: word.to_le_bytes(), ts: [ts[0], ts[1], ts[2], ts[3], ts[4]] };
        let changed = new != self.seg;
        self.seg = new;
        changed
    }

    /// The decode event list's cursor (`set_list_cursor`; 0 = the first entry).
    pub fn list_cursor(&self) -> fpgamap::decode_table::Cursor {
        fpgamap::decode_table::Cursor { sel: u16::from_le_bytes(self.list_sel) }
    }

    /// Move the event list's cursor; true = it changed (the caller redraws).
    pub fn set_list_cursor(&mut self, c: fpgamap::decode_table::Cursor) -> bool {
        let new = c.sel.to_le_bytes();
        let changed = new != self.list_sel;
        self.list_sel = new;
        changed
    }

    pub fn segments(&self) -> SegShown {
        let s = self.seg;
        SegShown {
            count: 1 << s.count_log2(),
            max: 1 << s.max_log2(),
            held: s.held(),
            finished: s.finished(),
            k: s.k(),
            ts_clocks: s.ts_clocks(),
        }
    }

    /// The uptime the Turned-on item (and the About page) shows. True = the shown minute changed.
    pub fn set_on_ms(&mut self, ms: u64) -> bool {
        let changed = ms / 60_000 != self.on_ms / 60_000;
        self.on_ms = ms;
        changed
    }

    pub fn on_ms(&self) -> u64 {
        self.on_ms
    }

    /// An `Info::TurnedOn` item is on the open page (a new minute redraws the bar).
    pub fn shows_turned_on(&self) -> bool {
        self.page_shows(|i| matches!(i, Item::Info { info: Info::TurnedOn, .. }))
    }

    /// The update flag the fw read (status page word 2). True = it changed and the Upgrade item is on the open page
    /// (redraw the bar).
    pub fn set_upgrade(&mut self, state: UpgradeState) -> bool {
        let changed = state != self.upgrade;
        self.upgrade = state;
        changed && self.page_shows(|i| matches!(i, Item::Action { act: Act::Upgrade, .. }))
    }

    /// The "Segments" option shown: the choice clamped to the effective count (Off while no segments are possible).
    pub(super) fn seg_option(&self, u: &UserSettings) -> u8 {
        u.seg_choice().min(self.seg.max_log2())
    }

    pub fn upgrade(&self) -> UpgradeState {
        self.upgrade
    }

    /// An item matching `is` is on the open page.
    fn page_shows(&self, is: impl Fn(&Item) -> bool) -> bool {
        self.current().is_some_and(|(def, page)| def.pages[page as usize].iter().any(is))
    }

    /// What the arrows act on (the stored focus).
    ///
    /// CURSOR with Cursor Type None has no line to move (Type set to None by `set_values`: SCPI, a settings recall, Factory
    /// default): derived here, at read time, so every set path is covered, the arrows go to the focus before.
    pub fn focus(&self, u: &UserSettings) -> fpgamap::focus::Focus {
        let f = self.focus.focus();
        if f == fpgamap::focus::Focus::Cursor && u.get(Setting::CursorType) == 0 {
            self.focus.before()
        } else {
            f
        }
    }

    /// The focus a host render draws (uirender --scope with the console `FOCUS?` reply); the fw sets it only
    /// through keys and `fft_switched`.
    pub fn set_focus(&mut self, f: fpgamap::focus::Focus) {
        self.focus = fpgamap::focus::FocusState::of(f);
    }

    /// An FFT on/off from outside the menu (console FFT view, SCPI): the focus follows the On/Off.
    pub fn fft_switched(&mut self, on: bool) {
        self.focus = self.focus.after(fpgamap::focus::FocusEvent::FftSwitched(on));
    }

    /// The Type list popup is open (the draw and the fw redraw rules).
    pub fn list_open(&self) -> bool {
        self.list_open
    }

    /// The selected channel (0 = CH1, 1 = CH2), see `channel`.
    pub fn selected_channel(&self) -> usize {
        self.channel as usize
    }

    pub fn is_open(&self) -> bool {
        self.path[0].is_some()
    }

    /// Close every level (the Mode key leaves an overlay).
    pub fn close(&mut self) {
        self.path = [None; DEPTH];
        self.list_open = false;
        self.disarm();
    }

    /// One key on the DMM / GEN screen (`app::key_route::KeyRoute::Overlay`): the System key opens the System
    /// menu (GEN: the Save key the `SAVE_GEN` menu); the same key closes it, Return goes up one level, F1..F4 act on the
    /// shown items. While an overlay is open the key is swallowed otherwise (`Ignored`: the mode screen gets no key, no
    /// scope menu opens).
    pub fn overlay_key(
        &mut self,
        u: &mut UserSettings,
        fft: fpgamap::fft::MenuOptions,
        key: Key,
        now_ms: u32,
        gen_screen: bool,
    ) -> Event {
        match key {
            Key::Save if gen_screen => {
                self.last_key_ms = now_ms;
                self.note = None;
                let same = matches!(self.path[0], Some((open, _)) if core::ptr::eq(open, &raw const SAVE_GEN));
                self.close();
                if !same {
                    self.path = open_top(&SAVE_GEN);
                }
                Event::Redraw
            }
            Key::System | Key::F1 | Key::F2 | Key::F3 | Key::F4 | Key::Return
                if self.is_open() || key == Key::System =>
            {
                self.key(u, fft, key, now_ms)
            }
            _ => Event::Ignored,
        }
    }

    /// The open path as numbers the console reads back (`SETUP3?`): `[top + 1 (0 = closed), page, slot, page, slot, page]`; a
    /// slot is the Sub item of that level's page that opened the next level, `PATH_END` on the last open level.
    pub fn path_code(&self, u: &UserSettings) -> [u8; 6] {
        let mut out = [0, 0, PATH_END, 0, PATH_END, 0];
        let Some((top, _)) = self.path[0] else { return out };
        out[0] = TOP.iter().position(|(_, d)| core::ptr::eq(*d, top)).map_or(0, |i| i as u8 + 1);
        for l in 0..DEPTH {
            let Some((def, page)) = self.path[l] else { break };
            out[2 * l + 1] = page;
            let Some((next, _)) = self.path.get(l + 1).copied().flatten() else { break };
            let slot = shown_page_for(def, page, u).iter().position(|i| match *i {
                Item::Sub { menu, .. } => core::ptr::eq(
                    next,
                    if core::ptr::eq(menu, &raw const MEASURE_DECODE) {
                        decode_def(u.decode())
                    } else {
                        menu
                    },
                ),
                _ => false,
            });
            out[2 * l + 2] = slot.map_or(PATH_END, |s| s as u8);
        }
        out
    }

    /// The menu `path_code` describes, reached the way the keys reach it (top key, then the Sub slot's F key) on a copy of the settings `u`; None = a code
    /// no menu has. `list` = the Type list popup is open.
    pub fn from_path_code(
        code: [u8; 6],
        u: &UserSettings,
        fft: fpgamap::fft::MenuOptions,
        list: bool,
    ) -> Option<Menu> {
        let mut m = Menu::new();
        if code[0] == 0 {
            return Some(m);
        }
        let mut scratch = *u;
        m.key(&mut scratch, fft, TOP.get(code[0] as usize - 1)?.0, 0);
        for l in 0..DEPTH {
            let (def, _) = m.path[l]?;
            if code[2 * l + 1] as usize >= def.pages.len() {
                return None;
            }
            m.path[l] = Some((def, code[2 * l + 1]));
            if l + 1 < DEPTH && code[2 * l + 2] != PATH_END {
                let key =
                    [Key::F1, Key::F2, Key::F3, Key::F4].get(code[2 * l + 2] as usize).copied()?;
                m.key(&mut scratch, fft, key, 0);
                m.path[l + 1]?;
            } else {
                break;
            }
        }
        m.list_open = list;
        Some(m)
    }

    /// The current (menu, page) or None when closed.
    pub fn current(&self) -> Option<(&'static MenuDef, u8)> {
        self.path.iter().rev().flatten().next().copied()
    }

    /// Show `text` in the box of the item with `act` (redraw the bar after this).
    pub fn set_note(&mut self, act: Act, text: &'static str) {
        self.note = Some((act, text));
    }

    /// Remove the item-box note of `act` (its result moved to the note line, `note::Note`; no other act's note goes).
    pub fn clear_note(&mut self, act: Act) {
        if self.note.is_some_and(|(a, _)| a == act) {
            self.note = None;
        }
    }

    pub fn note(&self, act: Act) -> Option<&'static str> {
        self.note.filter(|(a, _)| *a == act).map(|(_, t)| t)
    }

    /// The item-box note and the act whose box shows it (the console `SETUP3?` reply carries it).
    pub fn note_shown(&self) -> Option<(Act, &'static str)> {
        self.note
    }

    /// The slot whose confirm prompt is up (a peek list is not a prompt).
    pub fn armed(&self) -> Option<u8> {
        match self.armed {
            Some(Armed::Confirm(slot, _)) => Some(slot),
            _ => None,
        }
    }

    /// Host tests: the slot whose peek list is up (`None` while no peek is open).
    #[cfg(test)]
    pub(crate) fn peek_slot(&self) -> Option<u8> {
        match self.armed {
            Some(Armed::Peek(slot, _)) => Some(slot),
            _ => None,
        }
    }

    /// The confirm question and the peek list are gone (their key, another key, Return, menu time). True = a confirm
    /// question was up (a peek list never counts: closing it changes no returned Event).
    fn disarm(&mut self) -> bool {
        matches!(self.armed.take(), Some(Armed::Confirm(..)))
    }

    /// True once after a key cancelled a confirm panel and was handed back (`Ignored`): the key may change nothing
    /// visible, the panel still has to go.
    pub fn panel_cancelled(&mut self) -> bool {
        core::mem::take(&mut self.cancelled)
    }

    fn level(&self) -> usize {
        self.path.iter().flatten().count()
    }

    /// A key press at `now_ms` on the model `u` (the option values it sets) with the FFT view's options `fft` (what the
    /// Measure > FFT items show; an FFT item press reports `Event::Fft`, the owner of the view applies it).
    pub fn key(
        &mut self,
        u: &mut UserSettings,
        fft: fpgamap::fft::MenuOptions,
        key: Key,
        now_ms: u32,
    ) -> Event {
        self.last_key_ms = now_ms;
        self.note = None;
        let key = match key {
            // CH1/2 rule: an open channel menu switches to the other one; with no
            // channel menu open the first press reopens the last selected channel (from power-up CH1, as before).
            Key::Chan if matches!(self.path[0], Some((open, _)) if core::ptr::eq(open, &raw const CH1)) => {
                Key::Ch2
            }
            Key::Chan if matches!(self.path[0], Some((open, _)) if core::ptr::eq(open, &raw const CH2)) => {
                Key::Ch1
            }
            Key::Chan if self.channel == 1 => Key::Ch2,
            Key::Chan => Key::Ch1,
            k => k,
        };
        // With no menu open, Fk acts on the status cell k (CH1, CH2, HOR,
        // TRIG): the first press moves the arrow focus to that cell (as its TOP key would, without the menu); a press
        // on the cell that already has the focus is its TOP key (opens that menu).
        let key = match CELL_KEYS.iter().find(|(f, _)| *f == key) {
            Some(&(_, top)) if self.path[0].is_none() => {
                let cell = match top {
                    Key::Ch1 => fpgamap::focus::Focus::Channel(0),
                    Key::Ch2 => fpgamap::focus::Focus::Channel(1),
                    Key::Hor => fpgamap::focus::Focus::Horizontal,
                    _ => fpgamap::focus::Focus::Trigger,
                };
                if self.focus(u) != cell {
                    let def = TOP.iter().find(|(k, _)| *k == top).map_or(&TRIGGER, |t| t.1);
                    if top == Key::Ch1 || top == Key::Ch2 {
                        self.channel = u8::from(top == Key::Ch2);
                    }
                    self.focus_key(def);
                    return Event::Redraw;
                }
                top
            }
            _ => key,
        };
        if let Some(&(_, def)) = TOP.iter().find(|(k, _)| *k == key) {
            self.disarm();
            self.list_open = false;
            if core::ptr::eq(def, &raw const CH1) {
                self.channel = 0;
            } else if core::ptr::eq(def, &raw const CH2) {
                self.channel = 1;
            }
            if matches!(self.path[0], Some((open, _)) if core::ptr::eq(open, def))
                && self.level() == 1
            {
                self.path = [None; DEPTH]; // same key closes: the focus stays
            } else {
                self.path = open_top(def);
                self.focus_key(def);
            }
            return Event::Redraw;
        }
        // The decode event list (List On) takes the arrows, menu open or closed (not while the Type popup or a peek list
        // has them): the fw moves its selection / jumps (menu_act_run)
        let peek_up =
            matches!(self.armed, Some(Armed::Peek(_, at)) if now_ms.wrapping_sub(at) < PEEK_MS);
        if let Some(a) = list_act(u, key).filter(|_| !self.list_open && !peek_up) {
            self.cancelled |= self.disarm();
            return Event::Do(a);
        }
        let Some((def, page)) = self.current() else { return Event::Ignored };
        if self.list_open {
            if let Some(event) = self.list_key(u, key, def, page) {
                return event;
            }
        }
        if let Some(event) = self.peek_key(u, fft, key, now_ms) {
            return event;
        }
        let slot = match key {
            Key::F1 => 0u8,
            Key::F2 => 1,
            Key::F3 => 2,
            Key::F4 => 3,
            Key::Return => {
                // Manual 'otherwise press the Return key': Return on the confirm prompt only cancels it.
                if self.disarm() {
                    return Event::Redraw;
                }
                let l = self.level();
                self.path[l - 1] = None;
                return Event::Redraw;
            }
            // Every other key cancels the confirm and then does its job (the caller's: Auto, Run/Stop, arrows).
            _ => {
                self.cancelled |= self.disarm();
                return Event::Ignored;
            }
        };
        // a confirm prompt waits for this press; a peek list closes (a Choice press below opens it again)
        let armed = match self.armed.take() {
            Some(Armed::Confirm(s, at)) => Some((s, at)),
            _ => None,
        };
        match shown_page_for(def, page, u)[slot as usize] {
            Item::Empty | Item::Info { .. } => {
                if armed.is_some() {
                    Event::Redraw
                } else {
                    Event::Ignored
                }
            }
            Item::Choice { setting, options, .. } => {
                self.choice_step(u, setting, options.len(), slot, false, now_ms)
            }
            Item::Radio { setting, value, .. } => {
                u.set(setting, value);
                Event::Set(setting, value)
            }
            Item::Checklist { .. } => {
                // The first press opens the popup and changes nothing
                self.list_open = true;
                Event::Redraw
            }
            Item::Field { item, .. } => {
                let event = self.field_step(u, fft, item, false);
                // A Field with a list peeks as a Choice does (the press acts exactly as without it)
                self.field_peek(u, slot, item, now_ms);
                event
            }
            // Armed: one press disarms, no confirm (the safe direction; arming keeps the confirm below).
            Item::Action { act: Act::Upgrade, .. } if self.upgrade == UpgradeState::Armed => {
                Event::Do(Act::UpgradeDisarm)
            }
            // Go: the run bit, and the Trend lane for the plot (as a Trend press: Math / the FFT view off)
            Item::Action { act: Act::BodeGo, .. } => {
                let event = if u.trend() {
                    Event::Redraw
                } else {
                    self.field_step(u, fft, Field::Trend, false)
                };
                u.set_bode_running(true);
                event
            }
            Item::Action { act: Act::BodeStop, .. } => {
                u.set_bode_running(false);
                Event::Redraw
            }
            Item::Action { act, confirm, .. } => {
                match armed {
                    _ if !confirm => Event::Do(act),
                    Some((s, at)) if s == slot && now_ms.wrapping_sub(at) >= CONFIRM_MIN_MS => {
                        Event::Do(act)
                    }
                    Some((s, at)) if s == slot => {
                        self.armed = Some(Armed::Confirm(s, at)); // too soon: bounce / double tap, the prompt stays
                        Event::Ignored
                    }
                    _ => {
                        self.armed = Some(Armed::Confirm(slot, now_ms));
                        Event::Redraw
                    }
                }
            }
            Item::Sub { menu, .. } => {
                let l = self.level();
                // the Measure menu's Decode slot opens the menu of the protocol in use
                let menu = if core::ptr::eq(menu, &raw const MEASURE_DECODE) {
                    decode_def(u.decode())
                } else {
                    menu
                };
                if l < DEPTH {
                    self.path[l] = Some((menu, 0));
                }
                if core::ptr::eq(menu, &raw const CURSOR) {
                    let type_on = u.get(Setting::CursorType) != 0;
                    self.focus =
                        self.focus.after(fpgamap::focus::FocusEvent::CursorMenuOpened { type_on });
                }
                if core::ptr::eq(menu, &raw const MEASURE_FFT) {
                    // Measure > FFT opened while FFT is On -> focus FFT
                    self.focus = self
                        .focus
                        .after(fpgamap::focus::FocusEvent::FftMenuOpened { fft_on: fft_on(fft) });
                }
                Event::Redraw
            }
            Item::Next => {
                let l = self.level();
                // Next steps to the next page with a shown item (every menu, one rule)
                let n = def.pages.len() as u8;
                let mut next = (page + 1) % n;
                while next != page && !page_reachable(def, next, u) {
                    next = (next + 1) % n;
                }
                self.path[l - 1] = Some((def, next));
                Event::Redraw
            }
        }
    }

    /// One step of a Field item (cold: own section, out of the hot key path): an F press and the peek list's Down are the
    /// next option (`back` false), the peek list's Up the previous one (`back` true). Each step applies the
    /// side effects the forward press applies on reaching that value, never those of the values in between (Up from
    /// Math A+B to Off is one Math-off step, not three presses through AxB and A-B).
    /// HYPOTHESIS: Up = the step to the previous value; that step applies the forward press's rules
    /// for that value, the two-option items toggle (Up = Down), and an Up key on a Field of the
    /// original would show it wrong.
    #[inline(never)]
    fn field_step(
        &mut self,
        u: &mut UserSettings,
        fft: fpgamap::fft::MenuOptions,
        item: Field,
        back: bool,
    ) -> Event {
        // the next (previous) of `n` options cycling from `v`
        let step = |v: u8, n: u8| if back { (v + n - 1) % n } else { (v + 1) % n };
        match item {
            Field::Fft(item) => {
                // the view that is on after this step takes lane 1 (also from Math: Source leaves
                // the Math stream)
                let after = fft_after(fft, item, u.math() != 0, back);
                if fft_on(after) {
                    self.lane1_owner(u, after, LaneOwner::Fft);
                }
                self.fft_item_press(fft, item, back)
            }
            Field::Bode(i) => {
                u.set_bode(
                    i as usize,
                    step(u.bode(i as usize), fpgamap::bode::OPTION_COUNTS[(i as usize).min(2)]),
                );
                Event::Redraw
            }
            Field::DecodeList => {
                u.set_decode_list(!u.decode_list());
                Event::Redraw // the fw's decode_want reads it every pass
            }
            Field::Trend => {
                u.set_trend(!u.trend());
                if !u.trend() {
                    return Event::Redraw; // the fw reads `trend()` at every shadow start
                }
                // Trend on = lane 1 has one owner: Math off (the channel enables follow) and the FFT view off
                let had_math = u.math() != 0;
                if self.lane1_owner(u, fft, LaneOwner::Trend) {
                    return self.fft_item_press(fft, fpgamap::fft::MenuItem::OnOff, false); // the apply also re-reads Math off
                }
                if had_math {
                    return Event::Reapply;
                }
                Event::Redraw
            }
            Field::Math => {
                let was_off = u.math() == 0;
                u.set_math(step(u.math(), fpgamap::chan_math::MATH_OPTIONS.len() as u8));
                if u.math() != 0 {
                    // Math on takes lane 1 from Trend and from an FFT view of the channels (not an FFT of Math)
                    if self.lane1_owner(u, fft, LaneOwner::Math) {
                        return self.fft_item_press(fft, fpgamap::fft::MenuItem::OnOff, false);
                    }
                } else if !was_off && fft_of_math(fft) {
                    // Math off while the FFT shows the Math stream: the FFT source goes to CH1 (app: fft_math_guard)
                    self.note = Some((Act::Lane1, "FFT CH1"));
                }
                // the channel enables follow (UserSettings::choices: Math on = both on): a no-change Set re-applies
                Event::Reapply
            }
            Field::MathCutoff => {
                u.set_math_cutoff(step(
                    u.math_cutoff(),
                    fpgamap::chan_math::CUTOFF_OPTIONS.len() as u8,
                ));
                Event::Reapply // the shadow reads `math_packed()` again at its next start
            }
            Field::Invert(c) => {
                u.set_invert(c as usize, u.invert(c as usize) == 0);
                // the user Setup follows (UserSettings::choices -> put_choices): a no-change Set re-applies the menu
                Event::Reapply
            }
            Field::Hold => {
                // Refused while the FFT view shows CH1+CH2 (both lanes are the spectra), noted on the item
                if fft_on(fft) && fft_of_both(fft) {
                    self.note = Some((Act::Hold, HOLD_REFUSED));
                    return Event::Redraw;
                }
                // the fw reads `hold()` at every shadow start (Shadow::set_hold): a redraw is all the event says
                u.set_hold(step(u.hold(), fpgamap::hold::HOLD_OPTIONS.len() as u8));
                Event::Redraw
            }
            Field::OnFail => {
                u.set_on_fail_stop(!u.on_fail_stop());
                Event::Redraw
            }
            Field::Segments => {
                // from the shown (clamped) option, wrapping to Off after the setup's largest: every press changes what is
                // shown (with no segment possible, deep / roll: it stays Off)
                // HYPOTHESIS: Up skips the entries above the setup's largest as the press does;
                // they stay in the peek list (Up from Off lands on the largest, none possible: it
                // stays Off), and the original's peek list on such a setup would show it wrong.
                let (shown, max) = (self.seg_option(u), self.seg.max_log2());
                let to = match back {
                    false if shown >= max => 0,
                    false => shown + 1,
                    true if shown == 0 => max,
                    true => shown - 1,
                };
                u.set_seg_choice(to);
                Event::Do(Act::Segments)
            }
            Field::Segment => {
                if self.seg.held() && self.seg.finished() > 1 {
                    Event::Do(Act::SegmentNext)
                } else {
                    Event::Redraw
                }
            }
            Field::Show => {
                let next = step(u.show(), 4);
                u.set_show(next);
                Event::Set(Setting::MeasureOn, u8::from(next != 0))
            }
            Field::Decode(item) => {
                // the drawing and the decoder read `decode()` themselves; a serial trigger holds the options in its Setup
                let serial_trigger = u.get(Setting::TriggerType) == TrigKind::Serial as u8;
                u.set_decode(
                    item.put(u.decode(), step(item.get(u.decode()), item.options_in(u.decode()))),
                );
                if item == DecodeItem::OnOff {
                    // another protocol = another Input item and Setup
                    let l = self.level();
                    self.path[l - 1] = Some((decode_def(u.decode()), 0));
                }
                if serial_trigger { Event::Reapply } else { Event::Redraw }
            }
        }
    }

    /// After a step of the Field `item` on `slot` its peek list opens (or stays, restarted at `now_ms`)
    /// exactly when the slot still holds that Field with a list (two or more options; Decode keeps its item across the
    /// protocol's menu switch) and the step was not refused (Hold with the FFT of CH1+CH2); else it closes.
    fn field_peek(&mut self, u: &UserSettings, slot: u8, item: Field, now_ms: u32) {
        let listed = self.current().is_some_and(|(def, page)| {
            matches!(shown_page_for(def, page, u)[slot as usize], Item::Field { item: i, options, .. } if i == item && options.len() >= 2)
        });
        let refused = self.note == Some((Act::Hold, HOLD_REFUSED));
        self.armed = if listed && !refused { Some(Armed::Peek(slot, now_ms)) } else { None };
    }

    /// `owner` takes span lane 1 (`UserSettings::take_lane1`), what went off is noted on its item.
    /// true = the FFT view is on and must be pressed off (the caller's event).
    fn lane1_owner(
        &mut self,
        u: &mut UserSettings,
        fft: fpgamap::fft::MenuOptions,
        owner: LaneOwner,
    ) -> bool {
        let taken = u.take_lane1(owner, fft);
        let text = match taken.off {
            Some(LaneOwner::Trend) => "Trend off",
            Some(LaneOwner::Math) => "Math off",
            Some(LaneOwner::Fft) => "FFT off",
            Some(LaneOwner::Ch2) | None => "",
        };
        if !text.is_empty() {
            self.note = Some((Act::Lane1, text));
        }
        if taken.hold_off {
            self.note = Some((Act::Hold, "Normal"));
        }
        taken.off == Some(LaneOwner::Fft)
    }

    /// The console set the FFT view to `fft`: it takes lane 1 as its On key does, and the focus
    /// follows its On / Off.
    pub fn fft_view_set(&mut self, u: &mut UserSettings, fft: fpgamap::fft::MenuOptions) {
        if fft_on(fft) {
            self.lane1_owner(u, fft, LaneOwner::Fft);
        }
        self.fft_switched(fft_on(fft));
    }

    /// A press on a Measure > FFT item: the next option of its field, reported as `Event::Fft(item)`; the owner of the FFT
    /// view config applies it (app::controls::fft_item_store: the same `Fft` field the console FFT command writes,
    /// fpgamap::fft::MenuItem). Switching On / Off moves the focus. `back` (peek Up): the
    /// previous option, `Event::FftBack` (a two-option item toggles: `Event::Fft` as the press).
    #[inline(never)]
    fn fft_item_press(
        &mut self,
        fft: fpgamap::fft::MenuOptions,
        item: fpgamap::fft::MenuItem,
        back: bool,
    ) -> Event {
        let next = (item.get(fft) + 1) % item.options();
        if item == fpgamap::fft::MenuItem::OnOff {
            self.fft_switched(next == 1); // focus table: FFT On -> FFT, Off -> the focus before
        }
        if back && item.options() > 2 { Event::FftBack(item) } else { Event::Fft(item) }
    }

    /// A key while the Type list popup is open: Up / Down move the highlight, the list's F key checks
    /// the highlighted type and moves to the next one, Return closes the popup only; any other key closes it and acts
    /// (None: the caller handles the key as without a popup). The first check sets Measure On; a 7th check is
    /// refused with the "Max 6" note.
    #[inline(never)]
    fn list_key(
        &mut self,
        u: &mut UserSettings,
        key: Key,
        def: &'static MenuDef,
        page: u8,
    ) -> Option<Event> {
        let n = MEASURE_LIST.len() as u8;
        let at = (u.get(Setting::MeasureType)).min(n - 1);
        let slot = match key {
            Key::Return => {
                self.list_open = false;
                return Some(Event::Redraw);
            }
            Key::Up | Key::Down => {
                let next = if key == Key::Down { (at + 1) % n } else { (at + n - 1) % n };
                u.set(Setting::MeasureType, next);
                return Some(Event::Redraw);
            }
            Key::F1 => 0,
            Key::F2 => 1,
            Key::F3 => 2,
            Key::F4 => 3,
            _ => {
                self.list_open = false;
                return None;
            }
        };
        if !matches!(shown_page_for(def, page, u)[slot], Item::Checklist { .. }) {
            self.list_open = false;
            return None;
        }
        let measures = u.measures();
        let mut event = Event::Redraw;
        if at as usize == MEASURE_TYPES.len() {
            // Clear all: mask 0 (Measure stays as it is), the highlight wraps to the first type
            u.set_measures(0);
            u.set(Setting::MeasureType, 0);
            return Some(event);
        }
        let bit = 1 << (at as usize);
        if measures & bit != 0 {
            u.set_measures(measures & !bit);
        } else if measures.count_ones() < crate::measure_view::SHOWN_MAX {
            u.set_measures(measures | bit);
            if u.get(Setting::MeasureOn) == 0 {
                u.set(Setting::MeasureOn, 1);
                event = Event::Set(Setting::MeasureOn, 1);
            }
        } else {
            self.note = Some((Act::MeasureTypes, "Max 6"));
            return Some(Event::Redraw);
        }
        u.set(Setting::MeasureType, (at + 1) % n);
        Some(event)
    }

    /// A key while a peek list is up: Down = the next entry, Up = the previous one (the
    /// shown value, `Event::Set` as the F key; a Field: `field_step`, Down = one more press), each step
    /// restarting the PEEK_MS; None = no live peek or another key
    /// (the caller's path closes the list, then the key acts as today). On the DMM / GEN overlays Up / Down never come
    /// here (`overlay_key` swallows them). Inlined into `key` (the cold `Menu3key` section, fw memory.x).
    #[inline(always)]
    fn peek_key(
        &mut self,
        u: &mut UserSettings,
        fft: fpgamap::fft::MenuOptions,
        key: Key,
        now_ms: u32,
    ) -> Option<Event> {
        let (Some(Armed::Peek(slot, at)), Some((def, page))) = (self.armed, self.current()) else {
            return None;
        };
        if !matches!(key, Key::Up | Key::Down) || now_ms.wrapping_sub(at) >= PEEK_MS {
            return None;
        }
        match shown_page_for(def, page, u)[slot as usize] {
            Item::Choice { setting, options, .. } => {
                Some(self.choice_step(u, setting, options.len(), slot, key == Key::Up, now_ms))
            }
            Item::Field { item, .. } => {
                let event = self.field_step(u, fft, item, key == Key::Up);
                self.field_peek(u, slot, item, now_ms);
                Some(event)
            }
            _ => None,
        }
    }

    /// One step of the Choice `setting` (`n` options) shown at `slot`: forward (the F key, Down on a peek list) or
    /// `back` (Up); `Event::Set` of the new value. The F key and the peek list share it, so both skip alike.
    /// Inlined into `key` (the cold `Menu3key` section, fw memory.x).
    #[inline(always)]
    fn choice_step(
        &mut self,
        u: &mut UserSettings,
        setting: Setting,
        n: usize,
        slot: u8,
        back: bool,
        now_ms: u32,
    ) -> Event {
        let step = if back { n - 1 } else { 1 };
        let mut v = (u.get(setting) as usize).min(n - 1); // set() is unclamped
        // The step skips a refused entry (`UserSettings::allowed`) in the travel direction.
        // HYPOTHESIS: a refused entry stays in the peek list (shown); the original's peek list with
        // a refused entry would show it wrong.
        for _ in 0..n {
            v = (v + step) % n;
            if u.allowed(setting, v as u8) {
                break;
            }
        }
        let v = v as u8;
        if setting == Setting::CursorType {
            self.focus =
                self.focus.after(fpgamap::focus::FocusEvent::CursorTypeSet { type_on: v != 0 });
        }
        // a channel switch that leaves 64K with two (or no) channels stores 32K; the one Set event makes the fw
        // apply both (one restart)
        u.set(setting, v);
        // The options show over this cell for PEEK_MS after each step (the same slot = the next entry,
        // another Choice slot moves the list there)
        self.armed = Some(Armed::Peek(slot, now_ms));
        Event::Set(setting, u.get(setting)) // the stored value: `set` may refuse one
    }

    /// The menu key `def` was opened (not closed): the focus table rows CH1/2, HOR, Trig key.
    fn focus_key(&mut self, def: &'static MenuDef) {
        use fpgamap::focus::FocusEvent;
        let ev = if core::ptr::eq(def, &raw const CH1) {
            Some(FocusEvent::ChannelKey(0))
        } else if core::ptr::eq(def, &raw const CH2) {
            Some(FocusEvent::ChannelKey(1))
        } else if core::ptr::eq(def, &raw const HOR) {
            Some(FocusEvent::HorKey)
        } else if core::ptr::eq(def, &raw const TRIGGER) {
            Some(FocusEvent::TrigKey)
        } else {
            None
        };
        if let Some(ev) = ev {
            self.focus = self.focus.after(ev);
        }
    }

    /// Menu time: closes the bar `Setting::MenuTime` after the last key. True = closed now (redraw).
    pub fn tick(&mut self, u: &UserSettings, now_ms: u32) -> bool {
        // Same clamp as draw (last option for an index past the options).
        let limit = MENU_TIME_MS[(u.get(Setting::MenuTime) as usize).min(MENU_TIME_MS.len() - 1)];
        if self.is_open() && now_ms.wrapping_sub(self.last_key_ms) >= limit {
            self.close();
            return true;
        }
        // An expired peek list goes without a `true` (the menu stays open, no `menu_closed`): the redraw comes
        // from `drawn_change` (Sweep::track)
        if matches!(self.armed, Some(Armed::Peek(_, at)) if now_ms.wrapping_sub(at) >= PEEK_MS) {
            self.armed = None;
        }
        false
    }
}

/// The instrument side of the two menu actions that act at once (About, Upgrade): the fw implements it, host tests
/// count the calls. Kept small on purpose: every other menu event stays in the fw's `menu_key`.
pub trait Effects {
    fn about_open(&mut self);
    /// The battery reading every flash floor uses (mV as `BAT?` shows it, `BAT FORCE` applied; None = no reading).
    fn battery_mv(&mut self) -> Option<u32>;
    /// Set (true) or clear the bootloader's update flag; Err = the reply text with a leading space.
    fn set_update_flag(&mut self, armed: bool) -> Result<(), &'static str>;
}

/// Carry out `event` (the result of `Menu::key`) through `fx`. Returns the console note the `KEY` reply appends
/// (leading space; empty for every event without an effect).
/// Upgrade (confirmed): refused below the flash floor (`power_floor::flash_floor`, also when unreadable), else one
/// flag write. Disarm: one flag write, never refused on the battery (it only makes the next boot safer).
/// A written flag sets the Upgrade state at once (Armed / Idle: the box follows the flag without the fw's poll); a
/// failed write leaves the state and notes "ERR".
pub fn effects(menu: &mut Menu, event: Event, fx: &mut impl Effects) -> &'static str {
    use crate::power_floor::{Low, flash_floor};
    let written = |menu: &mut Menu,
                   result: Result<(), &'static str>,
                   state: UpgradeState,
                   ok: &'static str| match result {
        Ok(()) => {
            menu.set_upgrade(state);
            ok
        }
        Err(e) => {
            menu.set_note(Act::Upgrade, "ERR");
            e
        }
    };
    match event {
        Event::Do(Act::About) => {
            fx.about_open();
            ""
        }
        Event::Do(Act::Upgrade) => match flash_floor(fx.battery_mv()) {
            Err(low) => {
                menu.set_note(
                    Act::Upgrade,
                    if low == Low::NoReading { "Bat ?" } else { "Low bat" },
                );
                " ERR low battery"
            }
            Ok(()) => {
                let result = fx.set_update_flag(true);
                written(menu, result, UpgradeState::Armed, " ARMED")
            }
        },
        Event::Do(Act::UpgradeDisarm) => {
            let result = fx.set_update_flag(false);
            written(menu, result, UpgradeState::Idle, " DISARMED")
        }
        _ => "",
    }
}

/// The event list act of an arrow key while the list is shown (decode and List on): None = not a list key.
fn list_act(u: &UserSettings, key: Key) -> Option<Act> {
    if !(u.decode_list() && fpgamap::decode_menu::is_on(u.decode())) {
        return None;
    }
    match key {
        Key::Up => Some(Act::ListUp),
        Key::Down => Some(Act::ListDown),
        Key::Left => Some(Act::ListPageUp),
        Key::Right => Some(Act::ListPageDown),
        Key::LeftRight => Some(Act::ListJump),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;

    fn seg(count: u8) -> SegShown {
        SegShown { count, max: 4, held: false, finished: 1, k: 0, ts_clocks: 0 }
    }

    /// `drawn_change` answers All for a change of any one drawn field, Bar for a new Turned-on minute or the upgrade state,
    /// Same otherwise (the path compares the page too).
    #[test]
    #[expect(
        clippy::type_complexity,
        reason = "the tuple / closure type is the shape of one table row or callback, read once at this place; an alias used once only adds an indirection"
    )]
    fn drawn_change_answers_for_each_drawn_field() {
        let mut base = Menu::new();
        base.path[0] = Some((&SYSTEM_DISPLAY, 1)); // the page with the Turned-on item
        assert!(base.shows_turned_on());
        let one_field: [(&str, fn(&mut Menu)); 7] = [
            ("page", |m| m.path[0] = Some((&SYSTEM_DISPLAY, 0))),
            ("channel", |m| m.channel = 1),
            ("focus", |m| m.set_focus(fpgamap::focus::Focus::Horizontal)),
            ("list_open", |m| m.list_open = true),
            ("armed", |m| m.armed = Some(Armed::Confirm(0, 0))),
            ("note", |m| m.set_note(Act::Lane1, "x")),
            ("seg", |m| {
                m.set_segments(seg(4));
            }),
        ];
        for (what, change) in one_field {
            let mut new = base.clone();
            change(&mut new);
            assert_eq!(new.drawn_change(&base), MenuChange::All, "{what}");
            assert_eq!(base.drawn_change(&new), MenuChange::All, "{what}, reversed");
        }
        assert_eq!(base.drawn_change(&base.clone()), MenuChange::Same);
        // the Turned-on minute: a new minute redraws the bar rows, the same minute nothing
        for (from, to, want) in [
            (59_000, 60_000, MenuChange::Bar),
            (61_000, 62_000, MenuChange::Same),
            (0, 119_999, MenuChange::Bar),
        ] {
            let (mut old, mut new) = (base.clone(), base.clone());
            old.set_on_ms(from);
            new.set_on_ms(to);
            assert_eq!(new.drawn_change(&old), want, "{from} -> {to} ms");
        }
        // a page without the item shows no minute
        let (mut old, mut new) = (Menu::new(), Menu::new());
        old.path[0] = Some((&SYSTEM_DISPLAY, 0));
        new.path[0] = old.path[0];
        new.set_on_ms(60_000);
        assert_eq!(new.drawn_change(&old), MenuChange::Same);
        let mut up = base.clone();
        up.set_upgrade(UpgradeState::Armed);
        assert_eq!(up.drawn_change(&base), MenuChange::Bar);
    }

    /// Calls `body` in a thread and fails when it does not finish in time: a `Next` that never ends must fail the test
    /// instead of hanging it (the spinning thread dies with the test process).
    fn within_secs<T: Send + 'static>(secs: u64, body: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(body());
        });
        rx.recv_timeout(std::time::Duration::from_secs(secs))
            .expect("Next did not end within the time")
    }

    /// Every (menu, page) of the tree with its open path: the Sub items below the deepest level would need path[DEPTH].
    fn walk(
        path: &mut std::vec::Vec<&'static MenuDef>,
        out: &mut std::vec::Vec<(std::vec::Vec<&'static MenuDef>, u8)>,
    ) {
        let def = *path.last().unwrap();
        for (page, items) in def.pages.iter().enumerate() {
            out.push((path.clone(), page as u8));
            for item in items {
                if let Item::Sub { menu, .. } = *item {
                    assert!(path.len() < DEPTH, "{} has a Sub item at the deepest level", def.name);
                    path.push(menu);
                    walk(path, out);
                    path.pop();
                }
            }
        }
    }

    /// Next goes to the first page after this one with a shown item (cyclic), or stays when there is none; the tree has no
    /// Sub item at level DEPTH.
    #[test]
    fn next_reaches_the_first_reachable_page_and_ends() {
        let result = within_secs(20, || {
            let mut all = std::vec::Vec::new();
            for (_, def) in TOP {
                walk(&mut std::vec![def], &mut all);
            }
            let mut bad = std::vec::Vec::new();
            for serial in [false, true] {
                let mut u = UserSettings::new();
                if serial {
                    u.set(Setting::TriggerType, 6);
                }
                for (path, page) in &all {
                    let def = *path.last().unwrap();
                    if shown_page_for(def, *page, &u)[3] != Item::Next {
                        continue;
                    }
                    let mut m = Menu::new();
                    for (l, d) in path.iter().enumerate() {
                        m.path[l] = Some((*d, if l + 1 == path.len() { *page } else { 0 }));
                    }
                    let n = def.pages.len() as u8;
                    let want = (1..=n)
                        .map(|k| (page + k) % n)
                        .find(|&p| page_reachable(def, p, &u))
                        .unwrap_or(*page);
                    m.key(
                        &mut u,
                        fpgamap::fft::MenuItem::options_of(&fpgamap::fft::Fft::DEFAULT),
                        Key::F4,
                        0,
                    );
                    let got = m.current().map(|(d, p)| (d.name, p));
                    if got != Some((def.name, want)) {
                        bad.push(std::format!(
                            "{} page {page} serial {serial}: {got:?}, want page {want}",
                            def.name
                        ));
                    }
                }
            }
            bad
        });
        assert!(result.is_empty(), "{result:#?}");
    }
}
