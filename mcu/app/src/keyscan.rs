//! Keypad debounce: the fw keypad (fw keypad.rs `Keypad::poll`) completes one scan word every three
//! main-loop passes (one phase per pass, each phase at least `PHASE_MS`), so the scan period is the
//! pass time x 3. A fixed count of equal scans made the press and release latency scale with the
//! pass time: 3 scans at 5 ms passes = 30..45 ms per edge, and a quick tap (press or gap shorter
//! than that) was lost. The debounce is a time span instead: a word is accepted once it was read in
//! `MIN_SCANS` consecutive scans spanning at least `DEBOUNCE_MS` (first sighting to now). At 1 ms
//! phases (3 ms scans) that is the third equal scan, as before; at longer passes the second one.

use ui::menu::Key;

/// Shortest span (ms) from the first sighting of a word to its acceptance (contact bounce of the
/// panel keys is shorter).
pub const DEBOUNCE_MS: u32 = 6;
/// Equal consecutive scans needed at least (one scan alone is never accepted, whatever its age).
pub const MIN_SCANS: u8 = 2;
/// Settle time of one scan phase (fw keypad.rs `PHASE_CYCLES` = 1 ms at 120 MHz).
pub const PHASE_MS: u32 = 1;

/// The debounced keypad word (bit = 0: line low; `idle` = no key).
#[derive(Clone, Copy, Debug)]
pub struct Debounce {
    candidate: u16,
    first_ms: u32,
    scans: u8,
    /// Debounced word.
    pub word: u16,
}

impl Debounce {
    pub const fn new(idle: u16) -> Debounce {
        Debounce { candidate: idle, first_ms: 0, scans: 0, word: idle }
    }

    /// One complete scan `word` at `now_ms`; Some(word) when the debounced word changes to it.
    pub fn scan(&mut self, word: u16, now_ms: u32) -> Option<u16> {
        if word != self.candidate {
            (self.candidate, self.first_ms, self.scans) = (word, now_ms, 1);
            return None;
        }
        self.scans = self.scans.saturating_add(1);
        if word == self.word
            || self.scans < MIN_SCANS
            || now_ms.wrapping_sub(self.first_ms) < DEBOUNCE_MS
        {
            return None;
        }
        self.word = word;
        Some(word)
    }
}

/// The scan word with no key down: every line reads high.
pub const IDLE_WORD: u16 = 0x3FF;

/// Every known scan word with its key (`None`: no key down). The index is the key's number in the
/// console reply `KEY?`, so a new row goes to the end. The two chords are the words of both their
/// keys combined (bitwise AND, a line reads low for either key).
const KEY_TABLE: [(u16, Option<Key>); 21] = [
    (IDLE_WORD, None),
    (0x37B, Some(Key::F1)),
    (0x3BB, Some(Key::F2)),
    (0x3DB, Some(Key::F3)),
    (0x3EB, Some(Key::F4)),
    (0x377, Some(Key::Mode)),
    (0x3B7, Some(Key::Chan)),
    (0x3D7, Some(Key::Hor)),
    (0x3E7, Some(Key::Return)),
    (0x2FF, Some(Key::System)),
    (0x1FF, Some(Key::Save)),
    (0x3BE, Some(Key::Up)),
    (0x3BD, Some(Key::Down)),
    (0x37E, Some(Key::Left)),
    (0x3DE, Some(Key::Right)),
    (0x3EE, Some(Key::Measure)),
    (0x3ED, Some(Key::Auto)),
    (0x37D, Some(Key::Trigger)),
    (0x3DD, Some(Key::RunStop)),
    (0x35E, Some(Key::LeftRight)),
    (0x3BC, Some(Key::UpDown)),
];

/// Scan word -> key number (its `KEY_TABLE` index, 0 = idle), None = unknown pattern.
pub fn decode(word: u16) -> Option<u8> {
    KEY_TABLE.iter().position(|&(w, _)| w == word).map(|i| i as u8)
}

/// Key number -> menu key; None = idle or no number of the table.
fn menu_key(code: u8) -> Option<Key> {
    KEY_TABLE.get(usize::from(code))?.1
}

