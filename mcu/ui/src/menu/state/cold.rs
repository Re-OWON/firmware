//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

impl Menu {
    /// A key press at `now_ms` on the model `u` (the option values it sets) with the FFT view's
    /// options `fft` (what the Measure > FFT items show; an FFT item press reports `Event::Fft`,
    /// the owner of the view applies it). Its steps are inlined: `fw/memory.x` places the key
    /// path in slow flash by this name.
    pub fn key(
        &mut self,
        u: &mut UserSettings,
        fft: scope_core::fft::MenuOptions,
        key: Key,
        now_ms: u32,
    ) -> KeyResult {
        self.last_key_ms = now_ms;
        self.note = None;
        let Some(key) = self.cell_key(u, self.channel_key(key)) else {
            return Event::Redraw.into();
        };
        if let Some(&(_, def)) = TOP.iter().find(|(k, _)| *k == key) {
            self.top_key(def);
            return Event::Redraw.into();
        }
        // The decode event list (List On) takes the arrows, menu open or closed (not while the
        // Type popup or a peek list has them): the fw moves its selection / jumps (menu_act_run)
        let peek_up =
            matches!(self.armed, Some(Armed::Peek(_, at)) if now_ms.wrapping_sub(at) < PEEK_MS);
        if let Some(a) = list_act(u, key).filter(|_| !self.list_open && !peek_up) {
            self.disarm();
            return Event::Do(a).into();
        }
        let Some((def, page)) = self.current() else {
            return Event::Ignored.into();
        };
        if self.list_open {
            if let Some(event) = self.list_key(u, key, def, page) {
                return event.into();
            }
        }
        if let Some(event) = self.peek_key(u, fft, key, now_ms) {
            return event.into();
        }
        match (key.f_slot(), key) {
            (Some(slot), _) => self.slot_press(u, fft, (def, page), slot, now_ms).into(),
            (None, Key::Return) => {
                // Manual 'otherwise press the Return key': Return on the confirm prompt only
                // cancels it.
                if !self.disarm() {
                    let l = self.level();
                    self.path[l - 1] = None;
                }
                Event::Redraw.into()
            }
            // Every other key cancels the confirm and then does its job (the caller's: Auto,
            // Run/Stop, arrows).
            (None, _) => KeyResult { event: Event::Ignored, redraw: self.disarm() },
        }
    }

    /// One step of a Field item (cold, out of the hot key path): an F press and the
    /// peek list's Down are the next option (`back` false), the peek list's Up the previous one
    /// (`back` true). Each step applies the side effects the forward press applies on reaching
    /// that value, never those of the values in between (Up from Math A+B to Off is one Math-off
    /// step, not three presses through AxB and A-B). The step back applies the forward
    /// press's rules for that value; the two-option items toggle (Up = Down).
    /// HYPOTHESIS: Up = the step to the previous value; an Up key on a Field of the original
    /// would show it wrong.
    #[inline(never)]
    pub(super) fn field_step(
        &mut self,
        u: &mut UserSettings,
        fft: scope_core::fft::MenuOptions,
        item: Field,
        back: bool,
    ) -> Event {
        // the next (previous) of `n` options cycling from `v`
        let step = |v: u8, n: u8| if back { (v + n - 1) % n } else { (v + 1) % n };
        match item {
            Field::Fft(item) => {
                // the view that is on after this step takes lane 1 (also from Math: Source leaves
                // the Math stream)
                let after = fft_after(fft, item, u.math() != 0, back);
                if fft_on(after) {
                    self.lane1_owner(u, after, LaneOwner::Fft);
                }
                self.fft_item_press(fft, item, back)
            }
            Field::Bode(i) => {
                let i = i as usize;
                u.set_bode(i, step(u.bode(i), scope_core::bode::OPTION_COUNTS[i]));
                Event::Redraw
            }
            Field::DecodeList => {
                u.set_decode_list(!u.decode_list());
                Event::Redraw // the fw's decode_want reads it every pass
            }
            Field::Trend => self.trend_step(u, fft),
            Field::Math => {
                let options = scope_core::chan_math::MATH_OPTIONS.len() as u8;
                self.math_step(u, fft, step(u.math(), options))
            }
            Field::MathCutoff => {
                u.set_math_cutoff(step(
                    u.math_cutoff(),
                    scope_core::chan_math::CUTOFF_OPTIONS.len() as u8,
                ));
                Event::Reapply // the take-run reads `math_packed()` again at its next start
            }
            Field::Invert(c) => {
                u.set_invert(c.index(), u.invert(c.index()) == 0);
                // the user Setup follows (UserSettings::choices -> put_choices): a no-change Set
                // re-applies the menu
                Event::Reapply
            }
            Field::Hold => {
                let options = scope_core::hold::HOLD_OPTIONS.len() as u8;
                self.hold_step(u, fft, step(u.hold(), options))
            }
            Field::OnFail => {
                u.set_on_fail_stop(!u.on_fail_stop());
                Event::Redraw
            }
            Field::Segments => self.segments_step(u, back),
            Field::Segment => {
                if self.inputs.seg.held() && self.inputs.seg.finished() > 1 {
                    Event::Do(Act::SegmentNext)
                } else {
                    Event::Redraw
                }
            }
            Field::Show => {
                let next = step(u.show(), defs::SHOW_TEXT.len() as u8);
                u.set_show(next);
                Event::Set(Setting::MeasureOn, u8::from(next != 0))
            }
            Field::Decode(item) => {
                let o = u.decode();
                self.decode_step(u, item, step(item.get(o), item.options_in(o)))
            }
        }
    }

    /// A press on a Measure > FFT item: the next option of its field, reported as
    /// `Event::Fft(item)`; the owner of the FFT view config applies it
    /// (app::controls::fft_item_store: the same `Fft` field the console FFT command writes,
    /// scope_core::fft::MenuItem). Switching On / Off moves the focus. `back` (peek Up): the
    /// previous option, `Event::FftBack` (a two-option item toggles: `Event::Fft` as the press).
    #[inline(never)]
    pub(super) fn fft_item_press(
        &mut self,
        fft: scope_core::fft::MenuOptions,
        item: scope_core::fft::MenuItem,
        back: bool,
    ) -> Event {
        if item == scope_core::fft::MenuItem::OnOff {
            // The On / Off item has no Math skip: `math_on` does not matter.
            // Focus table: FFT On -> FFT, Off -> the focus before
            self.fft_switched(item.next_option(item.get(fft), true) == 1);
        }
        if back && item.options() > 2 { Event::FftBack(item) } else { Event::Fft(item) }
    }
}
