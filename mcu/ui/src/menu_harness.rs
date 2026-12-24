//! Host-test harness: the menu with the two owners the instrument gives it, in one value, so the
//! menu tests keep their calls. `Menu` = `crate::menu::Menu` + the user's choices (`UserSettings`, owned by
//! app::command::App::settings in the instrument) + the FFT view itself (owned by the shadow's view config: the whole
//! `Fft`, as the app holds it; app::controls::fft_options / fft_item_store / fft_math_guard / fft_view_store model it
//! here, not a rebuild from the menu's option indices, which lose every field the menu does not show, e.g.
//! the CH1+CH2 turn). Every other method is the real menu's (Deref).
extern crate std;
use crate::menu::{self, Event, Key, SETTINGS, Setting, UserSettings};
use fpgamap::fft::{Fft, MenuItem, MenuOptions};

#[derive(Clone)]
pub(crate) struct Menu {
    pub(crate) menu: menu::Menu,
    pub(crate) user: UserSettings,
    /// The FFT view the shadow view config holds (the power-up view until the console or an item press sets one).
    pub(crate) fft: Fft,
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
        Menu { menu: menu::Menu::new(), user: UserSettings::new(), fft: Fft::DEFAULT }
    }

    /// A key as the instrument runs it: the menu key on the choices + FFT options; an `Event::Fft(item)` moves the
    /// view's item to its next option (app::controls::fft_item_store).
    pub(crate) fn key(&mut self, key: Key, now_ms: u32) -> Event {
        let e = self.menu.key(&mut self.user, MenuItem::options_of(&self.fft), key, now_ms);
        let math_on = self.user.math() != 0;
        if let Event::Fft(item) | Event::FftBack(item) = e {
            self.fft = item.pressed(self.fft, matches!(e, Event::FftBack(_)), math_on); // app::controls::fft_item_store
        }
        if matches!(e, Event::Set(..) | Event::Reapply | Event::Fft(..) | Event::FftBack(..)) {
            self.fft = MenuItem::guard_math_view(self.fft, math_on); // app::controls::fft_math_guard
        }
        e
    }

    /// A key on the DMM / GEN screen (`menu::Menu::overlay_key`, fw `menu_key` route
    /// `app::key_route::KeyRoute::Overlay`).
    pub(crate) fn overlay_key(&mut self, key: Key, now_ms: u32, gen_screen: bool) -> Event {
        self.menu.overlay_key(
            &mut self.user,
            MenuItem::options_of(&self.fft),
            key,
            now_ms,
            gen_screen,
        )
    }

    pub(crate) fn tick(&mut self, now_ms: u32) -> bool {
        self.menu.tick(&self.user, now_ms)
    }

    pub(crate) fn focus(&self) -> fpgamap::focus::Focus {
        self.menu.focus(&self.user)
    }

    pub(crate) fn get(&self, s: Setting) -> u8 {
        self.user.get(s)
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

    pub(crate) fn decode(&self) -> fpgamap::decode_menu::DecodeOptions {
        self.user.decode()
    }

    /// The option index of each Measure > FFT item (app::controls::fft_options).
    pub(crate) fn options(&self) -> MenuOptions {
        MenuItem::options_of(&self.fft)
    }

    /// The console FFT / FFT view store (app::controls::fft_view_store writes the shadow view config; the items show it).
    pub(crate) fn store_view(&mut self, view: &Fft) {
        self.fft = *view;
        self.fft = MenuItem::guard_math_view(self.fft, self.user.math() != 0);
    }
}

/// The menu bar view of the harness menu (menu::view with its choices and FFT options).
pub(crate) fn bar_view(m: &Menu) -> menu::MenuView {
    menu::view(&m.menu, &m.user, m.options())
}
