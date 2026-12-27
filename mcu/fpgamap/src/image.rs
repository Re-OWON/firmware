//! The FPGA image: which one is loaded (`Loaded`, `ImageState`), the rows it has (`has_row`), the
//! configuration flash (SPI1) layout the app writes (`erase_ok`, `program_ok`) and the reload
//! trigger (`reload`). Bundle: one FPGA image + one app, always together. SPI1 layout: slot A = the
//! one image at offset 0, configured by power-on (the FPGA multiboot notes: power-on always loads
//! offset 0); the app performs no image switch at boot. Slot B (SLOT_B..SLOT_B_END) holds the
//! failsafe image, reached on request only (the app never falls back to it by itself): console
//! `RELOAD B`. No jump record of ours: the app never programs the block 0x0D0000; a unit that got
//! one from other firmware still carries it. Reload (the FPGA multiboot notes; own source
//! fpga/hds307s/multiboot MultibootTrigger + EG_LOGIC_MBOOT): 0xBE = key, 1 ms, 0xBE = 0 (rebootn
//! is a low pulse: the release gives the edge); reg 0x49 leaves 1 within LEAVE_MS and is 1 again
//! for STABLE reads; the whole wait ends within RETURN_MS. The key picks the slot
//! (regmap_v3.RELOAD_SLOTS: RELOAD_KEY = offset 0, RELOAD_KEY_B = SLOT_B); an image without the
//! slot B key ignores it (NoTrigger).

use crate::Bus;

