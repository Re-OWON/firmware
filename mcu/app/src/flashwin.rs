//! Slot-A write window: between the first `S1E` of slot A and the matching `S1CRC?` the image at
//! offset 0 is incomplete, so the app must not power off (key or auto power-off): a power loss
//! there leaves no configurable image at 0. Pure logic; the fw (main.rs) feeds the console
//! commands and the millisecond clock and asks `power_off_blocked` before it releases the power
//! hold.
//!
//! Rule:
//! - an erase of a 64 KiB block below SLOT_A_END opens the window and marks the block as erased
//!   since the last close;
//! - an `S1W` (program) refreshes the idle timer;
//! - an `S1CRC?` that names the expected CRC closes the window when the flash has that CRC and the
//!   range [address, address + len) covers every marked block: the end-of-write check of the whole
//!   image. It stays open after another CRC (a wrong body under a good header), a CRC over part of
//!   the marked blocks, a plain `S1CRC? <addr> <len>` (a probe), and while the image header of
//!   slot A is still erased: then nothing starts there, whatever CRC the tool expected;
//! - safety timeout: after TIMEOUT_MS without an S1E / S1W the power-off is allowed again (an
//!   aborted tool run must not lock the power key forever). The window itself stays open: the
//!   image is still incomplete (`incomplete`), so the automatic FPGA reload stays off until the
//!   matching S1CRC?;
//! - a slot A that an update left without an image (`image_missing`) opens the window without that timeout while the
//!   running FPGA is the last image (`last_image_runs`): no tool is at work that could have died. It stays open until a
//!   tool has repaired the slot, also across idle times of that tool. When the FPGA has nothing to lose the window opens
//!   too, but the power-off is allowed;
//! - with the lock from `image_missing` held, the power KEY restarts the unit instead (`power_off`: `PowerOff::Restart`),
//!   so the start runs the update step again (`finish_update`); the press bounds the number of tries. The auto power-off
//!   never restarts. A running drive transfer, the console tool's own window (no `image_missing`) and a power-off that
//!   is allowed anyway keep today's rule;
//! - erases outside slot A (slot B, the gap 0C0000..0FFFFF) never open it: the image at 0 stays
//!   intact there.
//!
//! Not covered on purpose: the low-battery power-off (a collapsing supply ends the write anyway)
//! and a reset.

use fpgamap::image::{BLOCK, SLOT_A_END};

/// Slot-A blocks (12 x 64 KiB).
const BLOCKS: u32 = SLOT_A_END / BLOCK;
/// PORRSTF of the reset flags (RCU_RSTSCK): the supply was gone.
pub const POWER_ON_RESET: u32 = 1 << 27;

/// The start found no image in slot A: true = the FPGA still runs one from an earlier power-on, and a power-off loses it.
/// `reset_flags` = RCU_RSTSCK as this start found it.
///
/// With `POWER_ON_RESET` this start began with the slot as it is: what the FPGA runs came from another place and comes
/// again. Other flags beside it do not change that: every app start clears the flags, and only the app writes the slot.
/// A cause that cannot be told counts as a restart: no flag at all, and the software reset after the bootloader's USB
/// drive, which clears the flags. A lock too many ends with the repair or the empty battery, a power-off too many loses
/// the last image.
pub fn last_image_runs(reset_flags: u32, fpga_running: bool) -> bool {
    fpga_running && reset_flags & POWER_ON_RESET == 0
}

/// Idle time (no S1E / S1W) after which an open window stops blocking the power-off.
pub const TIMEOUT_MS: u32 = 10 * 60_000;

#[derive(Clone, Copy, Default)]
#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
pub struct SlotAWindow {
    /// Bit n = slot-A block n erased since the last close; the window is open while any bit is set.
    erased: u16,
    /// Time of the last S1E / S1W of the open window; None = it was idle for TIMEOUT_MS (the power-off is allowed;
    /// kept as None, because the ms clock wraps) or it is not open.
    last_activity_ms: Option<u32>,
    /// Opened by `image_missing`: no idle limit.
    held: bool,
}

impl SlotAWindow {
    pub const fn new() -> Self {
        SlotAWindow { erased: 0, last_activity_ms: None, held: false }
    }

