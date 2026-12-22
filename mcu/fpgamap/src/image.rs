//! The FPGA image: which one is loaded (`Loaded`, `ImageState`), its caps-gated rows (`has_row`),
//! the configuration flash (SPI1) layout the app writes (`erase_ok`, `program_ok`) and the reload trigger (`reload`).
//! Bundle (RULES, review process/reviews/2026-12-12-bundle-fable.md): one FPGA image + one app, always
//! together. SPI1 layout: slot A = the one image at offset 0, configured by power-on (docs/18: power-on always loads
//! offset 0); the app performs no image switch at boot. Slot B (SLOT_B..SLOT_B_END) is kept as an on-request target only
//! (user 12-12: A/B tests later, default stays A): console `RELOAD B`. No jump record (0x0D0000 stays erased).
//! Reload (docs/18 'Switch sequence'; own source fpga/hds307s/multiboot.py MultibootTrigger + EG_LOGIC_MBOOT): 0xBE = key,
//! 1 ms, 0xBE = 0 (rebootn is a low pulse: the release gives the edge); reg 0x49 leaves 1 within LEAVE_MS and is 1 again
//! for STABLE reads; the whole wait ends within RETURN_MS. The key picks the slot (regmap_v3.RELOAD_SLOTS: RELOAD_KEY =
//! offset 0, RELOAD_KEY_B = SLOT_B); an image without the slot B key ignores it (NoTrigger).

use crate::Bus;

pub use crate::regs::{BLOCK, PAGE, SLOT_A_END, SPI1_SIZE};
/// First byte of slot B (on-request A/B target only, never loaded at boot) = the offset the image's slot B key reloads
/// (regmap_v3.RELOAD_SLOTS, generated as regs::RELOAD_SLOT_B).
pub const SLOT_B: u32 = crate::regs::RELOAD_SLOT_B;
/// End of slot B (exclusive) = the chip end.
pub const SLOT_B_END: u32 = SPI1_SIZE;
pub const LEAVE_MS: u32 = 200;
pub const RETURN_MS: u32 = 4000;
/// Consecutive ready reads before the image counts as up (the count the image-switch patch of the stock firmware used).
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
    /// 0x49 left 1 but was not 1 for STABLE consecutive reads within RETURN_MS: no image answers (power cycle).
    Dead,
    /// An image answers again (read it with `Loaded::read`).
    Loaded,
}

/// The reload sequence on `bus` (key, key, 0); `wait_ms` waits 1 ms (and kicks the watchdog). Bounded: at most RETURN_MS calls of
/// `wait_ms` in all, so it never hangs. The caller floats PB12-15 first (docs/18 'MCU prerequisites').
pub fn reload<B: Bus>(bus: &mut B, target: Target, wait_ms: &mut dyn FnMut()) -> Reloaded {
    // The first key selects the slot (the trigger fires only for the key of the slot already selected), the second
    // fires; an image with the old one-write trigger fires on the first and ignores the second.
    bus.write_reload(target.key());
    bus.write_reload(target.key());
    wait_ms();
    bus.write_reload(0);
    let mut ms = 1;
    let mut left = false;
    while ms < LEAVE_MS {
        wait_ms();
        ms += 1;
        if bus.read_row(crate::regs::FPGA_READY) != 1 {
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
        ready = if bus.read_row(crate::regs::FPGA_READY) == 1 { ready + 1 } else { 0 };
        if ready == STABLE {
            return Reloaded::Loaded;
        }
    }
    Reloaded::Dead
}

/// The ready row 0x49 (1 = the image is up): the boot wait and the SPI1 bus gate.
pub fn read_ready<B: Bus>(bus: &mut B) -> u16 {
    bus.read_row(crate::regs::FPGA_READY)
}

/// The one image state of the app. Only `Match` runs scope functions; `Mismatch` and
/// `Missing` show "FPGA image mismatch" / "FPGA image missing", refuse scope functions and keep console, mass storage,
/// the SPI1 commands and ARM alive (RULES).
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

/// The (id, map_rev) this app was built for (generated from fpga/hds307s/regmap_v3.py): scope features (acquisition,
/// generator) run only on the image whose register map this fw was built from, interface v3 image ID (0xBE) AND the
/// map revision (0x04) of the generated table (`regs`), so a later v3 revision with moved rows is refused too.
pub const EXPECTED: (u16, u16) = (crate::regs::IMAGE_ID_V3, crate::regs::MAP_REV_V3);

/// What the loaded image reports, the one reader and judge of the image identity: 0x49 ready, 0xBE id,
/// map_rev 0x04 and build 0x06 (both read only on the v3 image ID), caps 0x05 (read only on `ImageState::Match`).
/// Read by `Loaded::read` at boot / RELOAD (fw pass/image.rs load_image, kept for the panel and the caps gates), on
/// About and FPGA?, and as the BUNDLE gate of every scope write (`is_match`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Loaded {
    pub ready: u16,
    pub id: u16,
    /// 0x04 on the v3 image ID; 0 on any other image (0x04 stays unread: its meaning there is not the v3 one).
    pub map_rev: u16,
    /// Build word (first 4 hex digits of the image commit); None on a foreign image ID.
    pub build: Option<u16>,
    /// Caps word (0x05); None = not this fw's image (foreign map or none: 0x05 has no caps meaning there).
    pub caps: Option<u16>,
}

