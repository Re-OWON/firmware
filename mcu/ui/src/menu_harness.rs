//! Host-test harness: the menu with the two owners the instrument gives it, in one value, so the
//! menu tests keep their calls. `Menu` = `crate::menu::Menu` + the user's choices (`UserSettings`, owned by
//! app::command::App::settings in the instrument) + the FFT view itself (owned by the take-run's
//! view config: the whole `Fft`, as the app holds it; app::controls::fft_options / fft_item_store /
//! fft_math_guard / fft_view_store model it here, not a rebuild from the menu's option indices,
//! which lose every field the menu does not show, e.g. the CH1+CH2 turn). Every other method is the
//! real menu's (Deref).
extern crate std;
use crate::menu::{
    self, Event, Item, Key, PATH_END, SETTINGS, Setting, TOP, UserSettings, shown_page_for,
};
use scope_core::fft::{Fft, MenuOptions};
use std::format;
use std::string::String;
use std::vec::Vec;

#[derive(Clone)]
pub(crate) struct Menu {
    pub(crate) menu: menu::Menu,
    pub(crate) user: UserSettings,
    /// The FFT view the take-run view config holds (the power-up view until the console or an item
    /// press sets one).
    pub(crate) fft: Fft,
    /// An ignored key asked for a redraw (`KeyResult`): it cancelled a confirm panel.
    pub(crate) cancelled: bool,
}

impl Default for Menu {
    fn default() -> Self {
        Self::new()
    }
}

impl core::ops::Deref for Menu {
    type Target = menu::Menu;
    fn deref(&self) -> &menu::Menu {
        &self.menu
    }
}

impl core::ops::DerefMut for Menu {
    fn deref_mut(&mut self) -> &mut menu::Menu {
        &mut self.menu
    }
}

impl Menu {
    /// The power-on menu, the power-on choices and the power-up FFT view (Fft::DEFAULT).
    pub(crate) fn new() -> Self {
        Menu {
            menu: menu::Menu::new(),
            user: UserSettings::new(),
            fft: Fft::DEFAULT,
            cancelled: false,
        }
    }

    /// A key as the instrument runs it: the menu key on the choices + FFT options; an `Event::Fft(item)` moves the
    /// view's item to its next option (app::controls::fft_item_store).
    pub(crate) fn key(&mut self, key: Key, now_ms: u32) -> Event {
        let r = self.menu.key(&mut self.user, self.fft.menu_options(), key, now_ms);
        let e = r.event;
        self.cancelled |= r.redraw && e == Event::Ignored;
        if let Event::Fft(item) | Event::FftBack(item) = e {
            let math_on = self.user.math() != 0;
            // fft_item_store
            self.fft = item.pressed(self.fft, matches!(e, Event::FftBack(_)), math_on);
        }
        if matches!(e, Event::Set(..) | Event::Reapply | Event::Fft(..) | Event::FftBack(..)) {
            self.guard_math_view(); // app::controls::fft_math_guard
        }
        e
    }

    /// A key on the DMM / GEN screen (`menu::Menu::overlay_key`, fw `menu_key` route
    /// `app::key_route::KeyRoute::Overlay`).
    pub(crate) fn overlay_key(&mut self, key: Key, now_ms: u32, gen_screen: bool) -> Event {
        self.menu
            .overlay_key(&mut self.user, self.fft.menu_options(), key, now_ms, gen_screen)
            .event
    }

    /// True once after a key that cancelled a confirm panel and was handed back.
    pub(crate) fn panel_cancelled(&mut self) -> bool {
        core::mem::take(&mut self.cancelled)
    }

    pub(crate) fn tick(&mut self, now_ms: u32) -> bool {
        self.menu.tick(&self.user, now_ms)
    }

    pub(crate) fn focus(&self) -> scope_core::focus::Focus {
        self.menu.focus(&self.user)
    }

    pub(crate) fn get(&self, s: Setting) -> u8 {
        // The popup's highlight is the menu's, not a stored choice.
        if s == Setting::MeasureType { self.menu.type_highlight() } else { self.user.get(s) }
    }