    /// The start found slot A without an image, or its update left it so. Only the block of the header is marked: how
    /// long the image was is not known, and the tool's S1E mark the blocks it writes. `last_runs`: `last_image_runs`;
    /// without it the power-off stays allowed.
    pub fn image_missing(&mut self, last_runs: bool) {
        self.erased |= 1;
        self.held = last_runs;
        self.last_activity_ms = None;
    }

    /// An S1E of `address` reached the flash (not refused before the bus access).
    #[inline(never)]
    pub fn erase(&mut self, address: u32, now_ms: u32) {
        if address < SLOT_A_END {
            self.erased |= 1 << (address / BLOCK);
            self.last_activity_ms = Some(now_ms);
        }
    }

    /// An S1W reached the flash: while the window is open it counts as activity.
    #[inline(never)]
    pub fn program(&mut self, now_ms: u32) {
        if self.erased != 0 {
            self.last_activity_ms = Some(now_ms);
        }
    }

    /// An `S1CRC? <address> <len> [<expected>]` was answered with `found`: it closes the window
    /// when that is the expected CRC, the range covers every erased block and slot A has a header
    /// again. `header_erased` reads the flash; asked only when the rest holds.
    #[inline(never)]
    pub fn crc(
        &mut self,
        address: u32,
        len: u32,
        found: u32,
        expected: Option<u32>,
        header_erased: impl FnOnce() -> bool,
    ) {
        let end = u64::from(address) + u64::from(len);
        let mut covered = self.erased != 0 && expected == Some(found);
        for b in 0..BLOCKS {
            if self.erased & 1 << b != 0 {
                let (lo, hi) = (u64::from(b * BLOCK), u64::from((b + 1) * BLOCK));
                covered &= u64::from(address) <= lo && end >= hi;
            }
        }
        if covered && !header_erased() {
            self.erased = 0;
            self.held = false;
        }
    }

    /// True from the first S1E of slot A to the matching S1CRC?, however long that takes: the image at 0 must not be
    /// loaded.
    pub fn incomplete(&self) -> bool {
        self.erased != 0
    }

    /// True while the app must refuse the power key and the auto power-off: the window is open, and held or not idle.
    #[inline(never)]
    pub fn power_off_blocked(&mut self, now_ms: u32) -> bool {
        if self.last_activity_ms.is_some_and(|t| now_ms.wrapping_sub(t) >= TIMEOUT_MS) {
            self.last_activity_ms = None;
        }
        self.erased != 0 && (self.held || self.last_activity_ms.is_some())
    }
}

/// What a due power key / auto power-off does (`SlotAWindow::power_off`).
#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(test, derive(Debug))]
pub enum PowerOff {
    /// Nothing: not due, or refused.
    Refused,
    /// Release the power hold.
    Off,
    /// Slot A has no image and the power KEY was pressed: end the files and reset, the start runs the update step.
    Restart,
}

