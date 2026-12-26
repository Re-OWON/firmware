//! Reference waveforms R1 to R4 on the screen: the state is `scope_core::ref_shown`, the tests here
//! run it against the menu.
pub use scope_core::ref_shown::{
    BAND_SLOT, Band, Missing, RefKey, RefMenuWrite, RefSaved, RefShown,
};

use crate::menu::{Event, Menu, MenuId, Setting};

/// The menu's `event` (the bar is `menu` after it) as `files::refs::RefIo::key_event` takes it.
pub fn ref_key(event: Event, menu: &Menu) -> RefKey {
    match event {
        Event::Set(Setting::RefDisplay, on) => RefKey::Display(on != 0),
        Event::Set(Setting::RefSlot, _) => RefKey::Target,
        _ => RefKey::Other { on_reference: on_reference(menu) },
    }
}

/// The bar shows Save > Reference.
pub fn on_reference(menu: &Menu) -> bool {
    menu.current().is_some_and(|(def, _)| def.id == MenuId::SaveReference)
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use crate::menu::{Event, Key, Setting};
    use crate::menu_harness::Menu;
    use scope_core::refwave::Info;
    use scope_core::timebase::Tb; // the menu + its choices (the fw: Menu + App::settings)

    const INFO: Info = Info { source: 0, range: 9, tb: Tb::Us500, probe: 1 };

    /// Open Save > Reference (Save menu page 1, Reference = F2).
    fn reference_menu() -> Menu {
        let mut m = Menu::new();
        m.key(Key::Save, 0);
        m.key(Key::F2, 0);
        assert_eq!(m.current().map(|(d, _)| d.name), Some("Reference"));
        m
    }

    /// Each Reference key names its meaning; every other event says whether the bar is still there.
    #[test]
    fn a_menu_event_becomes_its_reference_key() {
        let on = reference_menu();
        let key = |e, m: &Menu| ref_key(e, m);
        assert_eq!(key(Event::Set(Setting::RefDisplay, 0), &on), RefKey::Display(false));
        assert_eq!(key(Event::Set(Setting::RefDisplay, 1), &on), RefKey::Display(true));
        assert_eq!(key(Event::Set(Setting::RefSlot, 3), &on), RefKey::Target);
        assert_eq!(key(Event::Redraw, &on), RefKey::Other { on_reference: true });
        assert_eq!(key(Event::Ignored, &Menu::new()), RefKey::Other { on_reference: false });
    }

    /// Display follows the mask bit of Target after a Target change, after a menu value replace and
    /// at boot.
    #[test]
    fn display_follows_the_target_mask_bit() {
        let mut r = RefShown::new();
        let mut m = reference_menu();
        r.set_shown(1, INFO); // R2 shown
        // Target change: F2 cycles R1 -> R2 -> R3
        assert_eq!(m.key(Key::F2, 0), Event::Set(Setting::RefSlot, 1));
        r.sync_menu(&m.user).apply(&mut m.user);
        assert_eq!(m.get(Setting::RefDisplay), 1, "R2 shown -> On");
        assert_eq!(m.key(Key::F2, 0), Event::Set(Setting::RefSlot, 2));
        r.sync_menu(&m.user).apply(&mut m.user);
        assert_eq!(m.get(Setting::RefDisplay), 0, "R3 not shown -> Off");
        // a recalled / default record carries any Display value: replaced by the mask bit
        let mut v = m.values();
        v[Setting::RefDisplay as usize] = 1;
        v[Setting::RefSlot as usize] = 3;
        m.set_values(&v);
        assert_eq!(m.get(Setting::RefDisplay), 1);
        r.sync_menu(&m.user).apply(&mut m.user);
        assert_eq!(m.get(Setting::RefDisplay), 0, "R4 not shown -> Off");
        v[Setting::RefSlot as usize] = 1;
        v[Setting::RefDisplay as usize] = 0;
        m.set_values(&v);
        r.sync_menu(&m.user).apply(&mut m.user);
        assert_eq!(m.get(Setting::RefDisplay), 1, "R2 shown -> On");
        // boot: nothing shown, a saved On reads Off
        let mut boot = RefShown::new();
        let mut m2 = Menu::new();
        m2.set_values(&v);
        boot.sync_menu(&m2.user).apply(&mut m2.user);
        assert_eq!(m2.get(Setting::RefDisplay), 0);
    }

    /// A failed Display On names its slot only until Target changes or the bar leaves the
    /// Reference menu (a key or the menu time).
    #[test]
    fn missing_ends_with_target_change_and_menu_close() {
        let mut r = RefShown::new();
        let mut m = reference_menu();
        assert_eq!(m.key(Key::F2, 0), Event::Set(Setting::RefSlot, 1)); // Target R2
        // Display On on R2 finds nothing: the fw path (ref_io::show_slot -> not_shown, then
        // sync_menu)
        assert_eq!(m.key(Key::F3, 0), Event::Set(Setting::RefDisplay, 1));
        r.not_shown(1, Missing::Empty);
        r.sync_menu(&m.user).apply(&mut m.user);
        assert_eq!((m.get(Setting::RefDisplay), r.missing()), (0, Some((1, Missing::Empty))));
        assert!(!r.menu_seen(on_reference(&m))); // still on Save > Reference: the line stays
        assert_eq!(r.missing(), Some((1, Missing::Empty)));
        // Target -> R3
        assert_eq!(m.key(Key::F2, 0), Event::Set(Setting::RefSlot, 2));
        r.sync_menu(&m.user).apply(&mut m.user);
        assert_eq!(r.missing(), None);
        // again on R3, then the menu time closes the bar
        r.not_shown(2, Missing::Empty);
        r.sync_menu(&m.user).apply(&mut m.user);
        assert!(m.tick(60_000));
        assert!(r.menu_seen(on_reference(&m)));
        assert_eq!(r.missing(), None);
        // and a key that leaves the Reference menu (Return goes up to the Save menu)
        let mut m = reference_menu();
        r.not_shown(0, Missing::Empty);
        r.sync_menu(&m.user).apply(&mut m.user);
        m.key(Key::Return, 0);
        assert!(r.menu_seen(on_reference(&m)));
        assert_eq!(r.missing(), None);
    }

    /// The saver compares `saved_form(values)` with the stored state (fw settings_io::Saver::note,
    /// open): Display On, Save -> Reference and a boot with a stored Display On each leave it equal
    /// (no NSETUP write).
    #[test]
    fn ref_display_never_dirties_the_saved_state() {
        use crate::menu::{Act, saved_form};
        let mut r = RefShown::new();
        let mut m = reference_menu();
        let stored = saved_form(m.values());
        // Display On (found): the menu value becomes 1, the saved form stays
        assert_eq!(m.key(Key::F3, 0), Event::Set(Setting::RefDisplay, 1));
        r.set_shown(0, INFO); // R1 shown
        r.sync_menu(&m.user).apply(&mut m.user);
        assert_eq!(m.get(Setting::RefDisplay), 1);
        assert_ne!(m.values(), stored, "the raw values differ (what Saver::note compared before)");
        assert_eq!(saved_form(m.values()), stored);
        // Save -> Reference into R2: the save ends in the Display On path of that slot
        assert_eq!(m.key(Key::F2, 0), Event::Set(Setting::RefSlot, 1));
        let stored = saved_form(m.values()); // the Target change is a real change (saved)
        assert_eq!(m.key(Key::F4, 0), Event::Do(Act::SaveReference));
        r.set_shown(1, INFO); // R2 shown too
        r.sync_menu(&m.user).apply(&mut m.user);
        assert_eq!(m.get(Setting::RefDisplay), 1);
        assert_eq!(saved_form(m.values()), stored);
        // boot with a stored Display On: Saver::open keeps the saved form, the boot sync sets Off
        // -> equal
        let mut record = m.values();
        record[Setting::RefDisplay as usize] = 1;
        let opened = saved_form(record);
        let mut boot = Menu::new();
        boot.set_values(&record);
        assert_eq!(boot.get(Setting::RefDisplay), 1, "the old record loads with its value");
        RefShown::new().sync_menu(&boot.user).apply(&mut boot.user);
        assert_eq!(saved_form(boot.values()), opened);
        assert_eq!(boot.values(), opened);
    }
}