impl Loaded {
    /// Before the first read (boot): no image answers (`Missing`), no caps.
    pub const NONE: Loaded = Loaded { ready: 0, id: 0, map_rev: 0, build: None, caps: None };

    /// Read 0x49, 0xBE, then 0x04 and 0x06 on the v3 image ID, then 0x05 on a `Match`.
    pub fn read<B: Bus>(bus: &mut B) -> Loaded {
        let ready = bus.read_row(crate::regs::FPGA_READY);
        let id = bus.read_row(crate::regs::IMAGE_ID);
        let v3 = id == crate::regs::IMAGE_ID_V3;
        let map_rev = if v3 { bus.read_row(crate::regs::MAP_REV) } else { 0 };
        let build = v3.then(|| bus.read_row(crate::regs::BUILD));
        let mut loaded = Loaded { ready, id, map_rev, build, caps: None };
        if loaded.is_match() {
            loaded.caps = Some(bus.read_row(crate::regs::CAPS));
        }
        loaded
    }

    /// Match only on 0x49 = 1 and this app's (id, map_rev) (`EXPECTED`); a ready foreign image = Mismatch;
    /// 0x49 != 1 = Missing whatever 0xBE reads.
    pub const fn state(&self) -> ImageState {
        if self.ready != 1 {
            ImageState::Missing
        } else if self.id == EXPECTED.0 && self.map_rev == EXPECTED.1 {
            ImageState::Match
        } else {
            ImageState::Mismatch
        }
    }

    /// The BUNDLE gate: the image of this fw's register map answers.
    pub const fn is_match(&self) -> bool {
        matches!(self.state(), ImageState::Match)
    }

    /// The caps bit(s) `cap` (regs::caps) are set; false on any image that is not this fw's (no caps word).
    pub const fn has(&self, cap: u16) -> bool {
        matches!(self.caps, Some(c) if c & cap != 0)
    }
}

/// The rows written whatever image answers: the overlay, its palette and the backlight (the image message is drawn with
/// them) and the reload trigger (0xBE, the way to another image). Every other row has its meaning only on the image of
/// this register map.
pub const fn written_on_any_image(reg: u8) -> bool {
    use crate::regs::addr;
    matches!(reg, addr::OVERLAY_DATA | addr::OVERLAY_PTR | addr::PALETTE_0..=addr::PALETTE_13 | addr::BACKLIGHT | addr::IMAGE_ID)
}

/// The register bus with the write gate of the loaded image, the one place that decides which writes reach the FPGA:
/// until `load` has read this fw's image (`Loaded::is_match`) only the rows of `written_on_any_image` are written, every
/// other write is dropped. A job that was running before a reload to another image therefore writes nothing there. Reads
/// always pass.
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
            self.bus.write_raw(reg, value)
        }
    }
}

