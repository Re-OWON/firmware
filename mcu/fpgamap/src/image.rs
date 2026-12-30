//! The FPGA image: which one is loaded (`Loaded`, `ImageState`), the rows it has (`has_row`), the
//! layout of the configuration flash (SPI1), which the app only reads, and the reload trigger
//! (`reload`). One FPGA image and one app are always shipped together. Slot A (offset 0) is
//! configured by power-on, or by the app at its start (`start_image`); slot B (SLOT_B..SLOT_B_END)
//! holds the restore image, loaded through the jump record when slot A is broken, or by console
//! `RELOAD B`. The reload sequence, the record and the SPI1 layout are described in README.md.

use crate::Bus;

pub use crate::regs::{BLOCK, PAGE, SLOT_A_END, SPI1_SIZE};
/// First byte of slot B (the restore image) = the offset
/// the image's slot B key reloads (regmap_v3.RELOAD_SLOTS, generated as regs::RELOAD_SLOT_B).
pub const SLOT_B: u32 = crate::regs::RELOAD_SLOT_B;
/// End of slot B (exclusive) = the chip end.
pub const SLOT_B_END: u32 = SPI1_SIZE;
/// Longest wait, in ms, for reg 0x49 to leave 1 after the reload trigger.
pub const LEAVE_MS: u32 = 200;
/// Longest wait of a whole reload, in ms, until the image answers again.
pub const RETURN_MS: u32 = 4000;
/// Consecutive ready reads before the image counts as up.
pub const STABLE: u32 = 20;

/// The slot a reload asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// Offset 0, the power-on image (console `RELOAD`).
    A,
    /// SLOT_B (console `RELOAD B`).
    B,
}

impl Target {
    pub const fn key(self) -> u16 {
        match self {
            Target::A => crate::regs::RELOAD_KEY,
            Target::B => crate::regs::RELOAD_KEY_B,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Target::A => "A",
            Target::B => "B",
        }
    }

    /// First byte of the slot in the configuration flash.
    const fn offset(self) -> u32 {
        match self {
            Target::A => 0,
            Target::B => SLOT_B,
        }
    }
}

/// A slot that `reload` may load. Only `check` makes one: a reload of a slot without a whole
/// bitstream leaves the FPGA without the asked image, or without any until a power-on.
#[derive(Debug)]
pub struct Loadable(Target);

/// Why a slot is not `Loadable`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotLoadable {
    /// No bitstream in the slot.
    Empty,
    /// The write of the slot did not end (`is_held_span_erased`).
    Incomplete,
}

impl Loadable {
    /// The slot of `target`, or why it cannot be loaded; nothing is written. `read` reads the
    /// configuration flash. While no image answers (0x49 != 1) the FPGA may drive the bus of that
    /// flash: the slot is not read then and counts as loadable.
    pub fn check<B: Bus>(
        bus: &mut B,
        target: Target,
        read: impl Fn(u32, &mut [u8]),
    ) -> Result<Self, NotLoadable> {
        if read_ready(bus) {
            let mut head = [0; HEADER_BYTES];
            read(target.offset(), &mut head);
            if !is_bitstream(&head) {
                return Err(NotLoadable::Empty);
            }
            if is_held_span_erased(target.offset(), read) {
                return Err(NotLoadable::Incomplete);
            }
        }
        Ok(Loadable(target))
    }

    pub const fn target(&self) -> Target {
        self.0
    }
}

/// Result of `reload`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reloaded {
    /// 0x49 never left 1 within LEAVE_MS: the loaded image ignored the key, nothing reloaded.
    NoTrigger,
    /// 0x49 left 1 but was not 1 for STABLE consecutive reads within RETURN_MS: no image answers
    /// (power cycle).
    Dead,
    /// An image answers again (read it with `Loaded::read`).
    Loaded,
}

/// The reload sequence on `bus` (key, key, 0); `wait_ms` waits 1 ms (and kicks the watchdog).
/// Bounded: at most RETURN_MS calls of `wait_ms` in all, so it never hangs. The caller floats
/// PB12-15 first (the FPGA multiboot notes).
pub fn reload<B: Bus>(bus: &mut B, slot: Loadable, wait_ms: &mut dyn FnMut()) -> Reloaded {
    let key = slot.target().key();
    // The first key selects the slot (the trigger fires only for the key of the slot already
    // selected), the second fires; an image whose trigger fires on a single write fires on the
    // first and ignores the second.
    bus.write_reload(key);
    bus.write_reload(key);
    wait_ms();
    bus.write_reload(0);
    let mut ms = 1;
    let mut left = false;
    while ms < LEAVE_MS {
        wait_ms();
        ms += 1;
        if !read_ready(bus) {
            left = true;
            break;
        }
    }
    if !left {
        return Reloaded::NoTrigger;
    }
    let mut ready = 0;
    while ms < RETURN_MS {
        wait_ms();
        ms += 1;
        ready = if read_ready(bus) { ready + 1 } else { 0 };
        if ready == STABLE {
            return Reloaded::Loaded;
        }
    }
    Reloaded::Dead
}

