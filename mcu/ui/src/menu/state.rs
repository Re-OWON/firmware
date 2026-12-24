//! The `Menu` navigation state and its key handling.
use super::item_note::ItemNote;
use super::*;
use fpgamap::chan_math::LaneOwner;

/// The lane 1 note when FFT of CH1+CH2 ends Math (or Trend) and a Hold mode in one press; each is
/// at most `softkeys::BOX_CHARS` glyphs.
const LANE_HOLD_MATH: &str = "Math+Hld off";
const LANE_HOLD_TREND: &str = "Trnd+Hld off";
const _: () = assert!(LANE_HOLD_MATH.len() <= crate::softkeys::BOX_CHARS);
const _: () = assert!(LANE_HOLD_TREND.len() <= crate::softkeys::BOX_CHARS);

// `follow_decode` tells the Decode menus by the id range: the nine protocols and the Off menu.
const _: () = assert!(
    MenuId::DecodeOff as usize - MenuId::MeasureDecode as usize + 1 == DECODE_MENUS.len() + 1
);

const MENU_TIME_MS: [u32; 5] = [5_000, 10_000, 20_000, 30_000, 60_000];
// One time per option of the "Menu time" item (`Menu::tick` clamps an index past them).
const _: () = assert!(MENU_TIME_MS.len() == defs::MENU_TIME_TEXT.len());

/// A confirming second press counts only this long after the first (key bounce / a nervous double tap
/// must not turn one press into arm + confirm; the keypad debounce is ~9 ms).
pub const CONFIRM_MIN_MS: u32 = 400;

/// Menu depth: top menu + two submenu levels (Measure > Decode > Setup; the others use one).
const DEPTH: usize = 3;

mod effects;
mod field;
mod lists;
mod press;

pub use effects::{Effects, FlagError, UpgradeResult, effects};
use lists::list_act;

/// The path with only the top menu `def` open.
fn open_top(def: &'static MenuDef) -> [Option<(&'static MenuDef, u8)>; DEPTH] {
    let mut p = [None; DEPTH];
    p[0] = Some((def, 0));
    p
}

/// The menu a Sub item pointing at `menu` opens: the Measure menu's Decode slot opens the menu of
/// the protocol in use.
fn opened_by(menu: &'static MenuDef, u: &UserSettings) -> &'static MenuDef {
    if menu.id == MenuId::MeasureDecode { decode_def(u.decode()) } else { menu }
}

/// `Menu::path_code`: the first word for the Save overlay of the GEN screen (the TOP menus are 1
/// to `TOP.len()`).
const OVERLAY_SAVE_GEN: u8 = TOP.len() as u8 + 1;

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
    note: Option<ItemNote>,
    /// The channel the vertical controls act on (0 = CH1, 1 = CH2): the last channel menu opened; it stays when the
    /// menu closes (manual p12: the CH1/CH2 keys pick the channel the direction keys act on).
    channel: u8,
    /// What the arrows act on: set by the CH1/2, HOR, Trig keys and the Cursor / FFT rows, unchanged by
    /// a menu close, the Mode key and any other key; power-up CH1; not saved in the settings.
    focus: fpgamap::focus::FocusState,
    /// The Type list popup (`Item::Checklist`) is open over its box.
    pub(super) list_open: bool,
    /// The highlighted entry of that popup (`MEASURE_LIST` index); it stays while the popup is closed.
    pub(super) type_at: u8,
    /// What the menu shows but does not own (`set_inputs`).
    pub(super) inputs: MenuInputs,
}

/// What `Menu::armed` holds: a confirm prompt, the peek list of a Choice slot (fresh look only), or
/// the F key that armed the Upgrade. The slot (0..3) and the time of the first press (Confirm), of
/// the last step (Peek) or of the confirming press (Upgrade: a press on it within
/// `CONFIRM_MIN_MS` is a bounce; any other key forgets it).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Armed {
    Confirm(u8, u32),
    Peek(u8, u32),
    Upgrade(u8, u32),
}

/// How long a peek list stays up after the last step.
pub const PEEK_MS: u32 = 1500;

/// The Hold item's note when a press is refused (the FFT view shows CH1+CH2).
const HOLD_REFUSED: &str = "FFT CH1+2";

/// The status cell over each F key (slot 0..=3): its top key, its menu and the focus it stands for.
const CELLS: [(Key, &MenuDef, fpgamap::focus::Focus); 4] = {
    use fpgamap::focus::Focus;
    [
        (Key::Ch1, &CH1, Focus::Channel(ChannelId::Ch1)),
        (Key::Ch2, &CH2, Focus::Channel(ChannelId::Ch2)),
        (Key::Hor, &HOR, Focus::Horizontal),
        (Key::Trigger, &TRIGGER, Focus::Trigger),
    ]
};

