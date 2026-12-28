//! The save guard of the key path (fw pass/keys.rs `menu_act_run`): a file write is refused below
//! the flash floor (`flash_floor`, low_battery.rs), right after a host write to the drive and while
//! the PC has the unsafe drive.
//! Pure; host tests inline.

use crate::low_battery::{Low, flash_floor};

/// Why a file save is refused (the note shown; the unsafe drive first, then the battery).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveRefusal {
    /// The PC has the unsafe drive until the restart.
    Unprotected,
    /// Below the flash floor (BAT FORCE applied by the caller's `mv`): a power-off during the FAT
    /// erase/program loses the volume.
    BatteryLow,
    /// The host wrote to the drive less than the window ago.
    HostWriting,
}

/// What the USB host does with the drive.
#[derive(Clone, Copy, Debug, Default)]
pub struct HostUse {
    /// The unsafe drive is on (`msc::Disk::is_unprotected`).
    pub unprotected: bool,
    /// The ms of the last host block write.
    pub wrote_ms: Option<u32>,
}

/// Save-refusal decision of the key path: only a file write (`file_write`) is refused. `mv` reads
/// the battery and runs only for a file write; a missing reading never refuses (unlike arm / S1E).
/// `window_ms` = how long a save waits after a host block write.
pub fn save_refusal(
    file_write: bool,
    mv: impl FnOnce() -> Option<u32>,
    host: HostUse,
    ms: u32,
    window_ms: u32,
) -> Option<SaveRefusal> {
    if !file_write {
        return None;
    }
    if host.unprotected {
        Some(SaveRefusal::Unprotected)
    } else if matches!(flash_floor(mv()), Err(Low::Below(_))) {
        Some(SaveRefusal::BatteryLow)
    } else if host.wrote_ms.is_some_and(|t| ms.wrapping_sub(t) < window_ms) {
        Some(SaveRefusal::HostWriting)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wrote(wrote_ms: Option<u32>) -> HostUse {
        HostUse { unprotected: false, wrote_ms }
    }

    /// The PC has the unsafe drive: whatever the battery and the last write say, the user reads why
    /// nothing is saved; an act that writes no file goes on.
    #[test]
    fn every_save_is_refused_while_the_pc_has_the_unsafe_drive() {
        let host = HostUse { unprotected: true, wrote_ms: Some(100) };
        for mv in [None, Some(3499), Some(4000)] {
            assert_eq!(
                save_refusal(true, || mv, host, 101, 3000),
                Some(SaveRefusal::Unprotected),
                "{mv:?}"
            );
        }
        assert_eq!(save_refusal(false, || None, host, 101, 3000), None);
    }

    #[test]
    fn save_refusal_not_a_file_write_reads_nothing() {
        let r = save_refusal(false, || panic!("battery read"), wrote(Some(100)), 100, 3000);
        assert_eq!(r, None);
    }

    #[test]
    fn save_refusal_battery_low_wins_over_host_write() {
        assert_eq!(
            save_refusal(true, || Some(3499), wrote(Some(100)), 101, 3000),
            Some(SaveRefusal::BatteryLow)
        );
    }

    #[test]
    fn save_refusal_host_write_inside_the_window() {
        assert_eq!(
            save_refusal(true, || Some(4000), wrote(Some(1000)), 3999, 3000),
            Some(SaveRefusal::HostWriting)
        );
        assert_eq!(
            save_refusal(true, || Some(4000), wrote(Some(1000)), 4000, 3000),
            None,
            "window over"
        );
        // ms wraps
        assert_eq!(
            save_refusal(true, || Some(4000), wrote(Some(u32::MAX - 10)), 5, 3000),
            Some(SaveRefusal::HostWriting)
        );
    }

    /// The log acts through the fw guard (`save_refusal(a.writes_drive(), ..)`): a start is refused
    /// at a low battery and right
    /// after a host write, a stop (it only ends the log) always passes.
    #[test]
    fn log_stop_passes_the_save_guard_a_start_does_not() {
        use ui::menu::Act;
        for (mv, host) in [(Some(3499), None), (Some(4000), Some(1000)), (Some(3499), Some(1000))] {
            let guard = |a: Act| save_refusal(a.writes_drive(), || mv, wrote(host), 1001, 3000);
            assert_eq!(guard(Act::LogStop), None, "stop at {mv:?} / {host:?}");
            assert!(guard(Act::LogStart).is_some(), "start at {mv:?} / {host:?}");
        }
    }

    #[test]
    fn save_refusal_allowed_cases() {
        assert_eq!(save_refusal(true, || Some(3500), wrote(None), 0, 3000), None);
        assert_eq!(
            save_refusal(true, || None, wrote(None), 0, 3000),
            None,
            "unreadable ADC does not block a save"
        );
    }
}
