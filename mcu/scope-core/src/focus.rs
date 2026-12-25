//! The menu-side model of the panel keys (moved out of `controls`, `ui` sits below the app crate and
//! needs these): what the arrows act on (Focus, FocusState and its events), the arrow keys, the acquisition's menu
//! choices, the record depth rules and the held-key step multiplier. The key policy on top (menu choices / arrows /
//! chords -> Setup) is `app::controls`.
use crate::acq::Sweep;
use crate::acq::{Depth, Slope};
use crate::channel::ChannelId;
use crate::fe::Coupling;
use crate::take::FftSize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arrow {
    Up,
    Down,
    Left,
    Right,
}

/// What the arrow keys act on (from the open menu, see the module text).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    /// 0 = CH1, 1 = CH2.
    Channel(ChannelId),
    Horizontal,
    Trigger,
    /// The cursor lines: moved by `ui::cursor`, not by `arrow` (no Setup change).
    Cursor,
    /// The FFT view: reference level and pan; they are FFT view settings, not the Setup (`fft_arrow`).
    Fft,
}

/// What changes the focus (every event but "unchanged": Return, the same key, menu time, the Mode
/// key and every other key are no event).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusEvent {
    /// CH1 / CH2 key opened its menu.
    ChannelKey(ChannelId),
    /// HOR key opened its menu.
    HorKey,
    /// Trig key opened its menu.
    TrigKey,
    /// Measure > Cursor menu opened; `type_on` = Type != None.
    CursorMenuOpened { type_on: bool },
    /// Cursor Type set; `type_on` = the new Type != None.
    CursorTypeSet { type_on: bool },
    /// Measure > FFT menu opened (`ui::menu` press); only while the FFT view is On it takes the focus.
    FftMenuOpened { fft_on: bool },
    /// FFT switched On (true) / Off (false).
    FftSwitched(bool),
}

/// The stored focus (one byte next to `Menu::channel`, test `focus_state_is_one_byte`): the focus and the focus before
/// CURSOR / FFT (the one to return to) as two codes, packed and unpacked only by `pack`, `now_code` and `before_code`.
/// Codes 0 CH1, 1 CH2, 2 HOR, 3 TRIG, 4 CURSOR, 5 FFT. Not saved in the settings (power-up CH1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FocusState(u8);

impl FocusState {
    pub const POWER_UP: FocusState = FocusState(0);
    const CURSOR: u8 = 4;
    const FFT: u8 = 5;

    const fn code(f: Focus) -> u8 {
        match f {
            Focus::Channel(c) => c as u8,
            Focus::Horizontal => 2,
            Focus::Trigger => 3,
            Focus::Cursor => Self::CURSOR,
            Focus::Fft => Self::FFT,
        }
    }

    /// The byte of the two codes: `now` in the low nibble, `before` in the high one.
    const fn pack(now: u8, before: u8) -> FocusState {
        FocusState(now | (before << 4))
    }

    const fn now_code(self) -> u8 {
        self.0 & 15
    }

    const fn before_code(self) -> u8 {
        self.0 >> 4
    }

    const fn decode(c: u8) -> Focus {
        match c {
            1 => Focus::Channel(ChannelId::Ch2),
            2 => Focus::Horizontal,
            3 => Focus::Trigger,
            Self::CURSOR => Focus::Cursor,
            Self::FFT => Focus::Fft,
            _ => Focus::Channel(ChannelId::Ch1),
        }
    }

    /// The stored state of `f` with no focus before (CH1): a host render of a read-back focus (console `FOCUS?` reply, uirender
    /// --scope), which carries only the focus the arrows act on.
    pub const fn of(f: Focus) -> FocusState {
        FocusState(Self::code(f))
    }

    pub const fn focus(self) -> Focus {
        Self::decode(self.now_code())
    }

    /// The focus before CURSOR / FFT (the high nibble): where the arrows go when CURSOR has nothing to move.
    pub const fn before(self) -> Focus {
        Self::decode(self.before_code())
    }

    pub const fn raw(self) -> u8 {
        self.0
    }

    /// Entering CURSOR / FFT: the focus before = the one it is entered from (kept when already there).
    const fn enter(self, to: u8) -> FocusState {
        if self.now_code() == to { self } else { Self::pack(to, self.now_code()) }
    }

    /// Leaving CURSOR / FFT back to the focus before (that one has no "before" of its own then: CH1); unchanged when the
    /// focus is not `from`.
    const fn leave(self, from: u8) -> FocusState {
        if self.now_code() == from { Self::pack(self.before_code(), 0) } else { self }
    }

    /// FFT is off: a stored "FFT before CURSOR" would bring the focus back to a stale FFT (CH1 instead).
    const fn forget_fft_before(self) -> FocusState {
        if self.before_code() == Self::FFT { Self::pack(self.now_code(), 0) } else { self }
    }