/// The word of the ready row 0x49; the SPI1 bus gate shows it in its refusal.
pub fn ready_word<B: Bus>(bus: &mut B) -> u16 {
    bus.read_row(crate::regs::FPGA_READY)
}

/// The image is up (0x49 = 1): the boot wait and `reload`.
pub fn read_ready<B: Bus>(bus: &mut B) -> bool {
    ready_word(bus) == 1
}

/// The one image state of the app. Only `Match` runs scope functions; `Mismatch` and `Missing` show
/// "FPGA image mismatch" / "FPGA image missing", refuse scope functions and keep the console and
/// mass storage alive: the console starts the RAM loader, which writes an image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageState {
    Match,
    /// An image answers (0x49 = 1) but its (id, map_rev), kind or board code is not this app's.
    Mismatch,
    /// No image answers (0x49 != 1).
    Missing,
}

impl ImageState {
    pub const fn name(self) -> &'static str {
        match self {
            ImageState::Match => "match",
            ImageState::Mismatch => "mismatch",
            ImageState::Missing => "missing",
        }
    }
}

/// The (id, map_rev) this app was built for (generated from fpga/scope/regmap_v3): scope features
/// (acquisition, generator) run only on the image whose register map this fw was built from,
/// interface v3 image ID (0xBE) AND the map revision (0x04) of the generated table (`regs`), or an
/// older revision down to `OLDEST_MAP_REV`; a later one is refused, its rows may have moved.
pub const EXPECTED: ImageId =
    ImageId { id: crate::regs::IMAGE_ID_V3, map_rev: crate::regs::MAP_REV_V3 };

/// The oldest map revision this app runs on: the revisions from here to `EXPECTED` only add rows
/// and bits. An older image ignores a bit it does not have.
const OLDEST_MAP_REV: u16 = 0x0401;
const _: () = assert!(
    OLDEST_MAP_REV <= EXPECTED.map_rev && OLDEST_MAP_REV >> 8 == EXPECTED.map_rev >> 8,
    "another major revision moves rows"
);

/// This app runs on an image of `id` and `map_rev`.
const fn runs_on(id: u16, map_rev: u16) -> bool {
    id == EXPECTED.id && OLDEST_MAP_REV <= map_rev && map_rev <= EXPECTED.map_rev
}

/// The word of the row image_kind (0x05) names a kind of `regs::image_kind` (0, what an absent row
/// reads, is none) and the board this app is built for: an image of another board drives other
/// pins.
const fn runs_on_word(kind_word: u16) -> bool {
    use crate::regs::image_kind::{BOARD_CODE, is_known, unpack};
    let (board, kind) = unpack(kind_word);
    board == BOARD_CODE && is_known(kind)
}

/// An image as the texts show it: the interface ID (0xBE) and the map revision (0x04).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImageId {
    pub id: u16,
    pub map_rev: u16,
}

/// What the loaded image reports, the one reader and judge of the image identity: 0x49 ready, 0xBE
/// id, map_rev 0x04 and build 0x06 (both read only on the v3 image ID), the image kind 0x05 (read
/// only on this app's id and map_rev). Read by `Loaded::read` at boot / RELOAD (fw pass/image.rs
/// load_image, kept for the panel), on About and FPGA?, and as the BUNDLE gate of every scope write
/// (`is_match`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Loaded {
    ready_word: u16,
    id: u16,
    v3: Option<(u16, u16)>,
    kind: Option<u16>,
    state: ImageState,
}

/// The loaded image is the one of this fw's register map (`Loaded::is_match`), for register writes
/// outside the acquisition.
#[inline(always)] // tiny per-pass helper, kept inside its hot caller at opt-level z (hot calls)
pub fn scope_image<B: Bus>(bus: &mut B) -> bool {
    Loaded::read(bus).is_match()
}

impl Loaded {
    /// Before the first read (boot): no image answers (`Missing`), no kind.
    pub const NONE: Loaded = Loaded::judge(0, 0, None, None);

