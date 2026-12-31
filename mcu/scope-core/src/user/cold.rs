//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;
use values::serial_data_top;

impl UserSettings {
    /// The menu's acquisition choices: the values (`choices`), the serial trigger's rows and Math
    /// (on = both channels on, the stream reads both lanes: chan_math::ch_on_with_math).
    #[inline(never)] // `acq_choices` stays small beside it
    #[cfg_attr(target_os = "none", optimize(size))]
    pub fn choices(&self) -> MenuChoices {
        let (values, decode) = (&self.values, self.decode());
        let mut c = choices(values);
        if c.trig_qual.kind == crate::acq::TrigKind::Serial {
            // the serial rows follow the decode options (0 for every mode but Serial) and the
            // value's meaning: CAN std = 11 bits, ext 29; I2C = 7-bit address + R/W; Data (CAN /
            // UART / I2C) the data byte
            use decode::menu::TriggerProtocol as P;
            let p = decode.protocol.trigger();
            let get = |s: Setting| values[s as usize];
            let n = serial_value(values);
            let ext = p == P::Can && get(Setting::TriggerIdExt) == OPTION_ON;
            let data = (get(Setting::TriggerDataOn) == OPTION_ON
                && matches!(p, P::Can | P::Uart | P::I2c))
            .then(|| (get(Setting::TriggerByteHi) & 15) << 4 | get(Setting::TriggerByteLo) & 15);
            let v = crate::acq::SerialValue {
                id: n & serial_data_top(decode, get(Setting::TriggerIdExt) == OPTION_ON),
                ext,
                data,
                rw: match get(Setting::TriggerRw) {
                    _ if p != P::I2c => ReadWrite::Either,
                    1 => ReadWrite::Write,
                    2 => ReadWrite::Read,
                    _ => ReadWrite::Either,
                },
            };
            c.trig_qual = c.trig_qual.with_serial_value(v);
            c.trig_decode = PackedOptions::new(decode);
        }
        if self.math() != 0 {
            // `coerce_length` keeps 64K out of the values
            c.on = crate::chan_math::ch_on_with_math(c.on, true);
        }
        c
    }

    /// `owner` takes span lane 1 and the choices that exclude it go off: the one place of this rule
    /// for the keys and the console. `fft` = the FFT view's options, for `LaneOwner::Fft` those it
    /// has once the change is applied. Trend and Math leave when another takes lane 1; the FFT view
    /// of the Math stream is one owner with Math, except for Trend, which takes both. The FFT view
    /// of CH1+CH2 fills both lanes, so it also ends a Hold mode; Trend ends Mask beside channel 2
    /// (called before `set_trend`, which would end it unreported).
    #[inline(never)] // three callers (size: one copy)
    #[cfg_attr(target_os = "none", optimize(size))] // cold: runs per key press or console command
    pub fn take_lane1(&mut self, owner: LaneOwner, fft: MenuOptions) -> LaneTaken {
        let (fft_on, source) = (MenuItem::OnOff.get(fft) == 1, MenuItem::Source.get(fft));
        let with_math = owner != LaneOwner::Trend && source == Source::MATH_OPTION;
        let mut taken = LaneTaken::default();
        if owner != LaneOwner::Trend && self.trend() {
            self.set_trend(false);
            taken.off = Some(LaneOwner::Trend);
        }
        if owner != LaneOwner::Math && self.math() != 0 && !with_math {
            self.set_math(0);
            taken.off = Some(LaneOwner::Math);
        }
        if owner != LaneOwner::Fft && fft_on && !(owner == LaneOwner::Math && with_math) {
            taken.off = Some(LaneOwner::Fft);
        }
        let ends_hold = match owner {
            LaneOwner::Fft => source == Source::BOTH_OPTION && self.hold() != 0,
            LaneOwner::Trend => self.mask_needs_lane1(),
            LaneOwner::Ch2 | LaneOwner::Math => false,
        };
        if ends_hold {
            self.set_hold(0);
            taken.hold_off = true;
        }
        taken
    }

    /// `*RST`: every choice at its power-on state except the system settings `KEPT_ON_RESET`. The
    /// data log and the Bode sweep end through their own owners, so their run bits stay (the sweep
    /// ends as Trend is off).
    #[cfg_attr(target_os = "none", optimize(size))] // cold: runs per *RST
    pub fn reset(&mut self) {
        let mut next = Self::new();
        for s in KEPT_ON_RESET {
            next.values[s as usize] = self.values[s as usize];
        }
        next.log_running = self.log_running;
        next.bode_running = self.bode_running;
        next.table_restore = self.table_restore;
        next.image_qualifier = self.image_qualifier;
        *self = next;
    }

    /// `set_measures`, and the Show panel lists the chosen types; Off stays Off.
    pub fn choose_measures(&mut self, mask: u32) {
        self.set_measures(mask);
        self.panel = Panel::Chosen;
    }

    /// The choices that a Setup from outside the menu carries (`:ACQuire:SEGMents`, `*RST`, a
    /// recall): the next menu apply keeps them.
    pub fn follow_setup(&mut self, s: &Setup) {
        self.set_seg_choice(s.seg_lp.segments());
        ChannelId::BOTH.into_iter().for_each(|c| self.set_invert(c, s.ch[c.index()].invert));
    }

    /// Mode Serial can run now (`serial_trigger_ok`).
    pub fn serial_allowed(&self) -> bool {
        serial_trigger_ok(self.acq_on(), self.decode())
    }

    /// Why TRIG > Qualifier stays Off now; None = it can be set. Math acquires a channel whose
    /// Switch is Off, so it counts as on.
    pub fn qualifier_refused(&self) -> Option<QualifierRefused> {
        if !self.image_qualifier {
            Some(QualifierRefused::Image)
        } else if self.acq_on() != [true; 2] {
            Some(QualifierRefused::OneChannel)
        } else {
            None
        }
    }

    /// The channel TRIG > Source cannot take: the one that is not acquired while the other is.
    /// With it as the source the FPGA compares with its levels and in Auto forces every record.
    /// None = both or no channel acquired. Math acquires both.
    pub fn source_refused(&self) -> Option<ChannelId> {
        match self.acq_on() {
            [true, false] => Some(ChannelId::Ch2),
            [false, true] => Some(ChannelId::Ch1),
            _ => None,
        }
    }

    /// The loaded FPGA image has the level qualifier or not (the fw sets it at every image load,
    /// `*RST` keeps it).
    pub fn set_image_qualifier(&mut self, has: bool) {
        self.image_qualifier = has;
        self.normalize();
    }

    /// Not inlined: fw/memory.x places it in the slow flash by name.
    #[inline(never)]
    pub fn set_decode(&mut self, d: DecodeOptions) {
        put_decode(&mut self.values, Some(PackedOptions::new(d)));
        coerce_serial(self);
        coerce_serial_digits(self);
    }
}