pub use crate::regs::{BLOCK, PAGE, SLOT_A_END, SPI1_SIZE};
/// First byte of slot B (the failsafe image, on request only, never loaded at boot) = the offset
/// the image's slot B key reloads
/// (regmap_v3.RELOAD_SLOTS, generated as regs::RELOAD_SLOT_B).
pub const SLOT_B: u32 = crate::regs::RELOAD_SLOT_B;
/// End of slot B (exclusive) = the chip end.
pub const SLOT_B_END: u32 = SPI1_SIZE;
pub const LEAVE_MS: u32 = 200;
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
pub fn reload<B: Bus>(bus: &mut B, target: Target, wait_ms: &mut dyn FnMut()) -> Reloaded {
    // The first key selects the slot (the trigger fires only for the key of the slot already
    // selected), the second fires; an image with the old one-write trigger fires on the first and
    // ignores the second.
    bus.write_reload(target.key());
    bus.write_reload(target.key());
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

/// The one image state of the app. Only `Match` runs scope functions; `Mismatch` and
/// `Missing` show "FPGA image mismatch" / "FPGA image missing", refuse scope functions and keep
/// console, mass storage, the SPI1 commands and ARM alive, so that a new image can be written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageState {
    Match,
    /// An image answers (0x49 = 1) but its (id, map_rev) is not this app's.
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

/// The (id, map_rev) this app was built for (generated from fpga/hds307s/regmap_v3): scope features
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

/// The loaded image is the one of this fw's register map (`Loaded::is_match`), for register
/// writes outside the acquisition.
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
    /// app runs on (`runs_on`) with a known image kind; any other ready image = Mismatch; 0x49 != 1
    /// = Missing whatever 0xBE reads. `v3` = (map_rev, build), `kind`: None = not read.
    pub const fn judge(
        ready_word: u16,
        id: u16,
        v3: Option<(u16, u16)>,
        kind: Option<u16>,
    ) -> Loaded {
        use crate::regs::image_kind::{DEBUG, PRODUCT, UNIT};
        let state = match (v3, kind) {
            _ if ready_word != 1 => ImageState::Missing,
            // the kinds of regs::image_kind (0, what an absent row reads, is none)
            (Some((map_rev, _)), Some(PRODUCT | DEBUG | UNIT)) if runs_on(id, map_rev) => {
                ImageState::Match
            }
            _ => ImageState::Mismatch,
        };
        Loaded { ready_word, id, v3, kind, state }
    }

    /// The level qualifier of the edge trigger (0x3F bits 4 and 5) is in this image; None = the
    /// image is not one this app runs on.
    pub fn has_level_qualifier(&self) -> Option<bool> {
        const SINCE: u16 = 0x0402;
        let (map_rev, _) = self.v3.filter(|_| self.state == ImageState::Match)?;
        Some(map_rev >= SINCE)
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

    /// Image kind (0x05, regs::image_kind) as read, known or not; None = not this fw's image (0x05
    /// has another meaning there).
    pub const fn kind(&self) -> Option<u16> {
        self.kind
    }

    pub const fn state(&self) -> ImageState {
        self.state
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

/// The block of the dual-boot jump record: with it the FPGA loads slot B when slot A does not
/// configure. `program_ok` never writes it, so an erase would lose that fallback for good.
const JUMP_RECORD_BLOCK: u32 = 0x0D_0000;

/// A 64 KiB block erase at `addr`: any block of the chip (slot A included: the bundle writes the
/// one image at 0) but the one of the jump record.
pub const fn erase_ok(addr: u32) -> bool {
    addr.is_multiple_of(BLOCK) && addr < SPI1_SIZE && addr != JUMP_RECORD_BLOCK
}

/// `len` bytes from `addr` lie in [lo, hi) and inside one page.
const fn page_in(addr: u32, len: u32, lo: u32, hi: u32) -> bool {
    len > 0
        && len <= PAGE
        && addr >= lo
        && addr < hi
        && hi - addr >= len
        && addr % PAGE + len <= PAGE
}

/// A program of `len` bytes at `addr` stays inside one page of slot A [0, SLOT_A_END) or slot B
/// [SLOT_B, SLOT_B_END); the gap (jump record 0x0D0000 included) is never programmed.
pub const fn program_ok(addr: u32, len: u32) -> bool {
    page_in(addr, len, 0, SLOT_A_END) || page_in(addr, len, SLOT_B, SLOT_B_END)
}

/// The bytes `is_own_image` judges.
pub const HEADER_BYTES: usize = 0x40;

/// `head` starts a bitstream with a multiboot trigger: the preamble, then bit 0 of the
/// configuration word 0xC3. The images of this project have the trigger, the factory image has
/// none.
pub fn is_own_image(head: &[u8; HEADER_BYTES]) -> bool {
    head[0x20..0x24] == [0xCC, 0x55, 0xAA, 0x33]
        && head[0x38..0x3C] == [0xC3, 0, 0, 6]
        && head[0x3F] & 1 != 0
}

/// No image starts here: the header is erased. True for no whole image, own or factory.
pub fn header_erased(head: &[u8; HEADER_BYTES]) -> bool {
    head.iter().all(|b| *b == 0xFF)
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

    /// BUNDLE every 64 KiB block of the chip erases (slot A at 0 included), nothing past the chip
    /// end or unaligned.
    #[test]
    fn erase_any_block_of_spi1_but_the_jump_record() {
        for a in (0..SPI1_SIZE).step_by(BLOCK as usize) {
            assert_eq!(erase_ok(a), a != 0x0D_0000, "erase {a:#x}");
        }
        assert!(
            erase_ok(0) && erase_ok(0x0C_0000) && erase_ok(SLOT_B) && erase_ok(SPI1_SIZE - BLOCK)
        );
        assert!(!erase_ok(SPI1_SIZE));
        assert_eq!(
            (SLOT_B, SLOT_B_END),
            (0x10_0000, SPI1_SIZE),
            "slot B = the old bounds, ends at the chip end"
        );
        assert!(!erase_ok(0x1000), "not block aligned");
        assert!(!erase_ok(SLOT_B + 0x8000));
        assert!(!erase_ok(u32::MAX - BLOCK + 1));
    }

    /// Bundle: pages program in slot A [0, 0x0C0000) and slot B [0x100000, 0x200000), one page at
    /// most, never across a page end; nothing in the gap (jump record 0x0D0000) or past the chip
    /// end.
    #[test]
    fn program_slot_a_and_slot_b_pages_only() {
        for a in (0..SPI1_SIZE).step_by(PAGE as usize) {
            let in_a = a < SLOT_A_END;
            let in_b = (SLOT_B..SLOT_B_END).contains(&a);
            assert_eq!(program_ok(a, PAGE), in_a || in_b, "program {a:#x}");
        }
        assert!(program_ok(0, PAGE) && program_ok(0, 1) && program_ok(SLOT_A_END - PAGE, PAGE));
        assert!(program_ok(0x10, 0xF0) && !program_ok(0x10, 0xF1), "crosses the page end");
        assert!(!program_ok(SLOT_A_END - 1, 2), "straddles the slot A end");
        assert!(!program_ok(SLOT_A_END, 1));
        assert!(!program_ok(0x0D_0000, 1), "jump record never written");
        assert!(!program_ok(SLOT_B - 1, 2) && !program_ok(SLOT_B - 128, 128));
        assert!(
            program_ok(SLOT_B, PAGE)
                && program_ok(SLOT_B_END - PAGE, PAGE)
                && program_ok(SLOT_B + 0x10, 0xF0)
        );
        assert!(!program_ok(SLOT_B + 0x10, 0xF1));
        assert!(!program_ok(SLOT_B_END - 1, 2) && !program_ok(SLOT_B_END, 1));
        assert!(
            !program_ok(0, 0)
                && !program_ok(0, PAGE + 1)
                && !program_ok(SLOT_B, 0)
                && !program_ok(SLOT_B, PAGE + 1)
        );
        assert!(!program_ok(u32::MAX, 1) && !program_ok(u32::MAX - 255, 256));
    }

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
        let r = reload(&mut s, target, &mut || clock.set(clock.get() + 1));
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
            Loaded::judge(ready, id, Some((map_rev, 0)), Some(crate::regs::image_kind::PRODUCT))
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
        use crate::regs::{IMAGE_ID_V3, MAP_REV_V3, image_kind};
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
            (image_kind::PRODUCT, ImageState::Match),
            (image_kind::DEBUG, ImageState::Match),
            (image_kind::UNIT, ImageState::Match),
            (0, ImageState::Mismatch),
            (4, ImageState::Mismatch),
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
        let mut bus = Gated::new(regs_of(1, IMAGE_ID_V3, OLDEST_MAP_REV, image_kind::PRODUCT));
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
