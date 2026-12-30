//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

impl Menu {
    /// One step of the Choice `setting` (`n` options) shown at `slot`: forward (the F key, Down on
    /// a peek list) or `back` (Up); `Event::Set` of the new value. The F key and the peek list
    /// share it, so both skip alike.
    #[inline(never)]
    pub(in crate::menu::state) fn choice_step(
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
        // The step skips a refused entry (`UserSettings::allowed`) in the travel direction; the
        // refused entry stays in the peek list, shown.
        for _ in 0..n {
            v = (v + step) % n;
            if u.allowed(setting, v as u8) {
                break;
            }
        }
        let v = v as u8;
        if setting == Setting::CursorType {
            self.focus =
                self.focus.after(scope_core::focus::FocusEvent::CursorTypeSet { type_on: v != 0 });
        }
        // a channel switch that leaves 64K with two (or no) channels stores 32K; the one Set event
        // makes the fw apply both (one restart)
        u.set(setting, v);
        // The options show over this cell for PEEK_MS after each step (the same slot = the next
        // entry, another Choice slot moves the list there)
        self.armed = Some(Armed::Peek(slot, now_ms));
        Event::Set(setting, u.get(setting)) // the stored value: `set` may refuse one
    }

    /// A key while the Type list popup is open: Up / Down move the highlight, the list's F key
    /// checks the highlighted type and moves to the next one, Return closes the popup only; any
    /// other key closes it and acts (None: the caller handles the key as without a popup). The
    /// first check sets Measure On; a 7th check is refused with the "Max 6" note (the assert below
    /// keeps text and limit).
    #[inline(never)]
    pub(in crate::menu::state) fn list_key(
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
                u.set_show(1); // On = the ticked types, whatever Show was before Off
                event = Event::Set(Setting::MeasureOn, 1);
            }
        } else {
            self.set_note(Act::MeasureTypes, MAX_NOTE);
            return Some(Event::Redraw);
        }
        self.type_at = (at + 1) % n;
        Some(event)
    }
}
