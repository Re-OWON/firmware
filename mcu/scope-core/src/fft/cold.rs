//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

impl MenuItem {
    /// `f` with the item's field set to option `option` (clamped to the last option); every other
    /// field is kept (Window in the linear unit: the reference follows, `Fft::with_window`).
    // Use: menu key.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub const fn with_option(self, mut f: Fft, option: u8) -> Fft {
        let o = if option < self.options() { option } else { self.options() - 1 };
        match self {
            // The menu's FFT is always the 16K take: switching On from a console-set 8K / 4K..
            // view moves it to K16
            MenuItem::OnOff => {
                f.on = o == 1;
                if f.on && !matches!(f.size, Size::K16) {
                    f = f.with_points(Size::K16);
                }
            }
            MenuItem::Source => f.source = f.source.with_option(o),
            MenuItem::Window => f = f.with_window(WINDOW_MENU[o as usize]), // linear: ref follows
            // Average = fixed k 3 (alpha 1/8; the menu used to leave k 0 = Normal)
            MenuItem::Mode => {
                f.mode = [Mode::Normal, Mode::Average, Mode::MaxHold][o as usize];
                f.avg_k = if o == 1 { 3 } else { 0 };
            }
            MenuItem::Zoom => f.zoom = o,
            MenuItem::Unit => f.unit = [Unit::Db, Unit::Linear, Unit::DbV][o as usize],
            MenuItem::Peaks => f.peaks = o == 1,
        }
        f
    }
}
