//! What the menu shows but does not own: the instrument's side gives it as one `MenuInputs`
//! through `Menu::set_inputs`, the menu keeps it packed.
use super::*;
use scope_core::decode::table::Cursor;

/// Everything the menu shows that is not its own navigation state. A caller that knows one part
/// changes that part only: `menu.set_inputs(menu.inputs().with_upgrade(state))`. Stored as bytes
/// (alignment 1) to fit between the menu's small fields: the menu is copied into the drawn state.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct MenuInputs {
    pub(super) seg: SegState,
    /// Time since power-on, little-endian.
    on_ms: [u8; 8],
    pub(super) upgrade: UpgradeState,
    /// `Cursor::sel` of the decode event list, little-endian; the table shows its page.
    list_sel: [u8; 2],
}

impl MenuInputs {
    pub(super) const POWER_UP: MenuInputs = MenuInputs {
        seg: SegState::NONE,
        on_ms: [0; 8],
        upgrade: UpgradeState::Idle,
        list_sel: [0; 2],
    };

    /// The segmented record (counts are rounded down to powers of two, at most 16).
    #[must_use]
    #[inline]
    pub fn with_segments(mut self, shown: SegShown) -> Self {
        self.seg = SegState::pack(shown);
        self
    }

    /// Time since power-on, shown by the Turned-on item and the About page.
    #[must_use]
    #[inline]
    pub fn with_on_ms(mut self, ms: u64) -> Self {
        self.on_ms = ms.to_le_bytes();
        self
    }

    /// The update flag as last read or written.
    #[must_use]
    #[inline]
    pub fn with_upgrade(mut self, upgrade: UpgradeState) -> Self {
        self.upgrade = upgrade;
        self
    }

    /// The decode event list's selected entry.
    #[must_use]
    #[inline]
    pub fn with_list_cursor(mut self, cursor: Cursor) -> Self {
        self.list_sel = cursor.sel.to_le_bytes();
        self
    }

    fn on_ms(&self) -> u64 {
        u64::from_le_bytes(self.on_ms)
    }

    /// The Turned-on item's resolution.
    pub(super) fn on_min(&self) -> u64 {
        self.on_ms() / 60_000
    }
}

/// The recorder's core clock period in ns (8 ns timestamp resolution).
pub const SEG_CLOCK_NS: u64 = 8;

/// What the "Seg k/N" readout and the Segment item show (`Menu::segments`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SegShown {
    /// Effective segment count of the record in use (a power of two, 1 = segments inactive): the
    /// N of "Seg k/N" while filling.
    pub count: u8,
    /// The most segments the setup allows at the largest choice (`acq::seg_log2_of` with choice
    /// 16; a power of two, 1 = none, e.g. deep / roll): the "Segments" item shows its choice
    /// clamped to it and wraps at it.
    pub max: u8,
    pub held: bool,
    /// Finished segments (SEG_COUNT): the filling k is `finished + 1`, the held N.
    pub finished: u8,
    /// Held: the selected segment index (0-based, SEG_SEL; shown + 1).
    pub k: u8,
    /// Held: ts[k] in recorder clocks (`SEG_CLOCK_NS` each).
    pub ts_clocks: u64,
}

/// `SegShown` packed in 7 bytes: `bits` = a little-endian u16 with held (bit 15), log2(effective
/// count) (12..=14), log2(capacity) (9..=11), finished segments 0..=16 (4..=8) and the selected
/// index k 0..=15 (0..=3); `ts` = ts[k] in recorder clocks, 40 bits little-endian.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct SegState {
    bits: [u8; 2],
    ts: [u8; 5],
}

impl SegState {
    const HELD: u16 = 1 << 15;
    const COUNT_SHIFT: u32 = 12;
    const MAX_SHIFT: u32 = 9;
    const FINISHED_SHIFT: u32 = 4;
    const NONE: SegState = SegState { bits: [0; 2], ts: [0; 5] };