impl<B: Bus> Bus for Gated<B> {
    // inline: a constant row decides at compile time, so the overlay words are written without a check
    #[inline(always)]
    fn write_raw(&mut self, reg: u8, value: u16) {
        if written_on_any_image(reg) {
            self.bus.write_raw(reg, value)
        } else {
            self.write_matching(reg, value)
        }
    }

    #[inline(always)]
    fn read_raw(&mut self, reg: u8) -> u16 {
        self.bus.read_raw(reg)
    }
}

/// The row `reg` exists on an image with caps word `caps` (0x05, read once per image load): one rule
/// (regmap_v3.ROW_CAPS + TEST_ROWS, docs/46 §3), a caps-gated v3 row or a unit test row (page 1 0x91-0x9F, unit bank,
/// pull probe) only with its caps bit; every other row always. An absent row reads 0 and ignores writes.
pub fn has_row(caps: u16, reg: u8) -> bool {
    crate::regs::ROW_CAPS.iter().chain(crate::regs::test_rows::ROWS).find(|r| r.0 == reg).map_or(true, |r| caps & r.1 != 0)
}

/// The screenshot read-back 0x60-0x65 (SHOT?, PIX?, the BMP save) exists: caps [11] shotbuf (the product and the
/// test-flag image both carry it; regmap_v3 IMAGE_CAPS).
pub fn shot_readback(caps: u16) -> bool {
    has_row(caps, crate::regs::addr::SHOT_READY) && has_row(caps, crate::regs::addr::SHOT_FIFO)
}

/// A 64 KiB block erase at `addr`: any block of the chip (slot A included: the bundle writes the one image at 0;
/// the jump-record block 0x0D0000 is erased, never written).
pub const fn erase_ok(addr: u32) -> bool {
    addr % BLOCK == 0 && addr < SPI1_SIZE
}

/// `len` bytes from `addr` lie in [lo, hi) and inside one page.
const fn page_in(addr: u32, len: u32, lo: u32, hi: u32) -> bool {
    len > 0 && len <= PAGE && addr >= lo && addr < hi && hi - addr >= len && addr % PAGE + len <= PAGE
}