impl SlotAWindow {
    /// The verdict for a due power key (`key`) or auto power-off (`key` false). Asked only when one is due.
    /// `drive_busy`: a USB drive transfer runs (no reset then, as for the console REBOOT).
    #[inline]
    pub fn power_off(&mut self, now_ms: u32, key: bool, drive_busy: bool) -> PowerOff {
        if !self.power_off_blocked(now_ms) {
            PowerOff::Off
        } else if key && self.held && !drive_busy {
            PowerOff::Restart
        } else {
            PowerOff::Refused
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The CRC the flash has in these tests.
    const FOUND: u32 = 0x6C3C_B26C;

    #[test]
    fn window_refuses_power_off_until_the_covering_crc() {
        let mut w = SlotAWindow::new();
        assert!(!w.power_off_blocked(0));
        // slot B / the gap never open it
        w.erase(0x0D_0000, 10);
        w.erase(0x10_0000, 10);
        assert!(!w.power_off_blocked(20));
        // first S1E of slot A opens it; erases of blocks 0 and 2, S1W keeps it alive
        w.erase(0, 1_000);
        w.erase(0x02_0000, 2_000);
        w.program(3_000);
        assert!(w.power_off_blocked(3_001));
        // a CRC over part of the erased blocks, or one that misses a block, leaves it open
        w.crc(0, 0x01_0000, FOUND, Some(FOUND), || false);
        assert!(w.power_off_blocked(4_000));
        w.crc(0x01_0000, 0x10_0000, FOUND, Some(FOUND), || false);
        assert!(w.power_off_blocked(4_000));
        // the CRC over blocks 0..3 covers both: closed, power-off allowed again
        w.crc(0, 0x03_0000, FOUND, Some(FOUND), || false);
        assert!(!w.power_off_blocked(5_000));
        // a CRC outside any window changes nothing; the next S1E opens a new one
        w.crc(0, 0x0C_0000, FOUND, Some(FOUND), || false);
        w.erase(0x0B_0000, 6_000);
        assert!(w.power_off_blocked(6_001));
        w.crc(0, 0xB_0000 + 0x1_0000, FOUND, Some(FOUND), || false);
        assert!(!w.power_off_blocked(6_002));
    }

    #[test]
    fn window_times_out_after_ten_idle_minutes() {
        let mut w = SlotAWindow::new();
        w.erase(0, 100);
        assert!(w.power_off_blocked(100 + TIMEOUT_MS - 1));
        // S1W restarts the idle time
        w.program(100 + TIMEOUT_MS - 1);
        assert!(w.power_off_blocked(100 + 2 * TIMEOUT_MS - 2));
        assert!(!w.power_off_blocked(100 + 2 * TIMEOUT_MS - 1));
        // allowed until the next S1E / S1W, also across the u32 ms wrap; the image stays incomplete until the CRC
        assert!(!w.power_off_blocked(100 + 2 * TIMEOUT_MS));
        assert!(!w.power_off_blocked(100 + TIMEOUT_MS));
        assert!(w.incomplete());
        w.crc(0, SLOT_A_END, FOUND, Some(FOUND), || false);
        assert!(!w.incomplete());
        w.erase(0x04_0000, u32::MAX - 5);
        assert!(w.power_off_blocked(10));
    }

    #[test]
    fn only_a_restart_under_a_running_fpga_refuses_the_power_off() {
        let (pin, por, sw, watchdog, window, low_power) =
            (1 << 26, 1 << 27, 1 << 28, 1 << 29, 1 << 30, 1 << 31);
        // (flags, last image runs); a power-on sets the pin flag too
        let causes = [
            (por, false),
            (por | pin, false),
            (por | pin | sw, false),
            (por | watchdog, false),
            (sw, true),
            (watchdog, true),
            (watchdog | pin, true),
            (sw | pin, true),
            (pin, true),
            (window, true),
            (low_power, true),
            (0, true), // cannot be told
        ];
        for (flags, runs) in causes {
            for irc40k in [0, 0b11] {
                assert_eq!(last_image_runs(flags | irc40k, true), runs, "{flags:#x}");
                assert!(
                    !last_image_runs(flags | irc40k, false),
                    "no FPGA runs: nothing to lose, {flags:#x}"
                );
            }
            let mut w = SlotAWindow::new();
            w.image_missing(last_image_runs(flags, true));
            for ms in [0, TIMEOUT_MS, u32::MAX] {
                assert_eq!(w.power_off_blocked(ms), runs, "{flags:#x} at {ms}");
                assert!(w.incomplete(), "no reload of a missing image");
            }
        }
    }

    #[test]
    fn a_tool_after_a_power_on_has_its_own_window() {
        let mut w = SlotAWindow::new();
        w.image_missing(false);
        w.erase(0, 1_000);
        assert!(w.power_off_blocked(2_000));
        assert!(!w.power_off_blocked(1_000 + TIMEOUT_MS));
    }

    #[test]
    fn a_missing_image_refuses_power_off_without_a_time_limit() {
        let mut w = SlotAWindow::new();
        w.image_missing(true);
        for ms in [0, TIMEOUT_MS, 3 * TIMEOUT_MS, u32::MAX, 5] {
            assert!(w.power_off_blocked(ms) && w.incomplete(), "{ms}");
        }
        // a repair that stops half-way does not bring the limit back
        w.erase(0, 1_000);
        w.erase(0x01_0000, 2_000);
        w.program(3_000);
        assert!(w.power_off_blocked(3_000 + TIMEOUT_MS));
        // the whole repair of an image of 10 blocks closes it; the next window of the tool has its limit again
        w.crc(0, 0x0A_0000, FOUND, Some(FOUND), || false);
        assert!(!w.power_off_blocked(3_000 + TIMEOUT_MS) && !w.incomplete());
        w.erase(0, 10_000);
        assert!(!w.power_off_blocked(10_000 + TIMEOUT_MS));
    }

    #[test]
    fn a_covering_crc_over_an_erased_header_leaves_the_window_open() {
        // the tool's own window, and the one of an update that left no image
        for missing in [false, true] {
            let mut w = SlotAWindow::new();
            if missing {
                w.image_missing(true);
                w.crc(0, SLOT_A_END, FOUND, Some(FOUND), || true);
                assert!(w.incomplete());
            }
            for block in 0..10 {
                w.erase(block * BLOCK, 1_000);
            }
            w.crc(0, 10 * BLOCK, FOUND, Some(FOUND), || true);
            assert!(w.power_off_blocked(2_000) && w.incomplete());
            // the repair to its end: the header is there
            w.program(3_000);
            w.crc(0, 10 * BLOCK, FOUND, Some(FOUND), || false);
            assert!(!w.power_off_blocked(4_000) && !w.incomplete());
        }
        // without a window, or over a part of it, the flash is not read
        let mut w = SlotAWindow::new();
        w.crc(0, SLOT_A_END, FOUND, Some(FOUND), || unreachable!());
        w.erase(BLOCK, 0);
        w.crc(0, BLOCK, FOUND, Some(FOUND), || unreachable!());
    }

    #[test]
    fn only_the_expected_crc_closes_the_window() {
        for missing in [false, true] {
            let mut w = SlotAWindow::new();
            if missing {
                w.image_missing(true);
            }
            for block in 0..10 {
                w.erase(block * BLOCK, 1_000);
            }
            // a wrong body under a good header, and a plain probe; the header is not even read
            for expected in [Some(FOUND ^ 1), Some(0), None] {
                w.crc(0, SLOT_A_END, FOUND, expected, || unreachable!());
                assert!(w.power_off_blocked(2_000) && w.incomplete(), "{expected:?}");
            }
            w.crc(0, SLOT_A_END, FOUND, Some(FOUND), || false);
            assert!(!w.power_off_blocked(2_000) && !w.incomplete());
        }
    }

    #[test]
    fn missing_image_lock_restarts_on_key_only() {
        let mut w = SlotAWindow::new();
        w.image_missing(true);
        assert_eq!(w.power_off(1_000, true, false), PowerOff::Restart);
        assert_eq!(w.power_off(1_000, false, false), PowerOff::Refused); // auto power-off: nothing
        assert_eq!(w.power_off(1_000, true, true), PowerOff::Refused); // drive transfer running
        assert_eq!(w.power_off(2 * TIMEOUT_MS, true, false), PowerOff::Restart); // no idle limit
        w.crc(0, SLOT_A_END, FOUND, Some(FOUND), || false); // repaired
        assert_eq!(w.power_off(3_000, true, false), PowerOff::Off);
    }

    #[test]
    fn tool_window_and_unlocked_cases_keep_the_rule() {
        let mut w = SlotAWindow::new();
        w.erase(0, 100); // the console tool's own window: refused, not a restart
        assert_eq!(w.power_off(200, true, false), PowerOff::Refused);
        assert_eq!(w.power_off(200, false, false), PowerOff::Refused);
        assert_eq!(w.power_off(100 + TIMEOUT_MS, true, false), PowerOff::Off);
        let mut w = SlotAWindow::new();
        assert_eq!(w.power_off(5, true, false), PowerOff::Off); // no window
        w.image_missing(false); // the FPGA has nothing to lose: the power-off is allowed
        assert_eq!(w.power_off(5, true, false), PowerOff::Off);
        assert_eq!(w.power_off(5, false, false), PowerOff::Off);
    }
}