/// The `Held` input of the per-pass keyrep update: the debounced scan, or while a console
/// `KEY <name> HOLD <ms>` is active that key instead (physical keys idle). Not inlined: main's
/// inlining budget is tight (stack-frame margin).
#[inline(never)]
pub fn held(
    code: Option<u8>,
    hold: &mut crate::keyrep::ConsoleHold,
    now_ms: u32,
) -> crate::keyrep::Held {
    use crate::keyrep::Held;
    let scanned = match code {
        Some(0) => Held::Idle,
        Some(c) => menu_key(c).map_or(Held::Unknown, Held::Key),
        None => Held::Unknown,
    };
    hold.held(scanned, now_ms)
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec::Vec;

    const IDLE: u16 = IDLE_WORD;
    /// F4 (`KEY_TABLE` entry 4): row bits 0..3 = 0xB, column bits 4..7 = 0xE.
    const F4: u16 = 0x3EB;

    /// The fw scan timing (keypad.rs `Keypad::poll`): one phase per main-loop pass once `PHASE_MS`
    /// passed since the last one; phases Direct -> Rows (row bits read) -> Columns (column bits
    /// read, word complete). `down(t)` = the key is closed at ms t. Returns the times of the
    /// accepted presses (idle -> F4).
    fn run(pass_ms: u32, end_ms: u32, down: impl Fn(u32) -> bool) -> Vec<u32> {
        let mut d = Debounce::new(IDLE);
        let (mut phase, mut phase_at, mut rows_down) = (0u8, 0u32, false);
        let mut presses = Vec::new();
        let mut t = 0;
        while t < end_ms {
            if t.wrapping_sub(phase_at) >= PHASE_MS {
                phase_at = t;
                match phase {
                    0 => phase = 1, // Direct: no direct key (F4 is a matrix key)
                    1 => {
                        rows_down = down(t);
                        phase = 2;
                    }
                    _ => {
                        let cols_down = down(t);
                        let word = (if rows_down { 0x30B } else { 0x30F })
                            | (if cols_down { 0x0E0 } else { 0x0F0 });
                        let was = d.word;
                        if d.scan(word, t) == Some(F4) && was == IDLE {
                            presses.push(t);
                        }
                        phase = 0;
                    }
                }
            }
            t += pass_ms;
        }
        presses
    }

    /// At 5 ms passes (LOOP? max 4706 us on the GEN screen) a held F4 is accepted on its second
    /// full scan (<= 2 scans + one partial = 40 ms after the press), not the third (45 ms and
    /// more).
    #[test]
    fn press_latency_at_5ms_passes() {
        let p = run(5, 300, |t| t >= 1);
        assert_eq!(p.len(), 1);
        assert!(p[0] <= 1 + 40, "F4 accepted at {} ms", p[0]);
    }

    /// Quick F3/F4 taps (35 ms down, 35 ms up) at 5 ms passes are each one press, none lost.
    #[test]
    fn quick_taps_counted_at_5ms_passes() {
        let taps = 6;
        let p = run(5, 70 * taps + 100, |t| t >= 10 && t < 10 + 70 * taps && (t - 10) % 70 < 35);
        assert_eq!(p.len() as u32, taps, "presses at {p:?}");
    }

    /// Fast passes keep the 1 ms phase timing: the press is accepted on the third equal scan (6 ms
    /// after the first).
    #[test]
    fn fast_passes_keep_three_scans() {
        let p = run(1, 100, |t| t >= 10);
        assert_eq!(p, [18]); // the 3-scan rule gave 18 too
    }

    /// Contact bounce (2 ms on / 2 ms off for 20 ms) is no press until the contact is stable for
    /// DEBOUNCE_MS.
    #[test]
    fn bounce_is_not_a_press() {
        let p = run(1, 200, |t| ((10..30).contains(&t) && (t / 2) % 2 == 0) || t >= 30);
        assert_eq!(p.len(), 1);
        assert!(p[0] >= 30 + DEBOUNCE_MS, "accepted at {} ms", p[0]);
        // A single scan is never accepted, however long the pass.
        let mut d = Debounce::new(IDLE);
        assert_eq!(d.scan(F4, 0), None);
        assert_eq!(d.scan(IDLE, 100), None);
        assert_eq!(d.scan(F4, 200), None);
        assert_eq!(d.scan(F4, 300), Some(F4));
    }

    /// Every entry of the key table decodes to its own index (21 entries: idle, 18 keys, 2 chords);
    /// a word outside the table is None; codes 1..=20 name a menu key (not idle, not past the
    /// table).
    #[test]
    fn key_table_decodes_and_maps() {
        for (code, &(word, _)) in KEY_TABLE.iter().enumerate() {
            assert_eq!(decode(word), Some(code as u8));
            assert_eq!(menu_key(code as u8).is_some(), code != 0, "code {code}");
        }
        assert_eq!((decode(0x000), menu_key(21)), (None, None));
    }

    /// What every possible scan word means: its number (console `KEY?`) and the `Held` input of the
    /// key events. Only the idle word, the 18 keys and the 2 two-key chords are known.
    #[test]
    fn every_scan_word_gives_its_number_and_key() {
        use crate::keyrep::{ConsoleHold, Held};
        let mut hold = ConsoleHold::new();
        let mut known = 0;
        for word in 0..=u16::MAX {
            let (number, held_as) = match word {
                0x3FF => (Some(0), Held::Idle),
                0x37B => (Some(1), Held::Key(Key::F1)),
                0x3BB => (Some(2), Held::Key(Key::F2)),
                0x3DB => (Some(3), Held::Key(Key::F3)),
                0x3EB => (Some(4), Held::Key(Key::F4)),
                0x377 => (Some(5), Held::Key(Key::Mode)),
                0x3B7 => (Some(6), Held::Key(Key::Chan)),
                0x3D7 => (Some(7), Held::Key(Key::Hor)),
                0x3E7 => (Some(8), Held::Key(Key::Return)),
                0x2FF => (Some(9), Held::Key(Key::System)),
                0x1FF => (Some(10), Held::Key(Key::Save)),
                0x3BE => (Some(11), Held::Key(Key::Up)),
                0x3BD => (Some(12), Held::Key(Key::Down)),
                0x37E => (Some(13), Held::Key(Key::Left)),
                0x3DE => (Some(14), Held::Key(Key::Right)),
                0x3EE => (Some(15), Held::Key(Key::Measure)),
                0x3ED => (Some(16), Held::Key(Key::Auto)),
                0x37D => (Some(17), Held::Key(Key::Trigger)),
                0x3DD => (Some(18), Held::Key(Key::RunStop)),
                // Left & Right, Up & Down: the bitwise AND of the two single words
                0x35E => (Some(19), Held::Key(Key::LeftRight)),
                0x3BC => (Some(20), Held::Key(Key::UpDown)),
                _ => (None, Held::Unknown),
            };
            assert_eq!(decode(word), number, "word {word:#x}");
            assert_eq!(held(decode(word), &mut hold, 0), held_as, "word {word:#x}");
            known += u32::from(number.is_some());
        }
        assert_eq!(known, 21);
    }
}