    /// Read 0x49, 0xBE, then 0x04 and 0x06 on the v3 image ID, then 0x05 when the image is ready
    /// and of this map.
    pub fn read<B: Bus>(bus: &mut B) -> Loaded {
        use crate::regs::{BUILD, IMAGE_ID, IMAGE_ID_V3, IMAGE_KIND, MAP_REV};
        let ready_word = ready_word(bus);
        let id = bus.read_row(IMAGE_ID);
        let v3 = (id == IMAGE_ID_V3).then(|| (bus.read_row(MAP_REV), bus.read_row(BUILD)));
        let ours = ready_word == 1 && v3.is_some_and(|(map_rev, _)| runs_on(id, map_rev));
        Loaded::judge(ready_word, id, v3, ours.then(|| bus.read_row(IMAGE_KIND)))
    }

    /// The rows as read and the state they mean: Match only on 0x49 = 1 and an (id, map_rev) this
    /// app runs on (`runs_on`) with a known image kind and this app's board code (`runs_on_word`);
    /// any other ready image = Mismatch; 0x49 != 1 = Missing whatever 0xBE reads. `v3` = (map_rev,
    /// build), `kind` = the word of row 0x05: None = not read.
    pub const fn judge(
        ready_word: u16,
        id: u16,
        v3: Option<(u16, u16)>,
        kind: Option<u16>,
    ) -> Loaded {
        let state = match (v3, kind) {
            _ if ready_word != 1 => ImageState::Missing,
            (Some((map_rev, _)), Some(word)) if runs_on_word(word) && runs_on(id, map_rev) => {
                ImageState::Match
            }
            _ => ImageState::Mismatch,
        };
        Loaded { ready_word, id, v3, kind, state }
    }

    /// The level qualifier of the edge trigger (0x3F bits 4 and 5) is in this image; None = the
    /// image is not one this app runs on.
    pub fn has_level_qualifier(&self) -> Option<bool> {
        self.is_from(0x0402)
    }

    /// The row `display_word` (0xFC) is in this image and this app runs on it.
    pub fn has_display_word(&self) -> bool {
        self.is_from(0x0403) == Some(true)
    }

    /// The rows `extremes_ch1` and `extremes_ch2` (0xFA, 0xFB) are in this image and this app runs
    /// on it.
    pub fn has_extremes(&self) -> bool {
        self.is_from(0x0404) == Some(true)
    }

    /// The image counts the pairs its frequency counters latch (LATCHES_CH1 / LATCHES_CH2).
    pub fn has_latches(&self) -> bool {
        self.is_from(0x0405) == Some(true)
    }

    /// The image has the map revision `since` or a later one; None = the image is not one this app
    /// runs on.
    fn is_from(&self, since: u16) -> Option<bool> {
        let (map_rev, _) = self.v3.filter(|_| self.state == ImageState::Match)?;
        Some(map_rev >= since)
    }

    /// The image has the reload trigger (0xBE): every image with the v3 image ID, whatever its map
    /// revision. On another ID the row may mean something else.
    pub const fn has_trigger(&self) -> bool {
        self.id == EXPECTED.id
    }

    /// 0x49 as read (the texts show it).
    pub const fn ready_word(&self) -> u16 {
        self.ready_word
    }

    pub const fn id(&self) -> u16 {
        self.id
    }

    /// (map_rev 0x04, build word 0x06 = first 4 hex digits of the image commit); None on a foreign
    /// image ID, where both stay unread (0x04 has another meaning there).
    pub const fn v3(&self) -> Option<(u16, u16)> {
        self.v3
    }

    /// (id, map_rev) as the texts show it: map_rev 0 on a foreign image ID.
    pub const fn id_rev(&self) -> ImageId {
        match self.v3 {
            Some((map_rev, _)) => ImageId { id: self.id, map_rev },
            None => ImageId { id: self.id, map_rev: 0 },
        }
    }

    /// The word of row 0x05 as read (`regs::image_kind`: board code and kind), known or not; None =
    /// not this fw's image (0x05 has another meaning there).
    pub const fn kind(&self) -> Option<u16> {
        self.kind
    }

    pub const fn state(&self) -> ImageState {
        self.state
    }

    /// The build word (0x06) of the restore image; None = another image, or none answers. That
    /// image has this app's image ID and the reload trigger, and map revision major 0: no row of
    /// `regs` but the ones that identify it. Its state is `Mismatch` like every image this app does
    /// not run on.
    pub const fn restore_build(&self) -> Option<u16> {
        match (self.state, self.v3) {
            (ImageState::Mismatch, Some((map_rev, build)))
                if self.id == EXPECTED.id && map_rev >> 8 == crate::regs::RESTORE_MAP_REV >> 8 =>
            {
                Some(build)
            }
            _ => None,
        }
    }

    /// The word for the loaded image in the replies: `restore` for the restore image, else the name
    /// of its state.
    pub const fn name(&self) -> &'static str {
        if self.restore_build().is_some() { "restore" } else { self.state.name() }
    }

    /// The BUNDLE gate: the image of this fw's register map answers.
    pub const fn is_match(&self) -> bool {
        matches!(self.state, ImageState::Match)
    }
}

