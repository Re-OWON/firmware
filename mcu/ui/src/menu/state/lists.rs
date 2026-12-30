//! The keys while a list is up: the Type list popup, a peek list over its item, the decode event
//! list.
use super::*;

mod cold;

// The refusal note says the limit: it must follow `SHOWN_MAX` (one definition, `scope_core::user`).
const MAX_NOTE: &str = "Max 6";
const _: () = assert!(scope_core::user::SHOWN_MAX == 6, "the \"Max 6\" note names SHOWN_MAX");

/// The event list act of a key while the list is shown (decode and List on): None = not a list key.
/// Return belongs to an open menu (`menu_open`), which it closes.
pub(super) fn list_act(u: &UserSettings, key: Key, menu_open: bool) -> Option<Act> {
    if !(u.decode_list() && u.decode().on) {
        return None;
    }
    match key {
        Key::Up => Some(Act::ListUp),
        Key::Down => Some(Act::ListDown),
        Key::Left => Some(Act::ListPageUp),
        Key::Right => Some(Act::ListPageDown),
        Key::LeftRight => Some(Act::ListJump),
        Key::Return if !menu_open => Some(Act::ListNextFault),
        _ => None,
    }
}

impl Menu {
    /// After a step of the Field `item` on `slot` its peek list opens (or stays, restarted at
    /// `now_ms`) exactly when the slot still holds that Field with a list (two or more options;
    /// Decode keeps its item across the protocol's menu switch) and the step is not refused (Hold
    /// with the FFT of CH1+CH2); else it closes.
    pub(super) fn field_peek(&mut self, u: &UserSettings, slot: u8, item: Field, now_ms: u32) {
        let listed = self.current().is_some_and(|(def, page)| {
            matches!(shown_page_for(def, page, u)[slot as usize], Item::Field { item: i, options, .. } if i == item && options.len() >= 2)
        });
        let refused = self.note == Some(ItemNote::Text(Act::Hold, HOLD_REFUSED));
        self.armed = if listed && !refused { Some(Armed::Peek(slot, now_ms)) } else { None };
    }

    /// A key while a peek list is up: Down = the next entry, Up = the previous one (the shown
    /// value, `Event::Set` as the F key; a Field: `field_step`, Down = one more press), each step
    /// restarting the PEEK_MS; None = no live peek or another key (the caller's path closes the
    /// list, then the key acts as it does with no peek list). On the DMM / GEN overlays Up / Down
    /// never come here (`overlay_key` swallows them). Inlined into `key` (cold).
    #[inline(always)]
    pub(super) fn peek_key(
        &mut self,
        u: &mut UserSettings,
        fft: scope_core::fft::MenuOptions,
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
            Item::Choice { setting, options, .. } => Some(self.choice_step(
                u,
                setting,
                choices(setting, options, fft),
                slot,
                key == Key::Up,
                now_ms,
            )),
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
    /// share it, so both skip alike. Inlined into `key` (cold).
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
}

/// The options a step goes through: Cursor Type FFT, the last one, only with the FFT view on.
pub(super) fn choices(
    setting: Setting,
    options: &[&str],
    fft: scope_core::fft::MenuOptions,
) -> usize {
    options.len() - usize::from(setting == Setting::CursorType && !fft_on(fft))
}
