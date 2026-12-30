//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

impl Menu {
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