/// The rows written whatever image answers: the overlay, its palette and the backlight (the image
/// message is drawn with them) and the reload trigger (0xBE, the way to another image). Every other
/// row has its meaning only on the image of this register map.
pub const fn written_on_any_image(reg: u8) -> bool {
    use crate::regs::addr;
    matches!(
        reg,
        addr::OVERLAY_DATA | addr::OVERLAY_PTR | addr::PALETTE_0
            ..=addr::PALETTE_13 | addr::BACKLIGHT | addr::IMAGE_ID
    )
}

/// The register bus with the write gate of the loaded image, the one place that decides which
/// writes reach the FPGA: until `load` has read this fw's image (`Loaded::is_match`) only the rows
/// of `written_on_any_image` are written, every other write is dropped. A job that was running
/// before a reload to another image therefore writes nothing there. Reads always pass.
pub struct Gated<B> {
    bus: B,
    /// The image of this register map was loaded at the last `load`.
    matching: bool,
}

impl<B: Bus> Gated<B> {
    /// Closed until the first `load`.
    pub const fn new(bus: B) -> Self {
        Gated { bus, matching: false }
    }

    /// Read the image that answers now (after boot and every reload) and set the gate for it.
    pub fn load(&mut self) -> Loaded {
        let loaded = Loaded::read(&mut self.bus);
        self.matching = loaded.is_match();
        loaded
    }

    /// The bus without the gate: the console diagnosis commands only.
    pub fn ungated(&mut self) -> &mut B {
        &mut self.bus
    }

    /// Out of line: the settings writes are many call sites and none is time critical.
    #[inline(never)]
    fn write_matching(&mut self, reg: u8, value: u16) {
        if self.matching {
            self.bus.write_raw(reg, value);
        }
    }
}

impl<B: Bus> Bus for Gated<B> {
    // inline: a constant row decides at compile time, so the overlay words are written without a
    // check
    #[inline(always)]
    fn write_raw(&mut self, reg: u8, value: u16) {
        if written_on_any_image(reg) {
            self.bus.write_raw(reg, value);
        } else {
            self.write_matching(reg, value);
        }
    }

    // the gate once per block: 900 span words per trace frame (a gated `push` costs ~5 times the
    // bus write)
    #[inline(always)]
    fn push_all(&mut self, row: crate::regs::Stream, words: impl Iterator<Item = u16>) {
        if written_on_any_image(row.addr()) || self.matching {
            self.bus.push_all(row, words);
        }
    }

    #[inline(always)]
    fn read_raw(&mut self, reg: u8) -> u16 {
        self.bus.read_raw(reg)
    }
}

/// The row `reg` exists on an image of kind `kind`: a unit test row only in the images it names
/// (regs::test_rows::ROWS), every other row in every image. An absent row reads 0 and ignores
/// writes.
pub fn has_row(kind: u16, reg: u8) -> bool {
    crate::regs::test_rows::ROWS
        .iter()
        .find(|r| r.0 == reg)
        .is_none_or(|r| r.1.checked_shr(kind.into()).unwrap_or(0) & 1 != 0)
}

/// The bytes `is_bitstream` and `is_own_image` judge.
pub const HEADER_BYTES: usize = 0x40;

/// `head` starts a bitstream, of this project or not: the preamble.
fn is_bitstream(head: &[u8; HEADER_BYTES]) -> bool {
    head[0x20..0x24] == [0xCC, 0x55, 0xAA, 0x33]
}

/// `head` starts a bitstream with a multiboot trigger: the preamble, then bit 0 of the
/// configuration word 0xC3. The images of this project have the trigger, the factory image has
/// none.
pub fn is_own_image(head: &[u8; HEADER_BYTES]) -> bool {
    is_bitstream(head) && head[0x38..0x3C] == [0xC3, 0, 0, 6] && head[0x3F] & 1 != 0
}

/// First byte, in a slot, of the span the RAM loader writes last; `HELD_AT` and `HELD_LEN` are the
/// loader's constants of the same names.
pub const HELD_AT: u32 = 0x180;
/// Length of that span in bytes.
pub const HELD_LEN: usize = 0x80;