    pub(crate) fn set(&mut self, s: Setting, v: u8) {
        self.user.set(s, v);
    }

    pub(crate) fn values(&self) -> [u8; SETTINGS] {
        self.user.values()
    }

    /// Loaded / recalled values (menu::load_values, as the fw recall and SCPI apply do).
    pub(crate) fn set_values(&mut self, values: &[u8; SETTINGS]) {
        menu::load_values(&mut self.user, values);
    }

    pub(crate) fn values_for_test(&self, i: usize) -> u8 {
        self.user.values()[i]
    }

    pub(crate) fn measures(&self) -> u16 {
        self.user.measures()
    }

    pub(crate) fn measures_shown(&self) -> u16 {
        self.user.measures_shown()
    }

    pub(crate) fn set_measures(&mut self, mask: u16) {
        self.user.set_measures(mask);
    }

    pub(crate) fn advance_file_number(&mut self) {
        menu::advance_file_number(&mut self.user);
    }

    pub(crate) fn decode(&self) -> scope_core::decode::menu::DecodeOptions {
        self.user.decode()
    }

    /// The option index of each Measure > FFT item (app::controls::fft_options).
    pub(crate) fn options(&self) -> MenuOptions {
        self.fft.menu_options()
    }

    /// The console FFT / FFT view store (app::controls::fft_view_store writes the take-run view
    /// config; the items show it).
    pub(crate) fn store_view(&mut self, view: &Fft) {
        self.fft = *view;
        self.guard_math_view();
    }

    /// The one place the FFT view's Source Math goes to CH1 while Math is off
    /// (`Fft::guard_math`, as app::controls::fft_math_guard / fft_view_store do).
    fn guard_math_view(&mut self) {
        self.fft = self.fft.guard_math(self.user.math() != 0);
    }
}

/// The menu bar view of the harness menu (menu::view with its choices and FFT options).
pub(crate) fn bar_view(m: &Menu) -> menu::MenuView {
    menu::view(&m.menu, &m.user, m.options())
}

/// Every page of every menu level under `user`'s choices, open, with its name ("CH1/p0>Probe/p0").
/// Reached with the path code (`[top + 1, page, slot, page, slot, page]`, the way the keys reach
/// it).
pub(crate) fn every_menu_page(user: &UserSettings) -> Vec<(String, Menu)> {
    fn walk(
        code: [u8; 6],
        level: usize,
        from: &str,
        user: &UserSettings,
        out: &mut Vec<(String, Menu)>,
    ) {
        // The Decode item opens the menu of the chosen protocol, not `def` (the UART one): the page
        // count and the sub-menus are the opened menu's own, so page 0 is opened first to learn it.
        let mut first = code;
        first[2 * level + 1] = 0;
        let probe = Menu { user: *user, ..Menu::new() };
        let Some(real) = menu::Menu::from_path_code(first, user, probe.options(), false)
            .and_then(|m| m.current().map(|(d, _)| d))
        else {
            return;
        };
        for page in 0..real.pages.len() as u8 {
            let mut c = code;
            c[2 * level + 1] = page;
            let mut m = Menu { user: *user, ..Menu::new() };
            let Some(open) = menu::Menu::from_path_code(c, &m.user, m.options(), false) else {
                continue;
            };
            m.menu = open;
            let label = format!("{from}{}/p{page}", real.name);
            out.push((label.clone(), m));
            if level + 1 >= 3 {
                continue;
            }
            for (slot, item) in shown_page_for(real, page, user).iter().enumerate() {
                if let Item::Sub { .. } = *item {
                    let mut d = c;
                    d[2 * level + 2] = slot as u8;
                    walk(d, level + 1, &format!("{label}>"), user, out);
                }
            }
        }
    }
    let mut pages = Vec::new();
    for i in 0..TOP.len() {
        walk([i as u8 + 1, 0, PATH_END, 0, PATH_END, 0], 0, "", user, &mut pages);
    }
    pages
}
