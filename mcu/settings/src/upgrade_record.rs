//! The upgrade record on the 2 KB status page of the internal flash: the arm / disarm state of the
//! on-next-boot update. Words 0 to 3 are never written again (the page keeps its CRC and gate
//! words; word 2 is the flag of a page written before the log). Words 4 to 511 are a log of pairs
//! {arm, disarm}: arm programs the arm word of the next free pair, disarm the disarm word of the
//! last pair, each once, so a change needs no erase. Only a full log is erased and rewritten (words
//! 0 to 3 kept). Pure part: the flash writers are fw/src/status_page.rs and the bootloader's
//! update.rs. RAM: the page copy of a rewrite lives in the first PAGE_BYTES of the USB mass-storage
//! block lent by `Disk::lend_keep` (no own static).

pub const PAGE_BYTES: usize = 2048;
pub const PAGE_WORDS: usize = PAGE_BYTES / 4;
const UPDATE_FLAG_WORD: usize = 2;
const FLAG_ARMED: u32 = 1;
const FLAG_IDLE: u32 = 0;
/// Erased page: the bootloader treats it as not armed (jump).
const FLAG_ERASED: u32 = 0xFFFF_FFFF;
/// First word of the log; the words before it are never written.
const LOG_FIRST: usize = 4;
/// Pairs the log holds.
pub const LOG_PAIRS: usize = (PAGE_WORDS - LOG_FIRST) / 2;
/// The arm word of a pair. A word cut during its program differs from it and from the erased value.
const ARM_MARK: u32 = 0xA5A5_A5A5;
/// The disarm word of a pair (same property).
const DISARM_MARK: u32 = 0x5A5A_5A5A;

/// Word `index` of a page copy (little endian, as the flash holds it).
pub fn word(page: &[u8], index: usize) -> u32 {
    let b = &page[index * 4..index * 4 + 4];
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

fn set_word(page: &mut [u8], index: usize, value: u32) {
    page[index * 4..index * 4 + 4].copy_from_slice(&value.to_le_bytes());
}

/// What the page tells the bootloader (classified in one place: `plan`, the boot decision and the menu's Upgrade box).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flag {
    /// The bootloader jumps to the app.
    Idle,
    /// The bootloader flashes the update file at the next boot.
    Armed,
    /// Empty log and word 2 is not 0, 1 or erased: unknown bootloader state (writes are refused).
    Unknown,
}

/// Word 2 alone, as a page without log decides.
fn word2_flag(word2: u32) -> Flag {
    match word2 {
        FLAG_IDLE | FLAG_ERASED => Flag::Idle,
        FLAG_ARMED => Flag::Armed,
        _ => Flag::Unknown,
    }
}

/// The log's end: the number of pairs up to and including the last pair with a word that is not erased, and the words
/// of that pair. The writers only append, so no used pair lies after an unused one.
fn log(word: &impl Fn(usize) -> u32) -> (usize, u32, u32) {
    let (mut used, mut last) = (0, (FLAG_ERASED, FLAG_ERASED));
    for pair in 0..LOG_PAIRS {
        let at = LOG_FIRST + 2 * pair;
        let words = (word(at), word(at + 1));
        if words != (FLAG_ERASED, FLAG_ERASED) {
            (used, last) = (pair + 1, words);
        }
    }
    (used, last.0, last.1)
}

/// The flag of a page, `word(i)` = word i of the flash. An empty log leaves word 2 to decide; otherwise the last used
/// pair does: armed = its arm word is the mark and its disarm word is erased. A word cut during its program is
/// neither: a torn arm word is not armed, a torn disarm word is disarmed.
pub fn state(word: impl Fn(usize) -> u32) -> Flag {
    match log(&word) {
        (0, ..) => word2_flag(word(UPDATE_FLAG_WORD)),
        (_, ARM_MARK, FLAG_ERASED) => Flag::Armed,
        _ => Flag::Idle,
    }
}

/// The value the console `FLAG` reply shows for the flag: word 2 itself on a page without log, else 1 / 0.
pub fn reported_word(word: impl Fn(usize) -> u32) -> u32 {
    match (log(&word).0, state(&word)) {
        (0, _) => word(UPDATE_FLAG_WORD),
        (_, Flag::Armed) => FLAG_ARMED,
        _ => FLAG_IDLE,
    }
}

/// The flag a write brings the page to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wanted {
    Armed,
    Idle,
}

/// Where `plan` takes the page image from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageSource {
    /// The flash is read.
    Flash,
    /// `page` still holds the image of a failed rewrite: it stays the source, the flash is not
    /// read.
    Kept,
}