/// The span written last is still erased: the slot starting at `slot` holds a header, but its write
/// did not end. The span of a whole image is never all 0xFF.
pub(crate) fn is_held_span_erased(slot: u32, read: impl Fn(u32, &mut [u8])) -> bool {
    let mut span = [0; HELD_LEN];
    read(slot + HELD_AT, &mut span);
    span == [0xFF; HELD_LEN]
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;

    #[test]
    fn the_multiboot_bit_tells_an_own_image_from_the_factory_image() {
        // the configuration words of the two images differ in the settings and in the trigger bit
        let head = |settings: [u8; 4]| {
            let mut head = [0xFF; HEADER_BYTES];
            head[0x20..0x24].copy_from_slice(&[0xCC, 0x55, 0xAA, 0x33]);
            head[0x38..0x3C].copy_from_slice(&[0xC3, 0, 0, 6]);
            head[0x3C..].copy_from_slice(&settings);
            head
        };
        let own = head([0xD2, 0xB0, 0x4B, 0xB1]);
        assert!(is_own_image(&own));
        assert!(!is_own_image(&head([0xD4, 0xB0, 0x4B, 0xB0])), "factory");
        assert!(!is_own_image(&[0xFF; HEADER_BYTES]) && !is_own_image(&[0; HEADER_BYTES]));
        for at in (0x20..0x24).chain(0x38..0x3C) {
            let mut bad = own;
            bad[at] ^= 0x10;
            assert!(!is_own_image(&bad), "byte {at:#x}");
        }
    }
    use fpga_model::{Answers, Behaviour, Otherwise, RegFile, Written};
    use std::vec::Vec;

    /// A simulated image for `reload` (a register-model behaviour): FPGA_READY (0x49) = `ready(ms
    /// since the trigger release)`, the release = the 0 written to the reload row 0xBE; the clock =
    /// the waits so far. `slot_b` and `fired` model the reload trigger of the image (multiboot
    /// MultibootTrigger: a key of the other slot selects that slot, the key of the selected slot
    /// fires, any other value releases); `fired` lists the slot of every reload the trigger
    /// started.
    struct Sim<'a, F: Fn(u32) -> u16> {
        ready: F,
        clock: &'a core::cell::Cell<u32>,
        released: Option<u32>,
        slot_b: bool,
        low: bool,
        fired: Vec<bool>,
    }

    impl<F: Fn(u32) -> u16> Behaviour for Sim<'_, F> {
        fn write(&mut self, reg: u8, value: u16, _: &Written) {
            if reg == crate::regs::addr::IMAGE_ID {
                let key_b = value == crate::regs::RELOAD_KEY_B;
                let key = key_b || value == crate::regs::RELOAD_KEY;
                let fire = key && key_b == self.slot_b;
                if key {
                    self.slot_b = key_b;
                }
                if fire && !self.low {
                    self.fired.push(self.slot_b);
                }
                self.low = fire;
                if value == 0 {
                    self.released = Some(self.clock.get());
                }
            }
        }
        fn read(&mut self, reg: u8, _: &Written) -> Option<u16> {
            assert_eq!(reg, crate::regs::addr::FPGA_READY);
            Some((self.ready)(self.clock.get() - self.released.unwrap()))
        }
    }

    /// (outcome, ms waited in all, 0xBE writes).
    fn run(target: Target, ready: impl Fn(u32) -> u16) -> (Reloaded, u32, Vec<(u8, u16)>) {
        let (r, ms, w, _) = run_from(target, false, ready);
        (r, ms, w)
    }

    /// `run` with the trigger of the image selecting slot B (`slot_b`) or A before the sequence;
    /// also returns the slots of the reloads the trigger started.
    fn run_from(
        target: Target,
        slot_b: bool,
        ready: impl Fn(u32) -> u16,
    ) -> (Reloaded, u32, Vec<(u8, u16)>, Vec<bool>) {
        let clock = core::cell::Cell::new(0u32);
        let mut s = RegFile::with(Sim {
            ready,
            clock: &clock,
            released: None,
            slot_b,
            low: false,
            fired: Vec::new(),
        });
        let r = reload(&mut s, Loadable(target), &mut || clock.set(clock.get() + 1));
        let fired = s.rows.fired.clone();
        (r, clock.get(), s.writes(), fired)
    }

    /// The trigger of the image starts exactly one reload, of the asked slot, whichever slot it had
    /// selected before (slot A selected: power-up or after a reload of A; slot B selected: after a
    /// reload of B).
    #[test]
    fn reload_fires_the_asked_slot_from_either_selected_slot() {
        for (target, want_b) in [(Target::A, false), (Target::B, true)] {
            for selected_b in [false, true] {
                let (r, _, w, fired) =
                    run_from(target, selected_b, |t| if (5..300).contains(&t) { 0 } else { 1 });
                assert_eq!(r, Reloaded::Loaded);
                assert_eq!(w, [(0xBE, target.key()), (0xBE, target.key()), (0xBE, 0)]);
                assert_eq!(
                    fired,
                    [want_b],
                    "target {} with slot_b {} selected",
                    target.name(),
                    selected_b
                );
            }
        }
    }

    /// BUNDLE the reload writes the key twice then 0 to 0xBE; Loaded after STABLE ready reads; an
    /// image that ignores the key = NoTrigger after LEAVE_MS; an image that never returns = Dead;
    /// every outcome within RETURN_MS (never hangs).
    #[test]
    fn reload_outcomes_bounded_by_return_ms() {
        let (r, ms, w) = run(Target::A, |t| if (5..300).contains(&t) { 0 } else { 1 });
        assert_eq!(r, Reloaded::Loaded);
        assert_eq!(w, [(0xBE, 0xD007), (0xBE, 0xD007), (0xBE, 0)]);
        assert_eq!(
            ms,
            1 + 299 + STABLE,
            "1 ms pulse, ready again 300 ms after the release, STABLE reads"
        );
        let (r, ms, w) = run(Target::B, |_| 1);
        assert_eq!((r, ms), (Reloaded::NoTrigger, LEAVE_MS));
        assert_eq!(w, [(0xBE, 0xD00B), (0xBE, 0xD00B), (0xBE, 0)]);
        let (r, ms, _) = run(Target::A, |t| if t < 3 { 1 } else { 0 });
        assert_eq!((r, ms), (Reloaded::Dead, RETURN_MS));
        let (r, ms, _) = run(Target::A, |t| if t < 3 { 1 } else { 0xFFFF });
        assert_eq!((r, ms), (Reloaded::Dead, RETURN_MS), "bus idle word = not ready");
        // flickering ready (never STABLE in a row) = Dead, still bounded
        let (r, ms, _) = run(Target::A, |t| if t < 3 { 1 } else { u16::from(t % 10 != 0) });
        assert_eq!((r, ms), (Reloaded::Dead, RETURN_MS));
        // a late return just inside the bound loads
        let (r, ms, _) =
            run(Target::A, |t| if (3..RETURN_MS - STABLE).contains(&t) { 0 } else { 1 });
        assert_eq!((r, ms), (Reloaded::Loaded, RETURN_MS));
    }

    /// Only the slot asked for counts, and it is read only while an image answers: an FPGA that
    /// configures itself drives the bus of the flash.
    #[test]
    fn an_empty_or_half_written_slot_is_not_loadable_and_a_silent_fpga_is_not_disturbed() {
        let ready = |value| RegFile::with(Answers::new(&[(crate::regs::addr::FPGA_READY, value)]));
        for (target, offset) in [(Target::A, 0), (Target::B, SLOT_B)] {
            // the asked slot with the first `written` bytes of an image; the other slot is whole
            let with = |written: u32| {
                move |at: u32, buf: &mut [u8]| {
                    let slot = if at < SLOT_B { 0 } else { SLOT_B };
                    for (at, byte) in (at - slot..).zip(buf) {
                        *byte = match at {
                            _ if slot == offset && at >= written => 0xFF,
                            0x20..0x24 => [0xCC, 0x55, 0xAA, 0x33][at as usize - 0x20],
                            _ => 0,
                        };
                    }
                }
            };
            let mut bus = ready(1);
            let mut check = |written| Loadable::check(&mut bus, target, with(written));
            assert_eq!(check(0).unwrap_err(), NotLoadable::Empty);
            assert_eq!(check(HELD_AT).unwrap_err(), NotLoadable::Incomplete);
            assert_eq!(check(HELD_AT + 1).unwrap().target(), target);
            assert_eq!(bus.writes(), []);
            let silent = Loadable::check(&mut ready(0), target, |_, _| panic!("flash read"));
            assert!(silent.is_ok());
        }
    }

    /// The keys follow the FPGA table: regmap_v3.RELOAD_KEY / RELOAD_KEY_B / RELOAD_SLOTS
    /// (multiboot MultibootTrigger builds the trigger from them, regs::RELOAD_KEY / RELOAD_KEY_B /
    /// RELOAD_SLOT_B are generated from them); the slot B key differs from the slot A key in both
    /// bit orders (no false slot A trigger), and from 0 (the release value); slot B's reload offset
    /// is the program / erase guard's slot B.
    #[test]
    fn reload_keys_follow_fpga_table() {
        use crate::regs::{RELOAD_KEY, RELOAD_KEY_B};
        assert_eq!((RELOAD_KEY, RELOAD_KEY_B, SLOT_B), (0xD007, 0xD00B, 0x10_0000));
        let pads = |v: u16| (v & !0x6000) | (v >> 1 & 0x2000) | (v << 1 & 0x4000);
        assert_eq!(pads(RELOAD_KEY), 0xB007);
        assert_eq!(pads(RELOAD_KEY_B), 0xB00B);
        assert!(
            RELOAD_KEY_B != RELOAD_KEY
                && pads(RELOAD_KEY_B) != pads(RELOAD_KEY)
                && RELOAD_KEY_B != 0
        );
        assert_eq!((Target::A.key(), Target::B.key()), (RELOAD_KEY, RELOAD_KEY_B));
    }

    /// BUNDLE (proof of the image-mismatch screen path): `Loaded::state` is Match only on 0x49 = 1
    /// and an (id, map_rev) this app runs on; a ready foreign image = Mismatch; 0x49 != 1 = Missing
    /// whatever 0xBE reads.
    #[test]
    fn loaded_state_match_mismatch_missing() {
        use crate::regs::{IMAGE_ID_V3, MAP_REV_V3};
        let l = |ready, id, map_rev| {
            Loaded::judge(
                ready,
                id,
                Some((map_rev, 0)),
                Some(crate::regs::image_kind::PRODUCT_WORD),
            )
        };
        assert_eq!(EXPECTED, ImageId { id: IMAGE_ID_V3, map_rev: MAP_REV_V3 });
        assert_eq!(l(1, IMAGE_ID_V3, MAP_REV_V3).state(), ImageState::Match);
        assert!(l(1, IMAGE_ID_V3, MAP_REV_V3).is_match());
        assert_eq!(l(1, IMAGE_ID_V3, OLDEST_MAP_REV).state(), ImageState::Match, "oldest map_rev");
        assert_eq!(
            l(1, IMAGE_ID_V3, OLDEST_MAP_REV - 1).state(),
            ImageState::Mismatch,
            "older map_rev"
        );
        assert_eq!(
            l(1, IMAGE_ID_V3, MAP_REV_V3 + 1).state(),
            ImageState::Mismatch,
            "newer map_rev"
        );
        assert_eq!(l(1, 0x5307, 0).state(), ImageState::Mismatch, "original golden");
        assert_eq!(l(1, 0x53C2, 0).state(), ImageState::Mismatch, "older layout");
        assert!(!l(1, 0x5307, 0).is_match());
        for ready in [0u16, 2, 0xFFFF] {
            assert_eq!(
                l(ready, IMAGE_ID_V3, MAP_REV_V3).state(),
                ImageState::Missing,
                "0x49 = {ready:#x}"
            );
            assert_eq!(l(ready, 0xFFFF, 0).state(), ImageState::Missing);
            assert!(!l(ready, IMAGE_ID_V3, MAP_REV_V3).is_match());
        }
        assert_eq!(Loaded::NONE.state(), ImageState::Missing, "boot value before the first read");
        // the board code (0x05 [15:8]): only the image of this app's board runs
        use crate::regs::image_kind::{BOARD_CODE, PRODUCT, pack, unpack};
        let on_board = |board| {
            let word = pack(board, PRODUCT);
            assert_eq!(unpack(word), (board, PRODUCT));
            Loaded::judge(1, IMAGE_ID_V3, Some((MAP_REV_V3, 0)), Some(word)).state()
        };
        assert_eq!(on_board(BOARD_CODE), ImageState::Match);
        assert_eq!(on_board(BOARD_CODE + 1), ImageState::Mismatch, "an image of another board");
        assert_eq!(on_board(0xFF), ImageState::Mismatch);
        assert_eq!(
            pack(crate::regs::board::HDS307S, PRODUCT),
            1,
            "HDS307S: the word of old images"
        );
        assert_eq!(
            [ImageState::Match, ImageState::Mismatch, ImageState::Missing].map(ImageState::name),
            ["match", "mismatch", "missing"]
        );
    }

    /// `Loaded::read` is the one reader: map_rev and build on the v3 image ID only, the kind only
    /// on a ready image of this map (boot, RELOAD, About, FPGA?, the scope gate). Every known kind
    /// is accepted; 0 and an unknown value are refused as a mismatch and close the write gate.
    #[test]
    fn loaded_read_rows_and_kind() {
        use crate::regs::addr::{BUILD, FPGA_READY, IMAGE_ID, IMAGE_KIND, MAP_REV, RUN};
        use crate::regs::image_kind::{self, BOARD_CODE, pack};
        use crate::regs::{IMAGE_ID_V3, MAP_REV_V3};
        // every row the reader should not read answers 0xDEAD
        let regs_of = |ready, id, map_rev, kind| {
            RegFile::with((
                Answers::new(&[
                    (FPGA_READY, ready),
                    (IMAGE_ID, id),
                    (MAP_REV, map_rev),
                    (BUILD, 0x1a2b),
                    (IMAGE_KIND, kind),
                ]),
                Otherwise(0xDEAD),
            ))
        };
        let read_rows =
            |b: &RegFile<(Answers, Otherwise)>| b.log().iter().map(|a| a.1).collect::<Vec<u8>>();
        for (kind, want) in [
            (image_kind::PRODUCT_WORD, ImageState::Match),
            (pack(BOARD_CODE, image_kind::DEBUG), ImageState::Match),
            (pack(BOARD_CODE, image_kind::UNIT), ImageState::Match),
            (0, ImageState::Mismatch),
            (pack(BOARD_CODE + 1, image_kind::PRODUCT), ImageState::Mismatch),
            (0x68F1, ImageState::Mismatch),
            (0xFFFF, ImageState::Mismatch),
        ] {
            let mut bus = Gated::new(regs_of(1, IMAGE_ID_V3, MAP_REV_V3, kind));
            let got = bus.load();
            assert_eq!(got, Loaded::judge(1, IMAGE_ID_V3, Some((MAP_REV_V3, 0x1a2b)), Some(kind)));
            assert_eq!(
                read_rows(bus.ungated()),
                [FPGA_READY, IMAGE_ID, MAP_REV, BUILD, IMAGE_KIND]
            );
            assert_eq!(got.state(), want, "kind {kind:#x}");
            bus.write_raw(RUN, 1);
            assert_eq!(
                bus.ungated().writes().len(),
                usize::from(want == ImageState::Match),
                "write gate, kind {kind:#x}"
            );
            // a block of stream words has the same gate
            bus.push_all(crate::regs::SPAN_DATA, 0..3);
            assert_eq!(
                bus.ungated().writes().len(),
                4 * usize::from(want == ImageState::Match),
                "block gate, kind {kind:#x}"
            );
        }
        // the oldest map revision: its kind is read too, and the write gate opens
        let mut bus = Gated::new(regs_of(1, IMAGE_ID_V3, OLDEST_MAP_REV, image_kind::PRODUCT_WORD));
        assert_eq!(bus.load().state(), ImageState::Match);
        assert_eq!(read_rows(bus.ungated()), [FPGA_READY, IMAGE_ID, MAP_REV, BUILD, IMAGE_KIND]);
        bus.write_raw(RUN, 1);
        assert_eq!(bus.ungated().writes().len(), 1, "write gate, oldest map_rev");
        // another map revision: Mismatch, build read, kind not; the original firmware's image: only
        // 0x49 and 0xBE read
        let mut other_rev = regs_of(1, IMAGE_ID_V3, MAP_REV_V3 + 1, 1);
        let got = Loaded::read(&mut other_rev);
        assert_eq!(
            (got.state(), got.v3(), got.kind()),
            (ImageState::Mismatch, Some((MAP_REV_V3 + 1, 0x1a2b)), None)
        );
        assert_eq!(read_rows(&other_rev), [FPGA_READY, IMAGE_ID, MAP_REV, BUILD]);
        let mut original = regs_of(1, 0x5307, 7, 1);
        let got = Loaded::read(&mut original);
        assert_eq!(got, Loaded::judge(1, 0x5307, None, None));
        assert_eq!(
            (got.state(), read_rows(&original)),
            (ImageState::Mismatch, [FPGA_READY, IMAGE_ID].to_vec())
        );
        // no image answers (0x49 != 1) on this app's id: Missing, no kind read
        let mut dead = regs_of(0, IMAGE_ID_V3, MAP_REV_V3, 1);
        let got = Loaded::read(&mut dead);
        assert_eq!((got.state(), got.kind()), (ImageState::Missing, None));
        assert_eq!(read_rows(&dead), [FPGA_READY, IMAGE_ID, MAP_REV, BUILD]);
    }

    /// The image kind decides the unit test rows: page 1 (0x92) in the debug and the unit image,
    /// the unit bank (0x90) in the unit image, none in the product image or for an unknown kind;
    /// every other row in every image.
    #[test]
    fn unit_test_rows_by_kind() {
        use crate::regs::addr::{GEN_MODE, SHOT_READY, SLEEP, STATUS};
        use crate::regs::image_kind::{DEBUG, PRODUCT, UNIT};
        assert_eq!(
            [PRODUCT, DEBUG, UNIT, 0, 0xFFFF].map(|k| has_row(k, 0x92)),
            [false, true, true, false, false]
        );
        assert_eq!([PRODUCT, DEBUG, UNIT].map(|k| has_row(k, 0x90)), [false, false, true]);
        for r in [STATUS, SHOT_READY, GEN_MODE, SLEEP] {
            assert!(
                [PRODUCT, DEBUG, UNIT].iter().all(|&k| has_row(k, r)),
                "0x{r:02X} in every image"
            );
        }
    }
}
