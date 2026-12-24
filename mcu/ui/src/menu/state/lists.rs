//! The keys while a list is up: the Type list popup, a peek list over its item, the decode event
//! list.
use super::*;

// The refusal note says the limit: it must follow `SHOWN_MAX` (the model's limit and the drawn one
// are the same 6).
const MAX_NOTE: &str = "Max 6";
const _: () = assert!(
    crate::measure_view::SHOWN_MAX == 6 && fpgamap::user::SHOWN_MAX == 6,
    "the \"Max 6\" note names SHOWN_MAX"
);

/// The event list act of an arrow key while the list is shown (decode and List on): None = not a
/// list key.
pub(super) fn list_act(u: &UserSettings, key: Key) -> Option<Act> {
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

impl Menu {
    /// After a step of the Field `item` on `slot` its peek list opens (or stays, restarted at
    /// `now_ms`) exactly when the slot still holds that Field with a list (two or more options;
    /// Decode keeps its item across the protocol's menu switch) and the step was not refused (Hold
    /// with the FFT of CH1+CH2); else it closes.
    pub(super) fn field_peek(&mut self, u: &UserSettings, slot: u8, item: Field, now_ms: u32) {
        let listed = self.current().is_some_and(|(def, page)| {
            matches!(shown_page_for(def, page, u)[slot as usize], Item::Field { item: i, options, .. } if i == item && options.len() >= 2)
        });
        let refused = self.note == Some(ItemNote::Text(Act::Hold, HOLD_REFUSED));
        self.armed = if listed && !refused { Some(Armed::Peek(slot, now_ms)) } else { None };
    }

    /// A key while the Type list popup is open: Up / Down move the highlight, the list's F key
    /// checks the highlighted type and moves to the next one, Return closes the popup only; any
    /// other key closes it and acts (None: the caller handles the key as without a popup). The
    /// first check sets Measure On; a 7th check is refused with the "Max 6" note (the assert below
    /// keeps text and limit).
    #[inline(never)]
    pub(super) fn list_key(
        &mut self,
        u: &mut UserSettings,
        key: Key,
        def: &'static MenuDef,
        page: u8,
    ) -> Option<Event> {
        let n = MEASURE_LIST.len() as u8;
        let at = self.type_at.min(n - 1);
        let slot = match (key.f_slot(), key) {
            (Some(slot), _) => slot,
            (None, Key::Return) => {
                self.list_open = false;
                return Some(Event::Redraw);
            }
            (None, Key::Up | Key::Down) => {
                let next = if key == Key::Down { (at + 1) % n } else { (at + n - 1) % n };
                self.type_at = next;
                return Some(Event::Redraw);
            }
            (None, _) => {
                self.list_open = false;
                return None;
            }
        };
        if !matches!(shown_page_for(def, page, u)[slot as usize], Item::Checklist { .. }) {
            self.list_open = false;
            return None;
        }
        let measures = u.measures();
        let mut event = Event::Redraw;
        if at as usize == MEASURE_TYPES.len() {
            // Clear all: mask 0 (Measure stays as it is), the highlight wraps to the first type
            u.set_measures(0);
            self.type_at = 0;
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
            self.set_note(Act::MeasureTypes, MAX_NOTE);
            return Some(Event::Redraw);
        }
        self.type_at = (at + 1) % n;
        Some(event)
    }

    /// A key while a peek list is up: Down = the next entry, Up = the previous one (the shown
    /// value, `Event::Set` as the F key; a Field: `field_step`, Down = one more press), each step
    /// restarting the PEEK_MS; None = no live peek or another key (the caller's path closes the
    /// list, then the key acts as today). On the DMM / GEN overlays Up / Down never come here
    /// (`overlay_key` swallows them). Inlined into `key` (the cold `Menu3key` section, fw
    /// memory.x).
    #[inline(always)]
    pub(super) fn peek_key(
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

    /// One step of the Choice `setting` (`n` options) shown at `slot`: forward (the F key, Down on
    /// a peek list) or `back` (Up); `Event::Set` of the new value. The F key and the peek list
    /// share it, so both skip alike. Inlined into `key` (the cold `Menu3key` section, fw memory.x).
    #[inline(always)]
    pub(super) fn choice_step(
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
        // a channel switch that leaves 64K with two (or no) channels stores 32K; the one Set event
        // makes the fw apply both (one restart)
        u.set(setting, v);
        // The options show over this cell for PEEK_MS after each step (the same slot = the next
        // entry, another Choice slot moves the list there)
        self.armed = Some(Armed::Peek(slot, now_ms));
        Event::Set(setting, u.get(setting)) // the stored value: `set` may refuse one
    }
}