/// True when the page now holds the wanted flag (the read-back after a write).
pub fn holds(wanted: Wanted, word: impl Fn(usize) -> u32) -> bool {
    state(word) == if wanted == Wanted::Armed { Flag::Armed } else { Flag::Idle }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plan {
    /// The flash already holds the wanted flag: nothing to write.
    Done,
    /// Program these words (word index, value), in this order; each is erased now. A cut after any of them leaves
    /// the old or the new flag.
    Append { writes: [(usize, u32); 2], count: usize },
    /// The log is full: `page` holds the new page image (words 0 to 3 kept, the rest erased); erase + program it.
    Rewrite,
}

impl Plan {
    /// The words an `Append` programs.
    pub fn writes(&self) -> &[(usize, u32)] {
        match self {
            Plan::Append { writes, count } => &writes[..*count],
            _ => &[],
        }
    }
}

/// What to write to bring the flag to `wanted`. `page` (>= PAGE_BYTES) is the scratch of a
/// `Rewrite`; `source` = `Kept` when `page` still holds the image of a failed rewrite (the flash
/// page may be erased or damaged). Err(word 2) = empty log and word 2 is not 0, 1 or erased:
/// unknown bootloader state, nothing to write.
pub fn plan(
    page: &mut [u8],
    source: PageSource,
    wanted: Wanted,
    word: impl Fn(usize) -> u32,
) -> Result<Plan, u32> {
    let page = &mut page[..PAGE_BYTES];
    let armed = wanted == Wanted::Armed;
    if source == PageSource::Flash {
        let (used, ..) = log(&word);
        match (state(&word), armed) {
            (Flag::Unknown, _) => return Err(word(UPDATE_FLAG_WORD)),
            (Flag::Armed, true) | (Flag::Idle, false) => return Ok(Plan::Done),
            _ => {}
        }
        let next = LOG_FIRST + 2 * used;
        let append = |writes: [(usize, u32); 2], count| Ok(Plan::Append { writes, count });
        match (armed, used) {
            (true, LOG_PAIRS) => {}
            (true, _) => return append([(next, ARM_MARK), (0, 0)], 1),
            // The flag is armed in word 2 of a page without log: the pair records both changes.
            (false, 0) => return append([(next, ARM_MARK), (next + 1, DISARM_MARK)], 2),
            (false, _) => return append([(next - 1, DISARM_MARK), (0, 0)], 1),
        }
        for index in 0..PAGE_WORDS {
            set_word(page, index, if index < LOG_FIRST { word(index) } else { FLAG_ERASED });
        }
    }
    set_word(page, UPDATE_FLAG_WORD, if armed { FLAG_ARMED } else { FLAG_IDLE });
    Ok(Plan::Rewrite)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The status page as the flash holds it: a word programs only when it is erased.
    #[derive(Clone)]
    struct Flash {
        words: [u32; PAGE_WORDS],
        erases: usize,
    }

    /// How an operation ends: whole, cut before it started, or cut with the word half programmed.
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Cut {
        None,
        Before(usize),
        Torn(usize),
    }

    impl Flash {
        /// Page of an older bootloader: words 0 to 3 filled, word 2 = `flag`, the rest erased.
        fn old(flag: u32) -> Flash {
            let mut words = [FLAG_ERASED; PAGE_WORDS];
            words[..4].copy_from_slice(&[0xC0DE_0000, FLAG_ERASED, flag, 0x80]);
            Flash { words, erases: 0 }
        }
        fn state(&self) -> Flag {
            state(|i| self.words[i])
        }
        fn head(&self) -> [u32; 4] {
            self.words[..4].try_into().unwrap()
        }
        /// One change as the writers do it; `cut` hits the n-th word program. Returns false when the power failed.
        fn apply(&mut self, armed: bool, cut: Cut) -> bool {
            let mut block = [0u8; PAGE_BYTES];
            let step =
                plan(&mut block, PageSource::Flash, wanted(armed), |i| self.words[i]).unwrap();
            match step {
                Plan::Done => true,
                Plan::Append { .. } => {
                    for (n, &(index, value)) in step.writes().iter().enumerate() {
                        match cut {
                            Cut::Before(at) if at == n => return false,
                            Cut::Torn(at) if at == n => {
                                // only some bits reached the cell: never the erased value, never the mark
                                self.words[index] = value | 0x0000_0F00;
                                return false;
                            }
                            _ => {}
                        }
                        assert_eq!(
                            self.words[index], FLAG_ERASED,
                            "program of a word that is not erased"
                        );
                        self.words[index] = value;
                    }
                    true
                }
                Plan::Rewrite => {
                    self.erases += 1;
                    for (index, slot) in self.words.iter_mut().enumerate() {
                        *slot = word(&block, index);
                    }
                    true
                }
            }
        }
    }

    /// Words 0, 1 and 3: the ones no change ever writes.
    fn fixed(flash: &Flash) -> [u32; 3] {
        [flash.words[0], flash.words[1], flash.words[3]]
    }

    fn wanted(armed: bool) -> Wanted {
        if armed { Wanted::Armed } else { Wanted::Idle }
    }

    fn want(armed: bool) -> Flag {
        if armed { Flag::Armed } else { Flag::Idle }
    }

    #[test]
    fn every_old_page_flag_is_classified_and_unknown_is_refused() {
        for (w2, flag) in
            [(0, Flag::Idle), (1, Flag::Armed), (FLAG_ERASED, Flag::Idle), (7, Flag::Unknown)]
        {
            let flash = Flash::old(w2);
            assert_eq!(flash.state(), flag, "word 2 = {w2:#x}");
            assert_eq!(reported_word(|i| flash.words[i]), w2);
        }
        let mut block = [0u8; PAGE_BYTES];
        for armed in [true, false] {
            assert_eq!(
                plan(&mut block, PageSource::Flash, wanted(armed), |i| Flash::old(7).words[i]),
                Err(7)
            );
        }
    }

    #[test]
    fn old_page_changes_append_and_keep_words_0_to_3() {
        for (w2, armed, writes) in [
            (0, true, 1),
            (FLAG_ERASED, true, 1),
            (1, true, 0),
            (0, false, 0),
            (FLAG_ERASED, false, 0),
            (1, false, 2),
        ] {
            let mut flash = Flash::old(w2);
            let head = flash.head();
            assert!(flash.apply(armed, Cut::None));
            assert_eq!(flash.state(), want(armed), "word 2 = {w2:#x} armed = {armed}");
            assert_eq!(flash.head(), head);
            assert_eq!(flash.erases, 0);
            assert_eq!(flash.words.iter().skip(4).filter(|&&w| w != FLAG_ERASED).count(), writes);
        }
    }

    #[test]
    fn a_log_change_overrides_word_2_and_reports_one_or_zero() {
        let mut flash = Flash::old(1);
        assert!(flash.apply(false, Cut::None)); // legacy armed -> pair {arm, disarm}
        assert_eq!(reported_word(|i| flash.words[i]), 0);
        assert!(flash.apply(true, Cut::None));
        assert_eq!(
            (flash.state(), reported_word(|i| flash.words[i]), flash.words[2]),
            (Flag::Armed, 1, 1)
        );
        assert!(flash.apply(false, Cut::None));
        assert_eq!(flash.state(), Flag::Idle);
    }

    #[test]
    fn a_cut_before_or_in_any_word_leaves_the_old_or_the_new_flag_and_the_retry_finishes() {
        for w2 in [0, 1, FLAG_ERASED] {
            for armed in [true, false] {
                for prior in 0..4 {
                    for cut in [Cut::Before(0), Cut::Before(1), Cut::Torn(0), Cut::Torn(1)] {
                        let mut flash = Flash::old(w2);
                        for n in 0..prior {
                            assert!(flash.apply(n % 2 == 0, Cut::None));
                        }
                        let (old, head) = (flash.state(), flash.head());
                        if flash.apply(armed, cut) {
                            continue; // the change has fewer words than the cut position
                        }
                        let state = flash.state();
                        assert!(
                            state == old || state == want(armed),
                            "{w2} {armed} {prior} {cut:?}: {state:?}"
                        );
                        // a torn arm word is not armed, a torn disarm word is disarmed
                        if matches!(cut, Cut::Torn(_)) {
                            assert_eq!(state, Flag::Idle);
                        }
                        assert_eq!(flash.head(), head, "{w2} {armed} {prior} {cut:?}");
                        assert!(flash.apply(armed, Cut::None));
                        assert_eq!(
                            flash.state(),
                            want(armed),
                            "retry {w2} {armed} {prior} {cut:?}"
                        );
                        assert_eq!((flash.head(), flash.erases), (head, 0));
                    }
                }
            }
        }
    }

    #[test]
    fn a_cut_between_arm_and_disarm_of_an_armed_old_page_stays_armed() {
        let mut flash = Flash::old(1);
        assert!(!flash.apply(false, Cut::Before(1)));
        assert_eq!(flash.state(), Flag::Armed);
        assert!(flash.apply(false, Cut::None));
        assert_eq!(flash.state(), Flag::Idle);
    }

    #[test]
    fn six_hundred_changes_in_a_row_erase_once_and_never_touch_words_0_1_3() {
        for start in [0, 1] {
            let mut flash = Flash::old(start);
            let fixed0 = fixed(&flash);
            let head = flash.head();
            let mut armed = start == 0;
            let mut full_log_erases = 0;
            for n in 0..600 {
                let before = flash.erases;
                assert!(flash.apply(armed, Cut::None));
                assert_eq!(flash.state(), want(armed), "change {n}");
                if flash.erases != before {
                    full_log_erases += 1;
                    assert_eq!(flash.words[2], 1, "the rewrite keeps the armed flag in word 2");
                    assert!(flash.words[4..].iter().all(|&w| w == FLAG_ERASED));
                    assert!(armed, "only an arm needs the rewrite");
                } else {
                    assert_eq!(fixed(&flash), fixed0, "change {n}");
                }
                armed = !armed;
            }
            assert_eq!(fixed(&flash), [head[0], head[1], head[3]]);
            assert_eq!(full_log_erases, 1);
        }
    }

    #[test]
    fn a_full_log_rewrites_words_0_to_3_and_nothing_else() {
        let mut flash = Flash::old(0);
        for _ in 0..LOG_PAIRS {
            assert!(flash.apply(true, Cut::None));
            assert!(flash.apply(false, Cut::None));
        }
        assert_eq!(flash.erases, 0);
        assert_eq!(flash.state(), Flag::Idle);
        assert!(flash.words[4..].iter().all(|&w| w != FLAG_ERASED));
        // disarm of a full log needs no erase; arm does and keeps 0, 1 and 3
        assert!(flash.apply(false, Cut::None));
        assert!(flash.apply(true, Cut::None));
        assert_eq!((flash.erases, flash.state()), (1, Flag::Armed));
        assert_eq!(
            (flash.words[0], flash.words[1], flash.words[3]),
            (0xC0DE_0000, FLAG_ERASED, 0x80)
        );
        // armed on the last pair: disarm fills its disarm word
        let mut flash = Flash::old(0);
        for _ in 0..LOG_PAIRS - 1 {
            flash.apply(true, Cut::None);
            flash.apply(false, Cut::None);
        }
        assert!(flash.apply(true, Cut::None));
        assert_eq!(flash.words[PAGE_WORDS - 1], FLAG_ERASED);
        assert!(flash.apply(false, Cut::None));
        assert_ne!(flash.words[PAGE_WORDS - 1], FLAG_ERASED);
        assert_eq!((flash.erases, flash.state()), (0, Flag::Idle));
    }

    #[test]
    fn a_failed_rewrite_is_retried_from_the_held_copy_without_reading_the_flash() {
        let mut block = [0u8; PAGE_BYTES];
        let mut flash = Flash::old(0);
        for _ in 0..LOG_PAIRS {
            flash.apply(true, Cut::None);
            flash.apply(false, Cut::None);
        }
        assert_eq!(
            plan(&mut block, PageSource::Flash, Wanted::Armed, |i| flash.words[i]),
            Ok(Plan::Rewrite)
        );
        let damaged = |_: usize| -> u32 { panic!("flash read while held") };
        assert_eq!(plan(&mut block, PageSource::Kept, Wanted::Armed, damaged), Ok(Plan::Rewrite));
        assert_eq!(
            (word(&block, 0), word(&block, 2), word(&block, 3), word(&block, 4)),
            (0xC0DE_0000, 1, 0x80, FLAG_ERASED)
        );
        assert_eq!(plan(&mut block, PageSource::Kept, Wanted::Idle, damaged), Ok(Plan::Rewrite));
        assert_eq!(word(&block, 2), 0);
    }

    #[test]
    fn a_pair_with_only_a_disarm_word_does_not_arm() {
        let mut flash = Flash::old(FLAG_ERASED);
        flash.words[5] = DISARM_MARK; // arm word erased, disarm word set
        assert_eq!(flash.state(), Flag::Idle);
        flash.words[4] = ARM_MARK;
        assert_eq!(flash.state(), Flag::Idle);
        // a pair after a gap still counts as the end of the log
        let mut flash = Flash::old(FLAG_ERASED);
        flash.words[4] = ARM_MARK;
        flash.words[5] = DISARM_MARK;
        flash.words[40] = ARM_MARK;
        assert_eq!(flash.state(), Flag::Armed);
    }

    #[test]
    fn plan_keeps_the_block_past_the_page() {
        let mut block = [0xA5u8; 4096];
        let flash = Flash::old(0);
        assert!(matches!(
            plan(&mut block, PageSource::Flash, Wanted::Armed, |i| flash.words[i]),
            Ok(Plan::Append { .. })
        ));
        assert!(block.iter().all(|&b| b == 0xA5), "an append touches no block byte");
        let mut full = Flash::old(0);
        full.words[4..].fill(DISARM_MARK);
        assert_eq!(
            plan(&mut block, PageSource::Flash, Wanted::Armed, |i| full.words[i]),
            Ok(Plan::Rewrite)
        );
        assert!(block[PAGE_BYTES..].iter().all(|&b| b == 0xA5));
    }
}
