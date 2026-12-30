//! The image at the start of the app. An update writes slot A and restarts the main chip only, so
//! the FPGA may still run the image it had before. The app cannot read the content of the running
//! image, and the build word (0x06) stands nowhere in the bytes of slot A. It therefore keeps the
//! fingerprint of slot A as the FPGA loaded it (`words`, in RAM that survives a reset) and compares
//! it with slot A at the next start (`judge`).

use crate::image::{
    HEADER_BYTES, ImageState, Loaded, SLOT_A_END, is_held_span_erased, is_own_image,
};

/// Every image of ours has the same length of pre-load data, so its frames start here.
const FRAMES: u32 = 0x2BC8;
/// Configuration frames of the EG4X20.
const FRAME_COUNT: u32 = 1259;
/// A frame in the stream: its data, its CRC-16, 4 bytes of 0.
const FRAME_DATA_BYTES: u32 = 488;
const FRAME_BYTES: u32 = FRAME_DATA_BYTES + 6;
const _: () = assert!(FRAMES + FRAME_COUNT * FRAME_BYTES <= SLOT_A_END);

/// The fingerprint of the image in slot A: a CRC-32 (`crc` continues one) over its header and the
/// CRC-16 of every configuration frame, so any changed logic changes it, for 2.6 KB read instead of
/// the slot. None = no whole image of ours in the slot: a slot whose write did not end has the
/// header and the frame CRCs of the finished one. `read` reads the configuration flash, `kick` the
/// watchdog.
pub fn fingerprint(
    read: impl Fn(u32, &mut [u8]),
    crc: impl Fn(u32, &[u8]) -> u32,
    kick: &mut dyn FnMut(),
) -> Option<u32> {
    let mut header = [0; HEADER_BYTES];
    read(0, &mut header);
    if !is_own_image(&header) || is_held_span_erased(0, &read) {
        return None;
    }
    let mut sum = crc(0, &header);
    for frame in 0..FRAME_COUNT {
        let mut frame_crc = [0; 2];
        read(FRAMES + frame * FRAME_BYTES + FRAME_DATA_BYTES, &mut frame_crc);
        sum = crc(sum, &frame_crc);
        kick();
    }
    Some(sum)
}

/// What the app does about the image it finds at its start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartAction {
    /// The FPGA runs what slot A holds, or slot A holds no whole image of ours.
    Keep,
    /// Slot A holds another image of ours: load it through the trigger of the running one.
    Reload,
    /// The same, but the running image has no trigger: only a power-on loads slot A.
    PowerCycle,
}

/// The rule at the start. `power_on` = this start follows a power-on, at which the FPGA loaded
/// slot A itself; a running image without the trigger is not slot A even then (the original
/// bootloader writes slot A and starts the app without a reset). `slot_a` = its `fingerprint` now,
/// `loaded` = the one kept when the FPGA loaded (None = not known: the last load was slot B, or an
/// app that keeps none ran). While no image answers the FPGA may be configuring itself: the caller
/// does not read slot A then.
pub fn judge(
    running: &Loaded,
    power_on: bool,
    slot_a: Option<u32>,
    loaded: Option<u32>,
) -> StartAction {
    if running.state() == ImageState::Missing || slot_a.is_none() {
        StartAction::Keep
    } else if !running.has_trigger() {
        StartAction::PowerCycle
    } else if power_on || slot_a == loaded {
        StartAction::Keep
    } else {
        StartAction::Reload
    }
}

const CHECK: u32 = u32::from_le_bytes(*b"Slot");

/// The two words kept for `loaded`: the fingerprint and a check value; both 0 = None.
pub const fn words(loaded: Option<u32>) -> [u32; 2] {
    match loaded {
        Some(fingerprint) => [fingerprint, fingerprint ^ CHECK],
        None => [0; 2],
    }
}

/// The fingerprint `words` hold; None when the check value does not fit (RAM after a power-on).
pub fn loaded(words: [u32; 2]) -> Option<u32> {
    (words[0] ^ words[1] == CHECK).then_some(words[0])
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use crate::regs::{IMAGE_ID_V3, MAP_REV_V3, image_kind::PRODUCT_WORD};

    fn ours(map_rev: u16) -> Loaded {
        Loaded::judge(1, IMAGE_ID_V3, Some((map_rev, 0x1221)), Some(PRODUCT_WORD))
    }

    #[test]
    fn a_kept_fingerprint_reads_back_and_damaged_words_read_as_none() {
        for kept in [Some(0), Some(1), Some(u32::MAX), Some(CHECK), None] {
            assert_eq!(loaded(words(kept)), kept);
        }
        for bit in 0..64 {
            let mut damaged = words(Some(0x1234_5678));
            damaged[bit / 32] ^= 1 << (bit % 32);
            assert_eq!(loaded(damaged), None, "bit {bit}");
        }
        assert_eq!(loaded([u32::MAX; 2]), None);
    }

    #[test]
    fn a_newer_slot_a_is_loaded_once_by_an_image_with_the_trigger() {
        // an older map revision too, on which the scope functions are off
        for running in [ours(MAP_REV_V3), ours(0x0301)] {
            for before in [Some(1), None] {
                assert_eq!(judge(&running, false, Some(2), before), StartAction::Reload);
            }
            assert_eq!(judge(&running, false, Some(2), Some(2)), StartAction::Keep, "same image");
            assert_eq!(judge(&running, true, Some(2), None), StartAction::Keep, "power-on");
            assert_eq!(judge(&running, false, None, Some(1)), StartAction::Keep, "slot A empty");
        }
    }

    #[test]
    fn an_image_without_the_trigger_needs_a_power_on() {
        let foreign = Loaded::judge(1, 0x0001, None, None);
        assert_eq!(judge(&foreign, false, Some(2), None), StartAction::PowerCycle);
        assert_eq!(judge(&foreign, false, Some(2), Some(2)), StartAction::PowerCycle);
        // slot A was written after the power-on, and the app started without a reset
        assert_eq!(judge(&foreign, true, Some(2), None), StartAction::PowerCycle);
        assert_eq!(judge(&foreign, false, None, None), StartAction::Keep, "nothing to load");
        assert_eq!(judge(&Loaded::NONE, false, Some(2), None), StartAction::Keep, "no image");
    }

    #[test]
    fn a_changed_header_or_frame_changes_the_fingerprint_and_a_foreign_slot_has_none() {
        let mut slot = std::vec![0u8; SLOT_A_END as usize];
        let of = |slot: &[u8]| {
            let read = |at: u32, buf: &mut [u8]| {
                buf.copy_from_slice(&slot[at as usize..at as usize + buf.len()]);
            };
            fingerprint(read, crc32::crc32, &mut || ())
        };
        assert_eq!(of(&slot), None, "erased to 0");
        slot[0x20..0x24].copy_from_slice(&[0xCC, 0x55, 0xAA, 0x33]);
        slot[0x38..0x40].copy_from_slice(&[0xC3, 0, 0, 6, 0xD2, 0xB0, 0x4B, 0xB1]);
        let first = of(&slot).unwrap();
        for frame in [0, FRAME_COUNT - 1] {
            let mut other = slot.clone();
            other[(FRAMES + frame * FRAME_BYTES + FRAME_DATA_BYTES) as usize] ^= 1;
            assert_ne!(of(&other), Some(first), "frame {frame}");
        }
        slot[0x3F] &= !1; // no trigger
        assert_eq!(of(&slot), None);
    }
}
