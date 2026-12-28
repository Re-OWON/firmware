//! Restarts by the watchdog in a row, kept in RAM that survives a reset: how the bootloader finds
//! an app that crashes at every start. The bootloader counts and starts the USB rescue at
//! `RESCUE_AT`; the app sets the count to 0 once it has run for `GOOD_RUN_MS`. Any other kind of
//! reset ends the row. The count is two words, the second a check value, so the random RAM after
//! power-on reads as 0. Pure part: the words are read and written by the bootloader's run.rs and by
//! fw/src/fault.rs.

/// The 8 bytes of RAM that survive a reset, after fw/memory.x `PRESERVED` and the 8 bytes of
/// fw/src/loaded_image.rs (the last 16 bytes of RAM stay free).
pub const ADDRESS: u32 = 0x2000_FFE8;
/// Restarts in a row at which the bootloader starts the rescue instead of the app.
pub const RESCUE_AT: u32 = 3;
/// Uptime after which the app counts as running. Longer than the longest watchdog period: 3000
/// counts of 256 clocks take 19.2 s at 40 kHz and 25.6 s at 30 kHz, the slowest the oscillator
/// gets.
pub const GOOD_RUN_MS: u32 = 30_000;
const CHECK: u32 = u32::from_le_bytes(*b"Loop");

/// The two words that hold `count`.
pub const fn words(count: u32) -> [u32; 2] {
    [count, count ^ CHECK]
}

/// The count the two words hold; 0 when the check value does not fit.
pub fn count(words: [u32; 2]) -> u32 {
    if words[0] ^ words[1] == CHECK { words[0] } else { 0 }
}

/// The count at a start: one more after a reset by the watchdog, else 0.
pub fn at_start(words: [u32; 2], by_watchdog: bool) -> u32 {
    if by_watchdog { count(words).saturating_add(1) } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_count_reads_back_and_a_damaged_word_reads_as_0() {
        for n in [0, 1, 2, RESCUE_AT, u32::MAX] {
            assert_eq!(count(words(n)), n);
            assert_eq!(at_start(words(n), true), n.saturating_add(1));
            assert_eq!(at_start(words(n), false), 0);
            for bit in 0..64 {
                let mut damaged = words(n);
                damaged[bit / 32] ^= 1 << (bit % 32);
                assert_eq!(count(damaged), 0, "bit {bit}");
            }
        }
        // cleared and erased RAM
        assert_eq!((count([0; 2]), count([u32::MAX; 2])), (0, 0));
    }

    #[test]
    #[expect(
        clippy::assertions_on_constants,
        reason = "the assertion pins a compile-time layout / table fact next to the code that relies on it; a const assertion would hide it from the test report"
    )]
    fn the_app_counts_as_running_only_after_the_longest_watchdog_period() {
        assert!(GOOD_RUN_MS > 3000 * 256 / 30);
    }

    #[test]
    fn the_words_lie_between_the_app_s_preserved_ram_and_the_last_16_bytes() {
        let memory = include_str!("../../fw/memory.x");
        assert!(memory.contains("PRESERVED : ORIGIN = 0x2000FF00, LENGTH = 0xE0"));
        assert_eq!((ADDRESS, ADDRESS + 8), (0x2000_FF00 + 0xE0 + 8, 0x2000_FFF0));
    }
}