// RAM guard (fw stack-frame check): the menu is in the UI state and copied into screen::Drawn, twice
// in the frame of its update.
#[cfg(target_pointer_width = "32")]
const _: () = assert!(core::mem::size_of::<Menu>() <= 72);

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
    /// Compare what `draw` (and the widgets reading the menu) show against `old`; key times are not drawn.
    /// The model the menu shows is compared by the caller (ui::screen::dirty: `UserSettings`, the FFT view).
    pub fn drawn_change(&self, old: &Menu) -> MenuChange {
        if self.path != old.path
            || self.armed != old.armed
            || self.note != old.note
            || self.channel != old.channel
            || self.focus != old.focus
            || self.list_open != old.list_open
            || self.type_at != old.type_at
            || self.inputs.seg != old.inputs.seg
        {
            return MenuChange::All;
        }
        let minute = self.inputs.on_min() != old.inputs.on_min() && self.shows_turned_on();
        let upgrade = self.inputs.upgrade != old.inputs.upgrade && self.is_open();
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
            type_at: 0,
            inputs: MenuInputs::POWER_UP,
        }
    }

    /// An `Info::TurnedOn` item is on the open page (a new minute redraws the bar).
    pub fn shows_turned_on(&self) -> bool {
        self.page_shows(|i| matches!(i, Item::Info { info: Info::TurnedOn, .. }))
    }

    /// The "Segments" option shown: the choice clamped to the effective count (Off while no segments are possible).
    pub(super) fn seg_option(&self, u: &UserSettings) -> u8 {
        u.seg_choice().min(self.inputs.seg.max_log2())
    }

    /// An item matching `is` is on the open page.
    pub(super) fn page_shows(&self, is: impl Fn(&Item) -> bool) -> bool {
        self.current().is_some_and(|(def, page)| def.pages[page as usize].iter().any(is))
    }

    /// What the arrows act on (the stored focus).
    ///
    /// CURSOR with Cursor Type None has no line to move (Type set to None by `set_values`: SCPI, a settings recall, Factory
    /// default): derived here, at read time, so every set path is covered, the arrows go to the focus before.
    pub fn focus(&self, u: &UserSettings) -> fpgamap::focus::Focus {
        let f = self.focus.focus();
        if f == fpgamap::focus::Focus::Cursor && !u.cursor_type_on() {
            self.focus.before()
        } else {
            f
        }
    }

    /// The focus a host render draws (uirender --scope with the console `FOCUS?` reply); the fw sets it only
    /// through keys and `fft_switched`.
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_focus(&mut self, f: fpgamap::focus::Focus) {
        self.focus = fpgamap::focus::FocusState::of(f);
    }

    /// The highlighted entry of the Type list popup.
    #[cfg(any(test, feature = "test-support"))]
    pub fn type_highlight(&self) -> u8 {
        self.type_at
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
    ) -> KeyResult {
        match key {
            Key::Save if gen_screen => {
                self.last_key_ms = now_ms;
                self.note = None;
                let same = self.top() == Some(MenuId::SaveGen);
                self.close();
                if !same {
                    self.path = open_top(&SAVE_GEN);
                }
                Event::Redraw.into()
            }
            Key::System | Key::F1 | Key::F2 | Key::F3 | Key::F4 | Key::Return
                if self.is_open() || key == Key::System =>
            {
                self.key(u, fft, key, now_ms)
            }
            _ => Event::Ignored.into(),
        }
    }

    /// The open path as numbers the console reads back (`SETUP3?`): `[top + 1 (0 = closed), page, slot, page, slot, page]`; a
    /// slot is the Sub item of that level's page that opened the next level, `PATH_END` on the last open level.
    pub fn path_code(&self, u: &UserSettings) -> [u8; 6] {
        let mut out = [0, 0, PATH_END, 0, PATH_END, 0];
        let Some((top, _)) = self.path[0] else { return out };
        // the TOP menus count from 1; the GEN screen's Save overlay (not in TOP) is the one after
        // them
        out[0] =
            TOP.iter().position(|(_, d)| d.id == top.id).map_or(OVERLAY_SAVE_GEN, |i| i as u8 + 1);
        for l in 0..DEPTH {
            let Some((def, page)) = self.path[l] else { break };
            out[2 * l + 1] = page;
            let Some((next, _)) = self.path.get(l + 1).copied().flatten() else { break };
            let slot = shown_page_for(def, page, u).iter().position(|i| match *i {
                Item::Sub { menu, .. } => next.id == opened_by(menu, u).id,
                _ => false,
            });
            out[2 * l + 2] = slot.map_or(PATH_END, |s| s as u8);
        }
        out
    }

    /// The menu `path_code` describes, reached the way the keys reach it (top key, then the Sub slot's F key) on a copy of the settings `u`; None = a code
    /// no menu has. `list` = the Type list popup is open.
    #[cfg(any(test, feature = "test-support"))]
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
        if code[0] == OVERLAY_SAVE_GEN {
            m.path = open_top(&SAVE_GEN);
        } else {
            m.key(&mut scratch, fft, TOP.get(code[0] as usize - 1)?.0, 0);
        }
        for l in 0..DEPTH {
            let (def, _) = m.path[l]?;
            if code[2 * l + 1] as usize >= def.pages.len() {
                return None;
            }
            m.path[l] = Some((def, code[2 * l + 1]));
            if l + 1 < DEPTH && code[2 * l + 2] != PATH_END {
                let key = Key::F_KEYS.get(code[2 * l + 2] as usize).copied()?;
                m.key(&mut scratch, fft, key, 0);
                m.path[l + 1]?;
            } else {
                break;
            }
        }
        m.list_open = list;
        Some(m)
    }

    /// The open top menu, None = closed.
    fn top(&self) -> Option<MenuId> {
        self.path[0].map(|(def, _)| def.id)
    }

    /// The current (menu, page) or None when closed.
    pub fn current(&self) -> Option<(&'static MenuDef, u8)> {
        self.path.iter().rev().flatten().next().copied()
    }

    /// Show `text` in the box of the item with `act` (redraw the bar after this).
    pub fn set_note(&mut self, act: Act, text: &'static str) {
        self.note = Some(ItemNote::Text(act, text));
    }

    /// A Self-cal has started: its item box says so and its panel is up until the note goes.
    pub fn set_selfcal_running(&mut self) {
        self.note = Some(ItemNote::SelfCalRunning);
    }

    pub fn selfcal_running(&self) -> bool {
        self.note == Some(ItemNote::SelfCalRunning)
    }

    /// Remove the item-box note of `act` (its result moved to the note line, `note::Note`; no other act's note goes).
    pub fn clear_note(&mut self, act: Act) {
        if self.note.is_some_and(|n| n.act() == act) {
            self.note = None;
        }
    }

    pub fn note(&self, act: Act) -> Option<&'static str> {
        self.note.filter(|n| n.act() == act).map(ItemNote::text)
    }

    /// The item-box note and the act whose box shows it (the console `SETUP3?` reply carries it).
    pub fn note_shown(&self) -> Option<(Act, &'static str)> {
        self.note.map(|n| (n.act(), n.text()))
    }

    /// The slot whose confirm prompt is up (a peek list is not a prompt).
    pub fn confirm_slot(&self) -> Option<u8> {
        match self.armed {
            Some(Armed::Confirm(slot, _)) => Some(slot),
            _ => None,
        }
    }

    /// The peek list is up over `slot`.
    pub(super) fn peeks(&self, slot: usize) -> bool {
        matches!(self.armed, Some(Armed::Peek(s, _)) if usize::from(s) == slot)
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

    fn level(&self) -> usize {
        self.path.iter().flatten().count()
    }

    /// A key press at `now_ms` on the model `u` (the option values it sets) with the FFT view's options `fft` (what the
    /// Measure > FFT items show; an FFT item press reports `Event::Fft`, the owner of the view applies it).
    /// Its steps are inlined: `fw/memory.x` places the key path in slow flash by this name.
    pub fn key(
        &mut self,
        u: &mut UserSettings,
        fft: fpgamap::fft::MenuOptions,
        key: Key,
        now_ms: u32,
    ) -> KeyResult {
        self.last_key_ms = now_ms;
        self.note = None;
        let Some(key) = self.cell_key(u, self.channel_key(key)) else {
            return Event::Redraw.into();
        };
        if let Some(&(_, def)) = TOP.iter().find(|(k, _)| *k == key) {
            self.top_key(def);
            return Event::Redraw.into();
        }
        // The decode event list (List On) takes the arrows, menu open or closed (not while the Type popup or a peek list
        // has them): the fw moves its selection / jumps (menu_act_run)
        let peek_up =
            matches!(self.armed, Some(Armed::Peek(_, at)) if now_ms.wrapping_sub(at) < PEEK_MS);
        if let Some(a) = list_act(u, key).filter(|_| !self.list_open && !peek_up) {
            self.disarm();
            return Event::Do(a).into();
        }
        let Some((def, page)) = self.current() else {
            return Event::Ignored.into();
        };
        if self.list_open {
            if let Some(event) = self.list_key(u, key, def, page) {
                return event.into();
            }
        }
        if let Some(event) = self.peek_key(u, fft, key, now_ms) {
            return event.into();
        }
        match (key.f_slot(), key) {
            (Some(slot), _) => self.slot_press(u, fft, (def, page), slot, now_ms).into(),
            (None, Key::Return) => {
                // Manual 'otherwise press the Return key': Return on the confirm prompt only cancels it.
                if !self.disarm() {
                    let l = self.level();
                    self.path[l - 1] = None;
                }
                Event::Redraw.into()
            }
            // Every other key cancels the confirm and then does its job (the caller's: Auto, Run/Stop, arrows).
            (None, _) => KeyResult { event: Event::Ignored, redraw: self.disarm() },
        }
    }

    /// The channel key (`Key::Chan`) as the CH1 or CH2 key it stands for; every other key as it is.
    #[inline(always)]
    fn channel_key(&self, key: Key) -> Key {
        match key {
            // CH1/2 rule: an open channel menu switches to the other one; with no channel menu open
            // the first press reopens the last selected channel (from power-up CH1, as before).
            Key::Chan if self.top() == Some(MenuId::Ch1) => Key::Ch2,
            Key::Chan if self.top() == Some(MenuId::Ch2) => Key::Ch1,
            Key::Chan if self.channel == 1 => Key::Ch2,
            Key::Chan => Key::Ch1,
            k => k,
        }
    }

    /// With no menu open, Fk acts on the status cell k (CH1, CH2, HOR, TRIG): the first press moves
    /// the arrow focus to that cell (as its TOP key would, without the menu) and is done (`None`);
    /// a press on the cell that already has the focus is its TOP key (opens that menu). Any other
    /// key is returned as it is.
    #[inline(always)]
    fn cell_key(&mut self, u: &UserSettings, key: Key) -> Option<Key> {
        let Some(slot) = key.f_slot().filter(|_| self.path[0].is_none()) else { return Some(key) };
        let (top, def, cell) = CELLS[slot as usize];
        if self.focus(u) == cell {
            return Some(top);
        }
        self.select_channel(def);
        self.focus_key(def);
        None
    }

    /// The key of the top menu `def`: opens it, or closes it when its first level is what is open.
    #[inline(always)]
    fn top_key(&mut self, def: &'static MenuDef) {
        self.disarm();
        self.list_open = false;
        self.select_channel(def);
        if self.top() == Some(def.id) && self.level() == 1 {
            self.path = [None; DEPTH]; // same key closes: the focus stays
        } else {
            self.path = open_top(def);
            self.focus_key(def);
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
                let i = i as usize;
                u.set_bode(i, step(u.bode(i), fpgamap::bode::OPTION_COUNTS[i]));
                Event::Redraw
            }
            Field::DecodeList => {
                u.set_decode_list(!u.decode_list());
                Event::Redraw // the fw's decode_want reads it every pass
            }
            Field::Trend => self.trend_step(u, fft),
            Field::Math => {
                let options = fpgamap::chan_math::MATH_OPTIONS.len() as u8;
                self.math_step(u, fft, step(u.math(), options))
            }
            Field::MathCutoff => {
                u.set_math_cutoff(step(
                    u.math_cutoff(),
                    fpgamap::chan_math::CUTOFF_OPTIONS.len() as u8,
                ));
                Event::Reapply // the shadow reads `math_packed()` again at its next start
            }
            Field::Invert(c) => {
                u.set_invert(c.index(), u.invert(c.index()) == 0);
                // the user Setup follows (UserSettings::choices -> put_choices): a no-change Set re-applies the menu
                Event::Reapply
            }
            Field::Hold => {
                let options = fpgamap::hold::HOLD_OPTIONS.len() as u8;
                self.hold_step(u, fft, step(u.hold(), options))
            }
            Field::OnFail => {
                u.set_on_fail_stop(!u.on_fail_stop());
                Event::Redraw
            }
            Field::Segments => self.segments_step(u, back),
            Field::Segment => {
                if self.inputs.seg.held() && self.inputs.seg.finished() > 1 {
                    Event::Do(Act::SegmentNext)
                } else {
                    Event::Redraw
                }
            }
            Field::Show => {
                let next = step(u.show(), defs::SHOW_TEXT.len() as u8);
                u.set_show(next);
                Event::Set(Setting::MeasureOn, u8::from(next != 0))
            }
            Field::Decode(item) => {
                let o = u.decode();
                self.decode_step(u, item, step(item.get(o), item.options_in(o)))
            }
        }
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
        // One press ends lane 1 and a Hold mode (FFT of CH1+CH2): one note names both, on the
        // item that shows the lane note (the Hold note shows on Hold only and would replace it).
        let both = usize::from(taken.hold_off);
        let text = match taken.off {
            Some(LaneOwner::Trend) => ["Trend off", LANE_HOLD_TREND][both],
            Some(LaneOwner::Math) => ["Math off", LANE_HOLD_MATH][both],
            Some(LaneOwner::Fft) => "FFT off",
            Some(LaneOwner::Ch2) | None => {
                if taken.hold_off {
                    self.set_note(Act::Hold, "Normal");
                }
                return false;
            }
        };
        self.set_note(Act::Lane1, text);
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
        if item == fpgamap::fft::MenuItem::OnOff {
            // The On / Off item has no Math skip: `math_on` does not matter.
            self.fft_switched(item.next_option(item.get(fft), true) == 1); // focus table: FFT On -> FFT, Off -> the focus before
        }
        if back && item.options() > 2 { Event::FftBack(item) } else { Event::Fft(item) }
    }

    /// The key of a channel menu selects that channel, any other menu keeps the last one.
    fn select_channel(&mut self, def: &'static MenuDef) {
        match def.id {
            MenuId::Ch1 => self.channel = 0,
            MenuId::Ch2 => self.channel = 1,
            _ => {}
        }
    }

    /// The menu key `def` was opened (not closed): the focus table rows CH1/2, HOR, Trig key.
    fn focus_key(&mut self, def: &'static MenuDef) {
        use fpgamap::focus::FocusEvent;
        let ev = match def.id {
            MenuId::Ch1 => FocusEvent::ChannelKey(ChannelId::Ch1),
            MenuId::Ch2 => FocusEvent::ChannelKey(ChannelId::Ch2),
            MenuId::Hor => FocusEvent::HorKey,
            MenuId::Trigger => FocusEvent::TrigKey,
            _ => return,
        };
        self.focus = self.focus.after(ev);
    }

    /// The decode menu in the open path is the one of the protocol in use (a protocol change from
    /// the console, SCPI, while the Decode menu or its Setup is open): the new protocol's Input
    /// item and Setup, on page 0, as after the Decode item's own press.
    #[inline(never)] // pass_timed runs it every pass: one copy, a call
    #[cfg_attr(target_os = "none", optimize(size))]
    fn follow_decode(&mut self, u: &UserSettings) {
        // Measure > Decode: the Decode menu is always the second level
        let Some((d, _)) = self.path[1] else { return };
        let want = decode_def(u.decode());
        if (MenuId::MeasureDecode as u8..=MenuId::DecodeOff as u8).contains(&(d.id as u8))
            && !core::ptr::eq(d, want)
        {
            self.path[1] = Some((want, 0));
            self.path[2] = None; // the Setup of the old protocol goes
            self.armed = None;
        }
    }

    /// Menu time: closes the bar `Setting::MenuTime` after the last key. True = closed now (redraw).
    pub fn tick(&mut self, u: &UserSettings, now_ms: u32) -> bool {
        self.follow_decode(u);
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
                m.set_inputs(m.inputs().with_segments(seg(4)));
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
            old.set_inputs(old.inputs().with_on_ms(from));
            new.set_inputs(new.inputs().with_on_ms(to));
            assert_eq!(new.drawn_change(&old), want, "{from} -> {to} ms");
        }
        // a page without the item shows no minute
        let (mut old, mut new) = (Menu::new(), Menu::new());
        old.path[0] = Some((&SYSTEM_DISPLAY, 0));
        new.path[0] = old.path[0];
        new.set_inputs(new.inputs().with_on_ms(60_000));
        assert_eq!(new.drawn_change(&old), MenuChange::Same);
        let mut up = base.clone();
        up.set_inputs(up.inputs().with_upgrade(UpgradeState::Armed));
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
                    m.key(&mut u, fpgamap::fft::Fft::DEFAULT.menu_options(), Key::F4, 0);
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