    /// Counts are rounded down to powers of two, at most 16; `k` is at most count - 1.
    fn pack(v: SegShown) -> Self {
        let log2 = |n: u8| (n.clamp(1, 16).ilog2() as u8) & 7;
        let (max, count) = (log2(v.max), log2(v.count).min(log2(v.max)));
        let (finished, k) = (v.finished.min(1 << count), v.k.min((1 << count) - 1));
        let word = if v.held { Self::HELD } else { 0 }
            | u16::from(count) << Self::COUNT_SHIFT
            | u16::from(max) << Self::MAX_SHIFT
            | u16::from(finished) << Self::FINISHED_SHIFT
            | u16::from(k);
        let ts = (v.ts_clocks & 0xFF_FFFF_FFFF).to_le_bytes();
        SegState { bits: word.to_le_bytes(), ts: [ts[0], ts[1], ts[2], ts[3], ts[4]] }
    }

    fn unpack(&self) -> SegShown {
        let mut ts = [0u8; 8];
        ts[..5].copy_from_slice(&self.ts);
        SegShown {
            count: 1 << (self.word() >> Self::COUNT_SHIFT & 7),
            max: 1 << self.max_log2(),
            held: self.held(),
            finished: self.finished(),
            k: (self.word() & 0xF) as u8,
            ts_clocks: u64::from_le_bytes(ts),
        }
    }

    fn word(&self) -> u16 {
        u16::from_le_bytes(self.bits)
    }

    pub(super) fn held(&self) -> bool {
        self.word() & Self::HELD != 0
    }

    /// log2 of the capacity (`SegShown::max`).
    pub(super) fn max_log2(&self) -> u8 {
        (self.word() >> Self::MAX_SHIFT & 7) as u8
    }

    pub(super) fn finished(&self) -> u8 {
        (self.word() >> Self::FINISHED_SHIFT & 0x1F) as u8
    }
}

impl Menu {
    #[inline]
    pub fn inputs(&self) -> MenuInputs {
        self.inputs
    }

    /// The one way in for what the menu shows but does not own. The redraw follows from the
    /// comparison with the drawn state (`Menu::drawn_change`, ui::screen::dirty).
    #[inline]
    pub fn set_inputs(&mut self, new: MenuInputs) {
        self.inputs = new;
    }

    pub fn segments(&self) -> SegShown {
        self.inputs.seg.unpack()
    }

    pub fn on_ms(&self) -> u64 {
        self.inputs.on_ms()
    }

    pub fn upgrade(&self) -> UpgradeState {
        self.inputs.upgrade
    }

    pub fn list_cursor(&self) -> Cursor {
        Cursor { sel: u16::from_le_bytes(self.inputs.list_sel) }
    }
}

#[cfg(test)]
impl Menu {
    /// `set_inputs`; true = something shown differs: the segments, the list cursor, the uptime's
    /// minute, or the update flag while the Upgrade item is on the open page.
    pub(crate) fn set_inputs_changed(&mut self, new: MenuInputs) -> bool {
        let old = self.inputs;
        self.set_inputs(new);
        new.seg != old.seg
            || new.list_sel != old.list_sel
            || new.on_min() != old.on_min()
            || new.upgrade != old.upgrade
                && self.page_shows(|i| matches!(i, Item::Action { act: Act::Upgrade, .. }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Changing one input keeps the others, each at its largest value.
    #[test]
    fn inputs_round_trip_and_change_one_by_one() {
        let shown = |m: &Menu| (m.segments(), m.on_ms(), m.upgrade(), m.list_cursor().sel);
        let mut menu = Menu::new();
        let none = SegShown { count: 1, max: 1, held: false, finished: 0, k: 0, ts_clocks: 0 };
        assert_eq!(shown(&menu), (none, 0, UpgradeState::Idle, 0));
        let ts_clocks = 0xFF_FFFF_FFFF;
        let full = SegShown { count: 16, max: 16, held: true, finished: 16, k: 15, ts_clocks };
        menu.set_inputs(menu.inputs().with_segments(full));
        assert_eq!(shown(&menu), (full, 0, UpgradeState::Idle, 0));
        menu.set_inputs(menu.inputs().with_on_ms(u64::MAX));
        assert_eq!(shown(&menu), (full, u64::MAX, UpgradeState::Idle, 0));
        menu.set_inputs(menu.inputs().with_upgrade(UpgradeState::Error));
        assert_eq!(shown(&menu), (full, u64::MAX, UpgradeState::Error, 0));
        menu.set_inputs(menu.inputs().with_list_cursor(Cursor { sel: u16::MAX }));
        assert_eq!(shown(&menu), (full, u64::MAX, UpgradeState::Error, u16::MAX));
        assert!(!menu.set_inputs_changed(menu.inputs()), "the same inputs are no change");
    }
}