/// A program of `len` bytes at `addr` stays inside one page of slot A [0, SLOT_A_END) or slot B [SLOT_B, SLOT_B_END);
/// the gap (jump record 0x0D0000 included) is never programmed.
pub const fn program_ok(addr: u32, len: u32) -> bool {
    page_in(addr, len, 0, SLOT_A_END) || page_in(addr, len, SLOT_B, SLOT_B_END)
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use fpga_model::{Answers, Behaviour, Otherwise, RegFile, Written};
    use std::vec::Vec;

    /// BUNDLE every 64 KiB block of the chip erases (slot A at 0 included), nothing past the chip end or unaligned.
    #[test]
    fn erase_any_block_of_spi1() {
        for a in (0..SPI1_SIZE).step_by(BLOCK as usize) {
            assert!(erase_ok(a), "erase {a:#x}");
        }
        assert!(erase_ok(0) && erase_ok(0x0D_0000) && erase_ok(SLOT_B) && erase_ok(SPI1_SIZE - BLOCK));
        assert!(!erase_ok(SPI1_SIZE));
        assert_eq!((SLOT_B, SLOT_B_END), (0x10_0000, SPI1_SIZE), "slot B = the old bounds, ends at the chip end");
        assert!(!erase_ok(0x1000), "not block aligned");
        assert!(!erase_ok(SLOT_B + 0x8000));
        assert!(!erase_ok(u32::MAX - BLOCK + 1));
    }

    /// BUNDLE + user 12-12: pages program in slot A [0, 0x0C0000) and slot B [0x100000, 0x200000), one page at most,
    /// never across a page end; nothing in the gap (jump record 0x0D0000) or past the chip end.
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
        assert!(program_ok(SLOT_B, PAGE) && program_ok(SLOT_B_END - PAGE, PAGE) && program_ok(SLOT_B + 0x10, 0xF0));
        assert!(!program_ok(SLOT_B + 0x10, 0xF1));
        assert!(!program_ok(SLOT_B_END - 1, 2) && !program_ok(SLOT_B_END, 1));
        assert!(!program_ok(0, 0) && !program_ok(0, PAGE + 1) && !program_ok(SLOT_B, 0) && !program_ok(SLOT_B, PAGE + 1));
        assert!(!program_ok(u32::MAX, 1) && !program_ok(u32::MAX - 255, 256));
    }

    /// A simulated image for `reload` (a register-model behaviour): FPGA_READY (0x49) = `ready(ms since the trigger
    /// release)`, the release = the 0 written to the reload row 0xBE; the clock = the waits so far. `slot_b` and
    /// `fired` model the reload trigger of the image (multiboot.py MultibootTrigger: a key of the other slot selects
    /// that slot, the key of the selected slot fires, any other value releases); `fired` lists the slot of every
    /// reload the trigger started.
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

    /// `run` with the trigger of the image selecting slot B (`slot_b`) or A before the sequence; also returns the
    /// slots of the reloads the trigger started.
    fn run_from(target: Target, slot_b: bool, ready: impl Fn(u32) -> u16) -> (Reloaded, u32, Vec<(u8, u16)>, Vec<bool>) {
        let clock = core::cell::Cell::new(0u32);
        let mut s = RegFile::with(Sim { ready, clock: &clock, released: None, slot_b, low: false, fired: Vec::new() });
        let r = reload(&mut s, target, &mut || clock.set(clock.get() + 1));
        let fired = s.rows.fired.clone();
        (r, clock.get(), s.writes(), fired)
    }

    /// The trigger of the image starts exactly one reload, of the asked slot, whichever slot it had selected before
    /// (slot A selected: power-up or after a reload of A; slot B selected: after a reload of B).
    #[test]
    fn reload_fires_the_asked_slot_from_either_selected_slot() {
        for (target, want_b) in [(Target::A, false), (Target::B, true)] {
            for selected_b in [false, true] {
                let (r, _, w, fired) = run_from(target, selected_b, |t| if (5..300).contains(&t) { 0 } else { 1 });
                assert_eq!(r, Reloaded::Loaded);
                assert_eq!(w, [(0xBE, target.key()), (0xBE, target.key()), (0xBE, 0)]);
                assert_eq!(fired, [want_b], "target {} with slot_b {} selected", target.name(), selected_b);
            }
        }
    }

    /// BUNDLE the reload writes the key twice then 0 to 0xBE; Loaded after STABLE ready reads; an image that ignores the key
    /// = NoTrigger after LEAVE_MS; an image that never returns = Dead; every outcome within RETURN_MS (never hangs).
    #[test]
    fn reload_outcomes_bounded_by_return_ms() {
        let (r, ms, w) = run(Target::A, |t| if (5..300).contains(&t) { 0 } else { 1 });
        assert_eq!(r, Reloaded::Loaded);
        assert_eq!(w, [(0xBE, 0xD007), (0xBE, 0xD007), (0xBE, 0)]);
        assert_eq!(ms, 1 + 299 + STABLE, "1 ms pulse, ready again 300 ms after the release, STABLE reads");
        let (r, ms, w) = run(Target::B, |_| 1);
        assert_eq!((r, ms), (Reloaded::NoTrigger, LEAVE_MS));
        assert_eq!(w, [(0xBE, 0xD00B), (0xBE, 0xD00B), (0xBE, 0)]);
        let (r, ms, _) = run(Target::A, |t| if t < 3 { 1 } else { 0 });
        assert_eq!((r, ms), (Reloaded::Dead, RETURN_MS));
        let (r, ms, _) = run(Target::A, |t| if t < 3 { 1 } else { 0xFFFF });
        assert_eq!((r, ms), (Reloaded::Dead, RETURN_MS), "bus idle word = not ready");
        // flickering ready (never STABLE in a row) = Dead, still bounded
        let (r, ms, _) = run(Target::A, |t| if t < 3 { 1 } else { (t % 10 != 0) as u16 });
        assert_eq!((r, ms), (Reloaded::Dead, RETURN_MS));
        // a late return just inside the bound loads
        let (r, ms, _) = run(Target::A, |t| if (3..RETURN_MS - STABLE).contains(&t) { 0 } else { 1 });
        assert_eq!((r, ms), (Reloaded::Loaded, RETURN_MS));
    }

    /// The keys follow the FPGA table: regmap_v3.RELOAD_KEY / RELOAD_KEY_B / RELOAD_SLOTS (multiboot.py MultibootTrigger
    /// builds the trigger from them, regs::RELOAD_KEY / RELOAD_KEY_B / RELOAD_SLOT_B are generated from them); the
    /// slot B key differs from the slot A key in both bit orders (no false slot A trigger), and from 0 (the release
    /// value); slot B's reload offset is the program / erase guard's slot B.
    #[test]
    fn reload_keys_follow_fpga_table() {
        use crate::regs::{RELOAD_KEY, RELOAD_KEY_B};
        assert_eq!((RELOAD_KEY, RELOAD_KEY_B, SLOT_B), (0xD007, 0xD00B, 0x10_0000));
        let pads = |v: u16| (v & !0x6000) | (v >> 1 & 0x2000) | (v << 1 & 0x4000);
        assert_eq!(pads(RELOAD_KEY), 0xB007);
        assert_eq!(pads(RELOAD_KEY_B), 0xB00B);
        assert!(RELOAD_KEY_B != RELOAD_KEY && pads(RELOAD_KEY_B) != pads(RELOAD_KEY) && RELOAD_KEY_B != 0);
        assert_eq!((Target::A.key(), Target::B.key()), (RELOAD_KEY, RELOAD_KEY_B));
    }

    /// BUNDLE (proof of the image-mismatch screen path): `Loaded::state` is Match only on 0x49 = 1 + this
    /// app's (id, map_rev); a ready foreign image = Mismatch; 0x49 != 1 = Missing whatever 0xBE reads.
    #[test]
    fn loaded_state_match_mismatch_missing() {
        use crate::regs::{IMAGE_ID_V3, MAP_REV_V3};
        let l = |ready, id, map_rev| Loaded { ready, id, map_rev, build: None, caps: None };
        assert_eq!(EXPECTED, (IMAGE_ID_V3, MAP_REV_V3));
        assert_eq!(l(1, IMAGE_ID_V3, MAP_REV_V3).state(), ImageState::Match);
        assert!(l(1, IMAGE_ID_V3, MAP_REV_V3).is_match());
        assert_eq!(l(1, IMAGE_ID_V3, MAP_REV_V3 - 1).state(), ImageState::Mismatch, "older map_rev");
        assert_eq!(l(1, IMAGE_ID_V3, MAP_REV_V3 + 1).state(), ImageState::Mismatch, "newer map_rev");
        assert_eq!(l(1, 0x5307, 0).state(), ImageState::Mismatch, "stock golden");
        assert_eq!(l(1, 0x53C2, 0).state(), ImageState::Mismatch, "older layout");
        assert!(!l(1, 0x5307, 0).is_match());
        for ready in [0u16, 2, 0xFFFF] {
            assert_eq!(l(ready, IMAGE_ID_V3, MAP_REV_V3).state(), ImageState::Missing, "0x49 = {ready:#x}");
            assert_eq!(l(ready, 0xFFFF, 0).state(), ImageState::Missing);
            assert!(!l(ready, IMAGE_ID_V3, MAP_REV_V3).is_match());
        }
        assert_eq!(Loaded::NONE.state(), ImageState::Missing, "boot value before the first read");
        assert_eq!([ImageState::Match, ImageState::Mismatch, ImageState::Missing].map(ImageState::name), ["match", "mismatch", "missing"]);
    }

    /// `Loaded::read` is the one reader: map_rev and build on the v3 image ID only, caps only on a Match (boot,
    /// RELOAD, About, FPGA?, the scope gate); `has` is false without a caps word.
    #[test]
    fn loaded_read_rows_and_caps() {
        use crate::regs::{caps, IMAGE_CAPS_PRODUCT, IMAGE_ID_V3, MAP_REV_V3};
        use crate::regs::addr::{BUILD, CAPS, FPGA_READY, IMAGE_ID, MAP_REV};
        // every row the reader should not read answers 0xDEAD
        let regs_of = |ready, id, map_rev| {
            RegFile::with((
                Answers::new(&[(FPGA_READY, ready), (IMAGE_ID, id), (MAP_REV, map_rev), (BUILD, 0x1a2b), (CAPS, IMAGE_CAPS_PRODUCT)]),
                Otherwise(0xDEAD),
            ))
        };
        let read_rows = |b: &RegFile<(Answers, Otherwise)>| b.log().iter().map(|a| a.1).collect::<Vec<u8>>();
        // boot / RELOAD of this app's image: all five rows, Match, the caps word
        let mut v3 = regs_of(1, IMAGE_ID_V3, MAP_REV_V3);
        let got = Loaded::read(&mut v3);
        assert_eq!(got, Loaded { ready: 1, id: IMAGE_ID_V3, map_rev: MAP_REV_V3, build: Some(0x1a2b), caps: Some(IMAGE_CAPS_PRODUCT) });
        assert_eq!(read_rows(&v3), [FPGA_READY, IMAGE_ID, MAP_REV, BUILD, CAPS]);
        assert!(got.is_match() && got.has(caps::TRIG_SERIAL) && got.has(caps::HIRES) && got.has(caps::GEN_MOD));
        assert!(!got.has(caps::TEST), "product image: no test flag");
        // another map revision of the v3 image ID: Mismatch, build read, caps not
        let mut other_rev = regs_of(1, IMAGE_ID_V3, MAP_REV_V3 + 1);
        let got = Loaded::read(&mut other_rev);
        assert_eq!((got.state(), got.build, got.caps), (ImageState::Mismatch, Some(0x1a2b), None));
        assert_eq!(read_rows(&other_rev), [FPGA_READY, IMAGE_ID, MAP_REV, BUILD]);
        // the stock image: Mismatch, only 0x49 and 0xBE read, no caps bit
        let mut stock = regs_of(1, 0x5307, 7);
        let got = Loaded::read(&mut stock);
        assert_eq!(got, Loaded { ready: 1, id: 0x5307, map_rev: 0, build: None, caps: None });
        assert_eq!(read_rows(&stock), [FPGA_READY, IMAGE_ID]);
        assert_eq!(got.state(), ImageState::Mismatch);
        assert!([caps::SPAN3, caps::TRIG_TYPES, caps::SHOTBUF, 0xFFFF].iter().all(|&c| !got.has(c)));
        // no image answers (0x49 != 1) on this app's id: Missing, no caps read
        let mut dead = regs_of(0, IMAGE_ID_V3, MAP_REV_V3);
        let got = Loaded::read(&mut dead);
        assert_eq!((got.state(), got.caps), (ImageState::Missing, None));
        assert_eq!(read_rows(&dead), [FPGA_READY, IMAGE_ID, MAP_REV, BUILD]);
        assert!(!Loaded::NONE.has(0xFFFF));
    }

    /// The caps word decides the caps-gated rows: the test-flag image (`TEST` below) has the page 1 rows
    /// (0x92 below), the product image (`PRODUCT`) not; both carry the shot rows and gen_mod
    /// (GEN_MODE, GEN_BURST_*), absent on `OLD_PRODUCT`.
    #[test]
    fn caps_gated_rows() {
        use crate::regs::{caps, ROW_CAPS};
        use crate::regs::addr::{
            CAPS, GEN_BURST_COUNT, GEN_BURST_PERIOD_HI, GEN_BURST_PERIOD_LO, GEN_MODE, IMAGE_ID,
            SER_CFG, SER_CFG2, SER_MASK, SER_MASK_1, SER_MASK_2, SER_MASK_3, SER_PATTERN, SER_PATTERN_1, SER_PATTERN_2,
            SER_PATTERN_3, SHOT_ADDR_HI, SHOT_ADDR_LO, SHOT_ENABLE, SHOT_FIFO, SHOT_READY, SHOT_STROBE, SLEEP, STATUS,
        };
        let shot_rows = [SHOT_STROBE, SHOT_ADDR_LO, SHOT_ADDR_HI, SHOT_FIFO, SHOT_READY, SHOT_ENABLE];
        let ser_words_2 = [SER_CFG2, SER_PATTERN_1, SER_PATTERN_2, SER_PATTERN_3, SER_MASK_1, SER_MASK_2, SER_MASK_3];
        const OLD_PRODUCT: u16 = 0x0030;
        //  (span3): product = regmap_v3 IMAGE_CAPS["product"] (incl. shotbuf), test = product + TEST_FLAG_CAPS
        use crate::regs::{IMAGE_CAPS_PRODUCT as PRODUCT, IMAGE_CAPS_TEST as TEST};
        assert_eq!(PRODUCT, caps::SPAN3 | caps::SLEEP | caps::ACQ_LP | caps::XY | caps::TRIG_TYPES | caps::GEN_MOD | caps::SEGMENTS | caps::SHOTBUF | caps::HIRES | caps::TRIG_SERIAL | caps::TRIG_SERIAL2);
        assert_eq!(TEST, PRODUCT | caps::TEST | caps::PAGE1);
        assert!(shot_readback(TEST) && shot_readback(PRODUCT));
        for r in [SHOT_STROBE, SHOT_READY] {
            assert!(has_row(TEST, r) && has_row(PRODUCT, r), "0x{r:02X} shot rows on product");
        }
        for r in [GEN_MODE, GEN_BURST_COUNT, GEN_BURST_PERIOD_LO, GEN_BURST_PERIOD_HI] {
            assert!(has_row(TEST, r) && has_row(PRODUCT, r) && !has_row(OLD_PRODUCT, r), "0x{r:02X}");
        }
        for r in [STATUS, CAPS, IMAGE_ID] {
            assert!(has_row(TEST, r) && has_row(PRODUCT, r), "0x{r:02X} in every image");
        }
        // x2_gate 1219_0232 dma_caps: the page-1 test row 0x92 (ut_clk_pll0ref) was reported present on the product
        // image (caps 68f1, reads 0): unit test rows are caps-gated too (regs::test_rows::ROWS)
        assert!(has_row(TEST, 0x92) && !has_row(PRODUCT, 0x92), "0x92 page 1");
        assert!(crate::regs::test_rows::ROWS.iter().all(|&(a, m)| has_row(m, a) && !has_row(PRODUCT & !m, a)));
        assert!(ROW_CAPS.windows(2).all(|w| w[0].0 < w[1].0), "by address");
        assert!(ROW_CAPS.iter().all(|&(a, m)| {
            (shot_rows.contains(&a) && m == caps::SHOTBUF)
                || (matches!(a, GEN_MODE | GEN_BURST_COUNT | GEN_BURST_PERIOD_LO | GEN_BURST_PERIOD_HI)
                    && m == caps::GEN_MOD)
                //  (map_rev 10): serial trigger rows ser_pattern / ser_mask / ser_cfg
                || (matches!(a, SER_PATTERN | SER_MASK | SER_CFG) && m == caps::TRIG_SERIAL)
                // NI10-F4: serial trigger v2 rows ser_cfg2 / ser_pattern_1..3 / ser_mask_1..3
                || (ser_words_2.contains(&a) && m == caps::TRIG_SERIAL2)
                // the sleep row
                || (a == SLEEP && m == caps::SLEEP)
        }));
    }
}