    /// The focus after `event`. A key row keeps the stored "before".
    // Cold (one call per key press that opens a menu): out of the fast-flash hot patterns.
    #[inline(never)]
    pub const fn after(self, event: FocusEvent) -> FocusState {
        let before = self.before_code();
        match event {
            FocusEvent::ChannelKey(c) => Self::pack(Self::code(Focus::Channel(c)), before),
            FocusEvent::HorKey => Self::pack(Self::code(Focus::Horizontal), before),
            FocusEvent::TrigKey => Self::pack(Self::code(Focus::Trigger), before),
            FocusEvent::CursorMenuOpened { type_on } => {
                if type_on {
                    self.enter(Self::CURSOR)
                } else {
                    self
                }
            }
            FocusEvent::CursorTypeSet { type_on } => {
                if type_on {
                    self.enter(Self::CURSOR)
                } else {
                    self.leave(Self::CURSOR)
                }
            }
            FocusEvent::FftMenuOpened { fft_on } => {
                if fft_on {
                    self.enter(Self::FFT)
                } else {
                    self
                }
            }
            FocusEvent::FftSwitched(on) => {
                if on {
                    self.enter(Self::FFT)
                } else {
                    self.leave(Self::FFT).forget_fft_before()
                }
            }
        }
    }
}

/// The menu settings that belong to the acquisition (`user::choices` of the menu values).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MenuChoices {
    pub on: [bool; 2],
    pub coupling: [Coupling; 2],
    pub bw_limit: [bool; 2],
    pub depth: Depth,
    pub trig_source: ChannelId,
    pub slope: Slope,
    pub sweep: Sweep,
    /// Trigger menu Coupling AC.
    pub trig_ac: bool,
    /// Trigger type, condition, time, band, holdoff (Setting TriggerType.. TriggerHoldoff).
    pub trig_qual: crate::acq::TrigQual,
    /// The Measure > Decode options of the serial trigger (`Setup::trig_decode`).
    pub trig_decode: crate::decode::menu::PackedOptions,
    /// HOR XY mode On.
    pub xy: bool,
    /// Acquire menu Acquisition (the setting: Sample, Peak, HiRes).
    pub mode: crate::acq::AcqMode,
    /// HOR page 3 Low-pass (Setting AcqLowPass): k 0..=4, 0 = Off (`SegLp::lp`).
    pub lp: u8,
}

/// The acquisition choices that no menu value holds; they are not stored, so all are off at boot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RuntimeChoices {
    /// CH page 2 Invert On per channel (`UserSettings::invert`).
    pub invert: [bool; 2],
    /// HOR page 3 Segments (`UserSettings::seg_choice`, log2 of the count).
    pub segments: u8,
    /// The take size of the FFT view while the view is on (`take::fft_take_size` of its N).
    pub fft: Option<FftSize>,
}

/// All choices an acquisition is set up from (`user::put_choices`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AcqChoices {
    pub menu: MenuChoices,
    pub runtime: RuntimeChoices,
}

/// The record depth of an FFT view record: depth = the FFT size, so the record fits one recorder
/// slot and is never deep (acq::AcqRegs::deep): a STOP freezes the last complete record and the FFT has its N samples.
pub const fn fft_depth(size: FftSize) -> Depth {
    match size {
        FftSize::K8 => Depth::S8K,
        FftSize::K16 => Depth::S16K,
    }
}

/// 64K is a one-channel Sample depth (deep-depth review SINGLE over the whole store; a PEAK
/// record holds at most 32768 samples): allowed only with exactly one channel on and the
/// Acquisition setting `peak` off.
pub const fn depth_allowed(on: [bool; 2], depth: Depth, peak: bool) -> bool {
    !matches!(depth, Depth::K64) || (on[0] != on[1] && !peak)
}

/// The depth stored for `depth` with channels `on` and the Acquisition setting `peak`: 64K becomes 32K unless exactly
/// one channel is on and Peak is off (the stored setting changes, menu / SCPI / HEAD show 32K;
/// turning the channel off or Peak off again keeps 32K).
pub const fn coerce_depth(on: [bool; 2], depth: Depth, peak: bool) -> Depth {
    if depth_allowed(on, depth, peak) { depth } else { Depth::K32 }
}

/// Held-arrow step multiplier by the repeat number: x1 for the press and repeats 1-5 (the first
/// 500 ms of repeating), x5 for repeats 6-15, x25 from repeat 16 on (repeats come every 100 ms after 500 ms, so x5 from
/// 1.0 s and x25 from 2.0 s of hold). A single press (repeat 0) is always one step. Channel position, trigger level
/// (here) and the cursor lines (ui::cursor, via app::keyrep) use it; the horizontal position has `h_step_mult`.
pub const fn step_mult(repeat: u16) -> i32 {
    match repeat {
        0..=5 => 1,
        6..=15 => 5,
        _ => 25,
    }
}
