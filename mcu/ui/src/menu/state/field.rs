//! The packed fields whose step has a rule beyond the next option (`Menu::field_step`): lane 1
//! owners, refusals, the menu that follows the protocol. Each takes the value the step arrives at.
use super::*;

impl Menu {
    /// Trend switched on or off. On takes lane 1, which has one owner: Math goes off (the channel
    /// enables follow), so does the FFT view, and Mask beside channel 2.
    #[inline(always)]
    pub(super) fn trend_step(
        &mut self,
        u: &mut UserSettings,
        fft: scope_core::fft::MenuOptions,
    ) -> Event {
        if u.trend() {
            u.set_trend(false);
            return Event::Redraw; // the fw reads `trend()` at every take-run start
        }
        let had_math = u.math() != 0;
        let fft_ends = self.lane1_owner(u, fft, LaneOwner::Trend);
        u.set_trend(true);
        if fft_ends {
            // the apply also re-reads Math off
            return self.fft_item_press(fft, scope_core::fft::MenuItem::OnOff, false);
        }
        if had_math { Event::Reapply } else { Event::Redraw }
    }

    /// Go of Measure > Bode, which the app does not refuse: the run bit, and the Trend lane for the
    /// plot (as a Trend press: Math / the FFT view off).
    pub fn bode_go(&mut self, u: &mut UserSettings, fft: scope_core::fft::MenuOptions) -> Event {
        u.set_bode_running(true);
        if u.trend() { Event::Redraw } else { self.trend_step(u, fft) }
    }

    /// Math set to option `to`. On takes lane 1 from Trend and from an FFT view of the channels
    /// (not an FFT of Math); off sends an FFT of Math back to CH1.
    #[inline(always)]
    pub(super) fn math_step(
        &mut self,
        u: &mut UserSettings,
        fft: scope_core::fft::MenuOptions,
        to: u8,
    ) -> Event {
        let was_off = u.math() == 0;
        u.set_math(to);
        if u.math() != 0 {
            if self.lane1_owner(u, fft, LaneOwner::Math) {
                return self.fft_item_press(fft, scope_core::fft::MenuItem::OnOff, false);
            }
        } else if !was_off && fft_of_math(fft) {
            // the FFT source goes to CH1 (app: fft_math_guard)
            self.set_note(Act::Lane1, "FFT CH1");
        }
        // the channel enables follow (UserSettings::choices: Math on = both on): a no-change Set
        // re-applies
        Event::Reapply
    }

    /// Hold set to option `to`; refused while the FFT view shows CH1+CH2 (both lanes are the
    /// spectra), noted on the item, as is Trend that Mask ends beside channel 2.
    #[inline(always)]
    pub(super) fn hold_step(
        &mut self,
        u: &mut UserSettings,
        fft: scope_core::fft::MenuOptions,
        to: u8,
    ) -> Event {
        if fft_on(fft) && fft_of_both(fft) {
            self.set_note(Act::Hold, HOLD_REFUSED);
        } else {
            // the fw reads `hold()` at every take-run start (TakeRunner::set_hold): a redraw is all
            // the event says
            let had_trend = u.trend();
            u.set_hold(to);
            if had_trend && !u.trend() {
                self.set_note(Act::Hold, TREND_OFF);
            }
        }
        Event::Redraw
    }

    /// The next (`back`: previous) segment count, from the shown (clamped) option, wrapping to Off
    /// after the setup's largest: every press changes what is shown (with no segment possible, deep
    /// / roll: it stays Off).
    /// HYPOTHESIS: Up skips the entries above the setup's largest as the press does;
    /// they stay in the peek list (Up from Off lands on the largest, none possible: it stays Off);
    /// a test that opens the peek list on a setup with a smaller maximum and steps Up would prove
    /// it.
    #[inline(always)]
    pub(super) fn segments_step(&self, u: &mut UserSettings, back: bool) -> Event {
        let (shown, max) = (self.seg_option(u), self.inputs.seg.max_log2());
        let to = match back {
            false if shown >= max => 0,
            false => shown + 1,
            true if shown == 0 => max,
            true => shown - 1,
        };
        u.set_seg_choice(to);
        Event::Do(Act::Segments)
    }

    /// The decode option `item` set to `to`; another protocol opens its own menu. The drawing and
    /// the decoder read `decode()` themselves; a serial trigger holds the options in its Setup,
    /// which must be applied again.
    #[inline(always)]
    pub(super) fn decode_step(&mut self, u: &mut UserSettings, item: DecodeItem, to: u8) -> Event {
        let serial_trigger = u.get(Setting::TriggerType) == TrigKind::Serial as u8;
        u.set_decode(item.put(u.decode(), to));
        if item == DecodeItem::Decode {
            // another protocol = another Input item and Setup
            let l = self.level();
            self.path[l - 1] = Some((decode_def(u.decode()), 0));
        }
        if serial_trigger { Event::Reapply } else { Event::Redraw }
    }
}
