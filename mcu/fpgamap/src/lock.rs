//! What the app does when an FPGA PLL lost its lock (register 0x4A, sticky until the FPGA is loaded
//! again): the state machines of the image may have taken a bad clock edge and no register shows
//! it, so the image is loaded once more and every setting is written again. Once only: a lock that
//! is lost again has a cause a reload does not remove, and a scope that reloads over and over
//! cannot be used at all.

use crate::Bus;

/// Time between two reads of 0x4A.
pub const POLL_MS: u32 = 500;

/// What one poll asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockAction {
    Nothing,
    /// Load the image again (`image::reload`), write every setting, tell the user.
    Reload,
    /// The lock was lost again after the reload, or the reload did not happen: tell the user,
    /// change nothing.
    Report,
}

/// The rule from one poll to the next.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LockWatch {
    /// The one automatic reload since the app started was asked for.
    reloaded: bool,
    /// The present loss was reported; false again when 0x4A reads 0 (someone loaded the FPGA).
    reported: bool,
}

impl LockWatch {
    pub const fn new() -> Self {
        LockWatch { reloaded: false, reported: false }
    }

    /// The app loaded the image at its start: that was the one automatic reload, a loss is only
    /// reported.
    pub fn reloaded_at_start(&mut self) {
        self.reloaded = true;
    }

    /// `lost` = `read_lock_lost`. `may_reload` = false puts the reload off to a later poll: a file
    /// save reads the record out, or the image in the flash is only half written.
    pub fn step(&mut self, lost: bool, may_reload: bool) -> LockAction {
        if !lost {
            self.reported = false;
            LockAction::Nothing
        } else if !self.reloaded {
            self.reloaded = may_reload;
            if may_reload { LockAction::Reload } else { LockAction::Nothing }
        } else if core::mem::replace(&mut self.reported, true) {
            LockAction::Nothing
        } else {
            LockAction::Report
        }
    }
}

/// 0x4A bit 0: a PLL lost its lock since the image started. Only on an image of this register map:
/// 0x4A means something else on others. An image of this map without the row reads 0.
pub fn read_lock_lost<B: Bus>(bus: &mut B) -> bool {
    bus.read_row(crate::regs::PLL_LOCK_LOST) & 1 != 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use LockAction::{Nothing, Reload, Report};
    use fpga_model::{Answers, RegFile};

    /// One poll of an image whose 0x4A reads `value`.
    fn poll(watch: &mut LockWatch, value: u16) -> LockAction {
        let mut bus = RegFile::with(Answers::new(&[(crate::regs::PLL_LOCK_LOST.addr(), value)]));
        let action = watch.step(read_lock_lost(&mut bus), true);
        assert!(bus.writes().is_empty());
        action
    }

    #[test]
    fn lost_once_reloads_once() {
        let mut w = LockWatch::new();
        assert_eq!([0, 1, 0, 0].map(|v| poll(&mut w, v)), [Nothing, Reload, Nothing, Nothing]);
    }

    /// Also the reload that did not clear the bit (the image ignored the key): a report, no second
    /// try.
    #[test]
    fn lost_again_is_reported_once_per_loss() {
        let mut w = LockWatch::new();
        assert_eq!(
            [1, 0, 1, 1, 1].map(|v| poll(&mut w, v)),
            [Reload, Nothing, Report, Nothing, Nothing]
        );
        assert_eq!(
            [0, 1, 1].map(|v| poll(&mut w, v)),
            [Nothing, Report, Nothing],
            "reloaded by hand, lost once more"
        );
        let mut w = LockWatch::new();
        assert_eq!([1, 1, 1].map(|v| poll(&mut w, v)), [Reload, Report, Nothing]);
    }

    #[test]
    fn never_lost_does_nothing() {
        let mut w = LockWatch::new();
        assert!((0..1000).all(|_| poll(&mut w, 0) == Nothing));
        assert_eq!(w, LockWatch::new());
    }

    /// An absent row reads 0; bits above bit 0 have no meaning.
    #[test]
    fn image_without_the_row_does_nothing() {
        let mut bus = RegFile::with(());
        assert_eq!(LockWatch::new().step(read_lock_lost(&mut bus), true), Nothing);
        assert_eq!(poll(&mut LockWatch::new(), 0xFFFE), Nothing);
    }

    #[test]
    fn a_reload_put_off_is_not_used_up() {
        let mut w = LockWatch::new();
        assert_eq!(
            [w.step(true, false), w.step(true, false), w.step(true, true)],
            [Nothing, Nothing, Reload]
        );
    }
}
