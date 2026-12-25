//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

impl FocusState {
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
