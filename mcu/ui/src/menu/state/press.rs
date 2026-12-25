//! What an F key press does on the item over it (`Menu::slot_press`), one function per kind of
//! item.
use super::*;

impl Menu {
    /// An F key press on `slot` of the open page `at` (menu, page): what the item over the key
    /// does. `now_ms` = the time of this key.
    #[inline(always)]
    pub(super) fn slot_press(
        &mut self,
        u: &mut UserSettings,
        fft: scope_core::fft::MenuOptions,
        at: (&'static MenuDef, u8),
        slot: u8,
        now_ms: u32,
    ) -> Event {
        // a confirm prompt waits for this press; a peek list closes (a Choice press below opens it
        // again)
        let taken = self.armed.take();
        let armed = match taken {
            Some(Armed::Confirm(s, at)) => Some((s, at)),
            _ => None,
        };
        match shown_page_for(at.0, at.1, u)[slot as usize] {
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
            // Armed: one press disarms, no confirm (the safe direction; arming keeps the confirm
            // below). A press on the F key that armed it, right after it (bounce, double tap),
            // changes nothing; the time of another key does not count.
            Item::Action { act: Act::Upgrade, .. } if self.upgrade() == UpgradeState::Armed => {
                if matches!(taken, Some(Armed::Upgrade(s, at))
                    if s == slot && now_ms.wrapping_sub(at) < CONFIRM_MIN_MS)
                {
                    self.armed = taken;
                    Event::Ignored
                } else {
                    Event::Do(Act::UpgradeDisarm)
                }
            }
            // Go: the run bit, and the Trend lane for the plot (as a Trend press: Math / the FFT
            // view off). A range the sweep refuses takes no lane; the app clears the bit and says
            // why.
            Item::Action { act: Act::BodeGo, .. } => {
                let event = if u.trend() || u.bode_range().is_none() {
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
            Item::Action { act, confirm: false, .. } => Event::Do(act),
            Item::Action { act, confirm: true, .. } => self.confirm_press(act, armed, slot, now_ms),
            Item::Sub { menu, .. } => self.open_sub(u, fft, menu),
            Item::Next => self.next_page(u, at),
        }
    }

    /// A press on the action `act` that asks first: the second press of the same slot (`armed` =
    /// the slot and time of the first one) carries it out, any other press puts the question up.
    #[inline(always)]
    fn confirm_press(
        &mut self,
        act: Act,
        armed: Option<(u8, u32)>,
        slot: u8,
        now_ms: u32,
    ) -> Event {
        match armed {
            Some((s, at)) if s == slot && now_ms.wrapping_sub(at) >= CONFIRM_MIN_MS => {
                if act == Act::Upgrade {
                    self.armed = Some(Armed::Upgrade(slot, now_ms));
                }
                Event::Do(act)
            }
            Some((s, at)) if s == slot => {
                // too soon: bounce / double tap, the prompt stays
                self.armed = Some(Armed::Confirm(s, at));
                Event::Ignored
            }
            _ => {
                self.armed = Some(Armed::Confirm(slot, now_ms));
                Event::Redraw
            }
        }
    }

    /// Opens the submenu a Sub item points at, one level down; the Cursor and FFT menus take the
    /// arrow focus.
    #[inline(always)]
    fn open_sub(
        &mut self,
        u: &UserSettings,
        fft: scope_core::fft::MenuOptions,
        menu: &'static MenuDef,
    ) -> Event {
        let l = self.level();
        let menu = opened_by(menu, u);
        if l < DEPTH {
            self.path[l] = Some((menu, 0));
        }
        if menu.id == MenuId::Cursor {
            let type_on = u.cursor_type_on();
            self.focus =
                self.focus.after(scope_core::focus::FocusEvent::CursorMenuOpened { type_on });
        }
        if menu.id == MenuId::MeasureFft {
            // Measure > FFT opened while FFT is On -> focus FFT
            self.focus = self
                .focus
                .after(scope_core::focus::FocusEvent::FftMenuOpened { fft_on: fft_on(fft) });
        }
        Event::Redraw
    }

    /// Next on the open page `(def, page)`: the next page with a shown item (every menu, one rule).
    #[inline(always)]
    fn next_page(&mut self, u: &UserSettings, (def, page): (&'static MenuDef, u8)) -> Event {
        let l = self.level();
        let n = def.pages.len() as u8;
        let mut next = (page + 1) % n;
        while next != page && !page_reachable(def, next, u) {
            next = (next + 1) % n;
        }
        self.path[l - 1] = Some((def, next));
        Event::Redraw
    }
}
