//! FPGA register table and bus access of the HDS307S app; `no_std`, no dependencies. The table
//! (one typed constant per row, row addresses, write slices, wide values, field packers, CH1/CH2
//! and A/B row pairs, status and event bits, image kinds, the SPI1 map) is generated at build
//! time by `build.rs` from the FPGA register map `regmap_v3`, the one source; no copy is
//! committed. Beside it: the `Bus` trait (one 16-bit register access; `mcu/fw/src/fpga_bus.rs`
//! implements it on the EXMC bus), `Burst` (a FIFO burst) and the row kinds. See README.md.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

// the generated table (it names the row kinds defined below), re-exported at the crate root
mod table {
    include!(concat!(env!("OUT_DIR"), "/regs.rs"));
}
pub use table::*;

/// The boards the firmware can be built for: the values of `image_kind::BOARD_CODE`.
pub mod board {
    pub const HDS307S: u16 = 0;
    pub const HDS2102_LS: u16 = 1;
    pub const HDS2202_LS: u16 = 2;
    /// The image of this board can put the samples of both ADCs on one channel (`INTERLEAVE`, 250
    /// MSa/s). Without it 125 MSa/s is the highest rate, and no record is longer than 32K samples.
    pub const HAS_INTERLEAVE: bool = crate::image_kind::BOARD_CODE != HDS2202_LS;
}
pub mod link_rows;
mod phase_stepper;
pub use phase_stepper::PHASE_STEPPER;

// Row kinds (regmap_v3 kinds W S R Q E P T + values of several rows); the generated table has one
// constant per row of its kind. The fields are crate-private: only the table makes rows, and a
// `Fifo` has no address accessor, so its one CPU read is `Bus::pop` (a `read_row` / `read_raw` of
// it does not compile).

/// Settings row (kind W): stored bits `width`, `signed` = a two's complement value
/// (regmap_v3.SIGNED).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Setting {
    pub(crate) addr: u8,
    pub(crate) width: u8,
    pub(crate) signed: bool,
}

/// Strobe row (kind S): a write is the event, its data is ignored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Strobe(pub(crate) u8);

/// Read row (kind R, no side effect): the value's `width` / `signed` (regmap_v3.STATUS_FIELDS; 16
/// when unlisted).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadRow {
    pub(crate) addr: u8,
    pub(crate) width: u8,
    pub(crate) signed: bool,
}

/// FIFO row (kind Q): every read pops. Read only by `Bus::pop` and `Burst::read_while`:
/// ```compile_fail,E0308
/// fn peek<B: regs::Bus>(bus: &mut B) -> u16 {
///     bus.read_row(regs::RECORD_FIFO) // a FIFO pop is not a read row
/// }
/// ```
/// ```compile_fail,E0308
/// fn peek<B: regs::Bus>(bus: &mut B) -> u16 {
///     bus.read_raw(regs::RECORD_FIFO) // nor a raw address
/// }
/// ```
/// ```
/// fn pop<B: regs::Bus>(bus: &mut B) -> u16 {
///     bus.pop(regs::RECORD_FIFO)
/// }
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fifo(pub(crate) u8);

/// Events row (kind E): read = the pending bits, writing 1 clears that bit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Events(pub(crate) u8);

/// Stream pointer row (kind P): the next stream write goes there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pointer(pub(crate) u8);

/// Stream data row (kind T): a write stores at the pointer, then the pointer +1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stream(pub(crate) u8);

/// A settings value of `N` words (a wide value), low word first. The block takes all words together
/// at its apply command or at the record start, so write the whole value before that. The trigger
/// times (TRIG_TIME, TRIG_HOLDOFF) are used all the time: the write of their high word changes both
/// words. The serial pattern and mask (SER_PATTERN, SER_MASK) are used all the time too, but word
/// by word: a frame that ends between two of the writes is compared with a mix and can hit wrongly
/// (`fpga/scope` module `trigser`). No such record is shown: the one writer is the acquisition
/// start, whose CMD_ARM comes later and drops the record in flight and every finished one that was
/// not taken (module `slot_manager`, `restart`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wide<const N: usize>(pub(crate) [u8; N]);

/// A value in N >= 2 read rows (regmap_v3.STATUS_FIELDS with N rows, e.g. EVENTS_CH1, SEG_TIME):
/// rows low first, `width` bits at `lsb` (above 0: LATCHES_CH1, above the ticks in the same rows).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadWide<const N: usize> {
    pub(crate) rows: [u8; N],
    pub(crate) lsb: u8,
    pub(crate) width: u8,
}

/// One field of a packed settings row (regmap_v3.FIELDS): `width` bits at `lsb`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Field {
    pub(crate) lsb: u8,
    pub(crate) width: u8,
}

/// Access kind of a row address (regmap_v3 kind letters W S R Q E P T): which bus accesses the row
/// takes. The generated `ROW_KIND` gives it per address; the host register model (fpga-model)
/// checks every access against it. Interface v3: a read of a write-only row returns 0, so a program
/// that reads one has a bug, as does a write to a read row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// W: settings (write only)
    Setting,
    /// S: strobe (write only, data ignored)
    Strobe,
    /// R: read, no side effect (a `KEYED_WRITES` row also takes its key write)
    Read,
    /// Q: FIFO, every read pops
    Fifo,
    /// E: events, read the pending bits, write 1 clears
    Events,
    /// P: stream pointer (write only)
    Pointer,
    /// T: stream data (write only)
    Stream,
}

impl Kind {
    /// A read returns the row's value (R, Q, E); every other kind reads 0 on the FPGA.
    pub const fn readable(self) -> bool {
        matches!(self, Kind::Read | Kind::Fifo | Kind::Events)
    }
}

/// A write to row `reg` of `kind` reaches the FPGA: a W, S, E, P or T row, or a key write of a
/// read row (`KEYED_WRITES`: the reload trigger of the image ID row, `Bus::write_reload`).
pub fn takes_write(kind: Kind, reg: u8) -> bool {
    !matches!(kind, Kind::Read | Kind::Fifo) || KEYED_WRITES.iter().any(|k| k.0 == reg)
}

/// Mask of the low `width` bits (width <= 32).
const fn low_bits(width: u8) -> u32 {
    if width >= 32 { u32::MAX } else { (1u32 << width) - 1 }
}

impl Field {
    /// The field's bits in the word.
    pub const fn mask(self) -> u16 {
        (low_bits(self.width) << self.lsb) as u16
    }
    /// `value` masked to the width, at its place in the word.
    pub const fn put(self, value: u16) -> u16 {
        debug_assert!(self.lsb as u32 + self.width as u32 <= 16);
        ((value as u32 & low_bits(self.width)) << self.lsb) as u16
    }
    /// The field's value in `word`.
    pub const fn get(self, word: u16) -> u16 {
        ((word as u32 >> self.lsb) & low_bits(self.width)) as u16
    }
}

impl Setting {
    pub const fn addr(self) -> u8 {
        self.addr
    }
    pub const fn width(self) -> u8 {
        self.width
    }
    pub const fn signed(self) -> bool {
        self.signed
    }
    /// The stored bits of the row.
    pub const fn mask(self) -> u16 {
        low_bits(self.width) as u16
    }
}

impl Strobe {
    pub const fn addr(self) -> u8 {
        self.0
    }
}

impl ReadRow {
    pub const fn addr(self) -> u8 {
        self.addr
    }
    pub const fn width(self) -> u8 {
        self.width
    }
    pub const fn signed(self) -> bool {
        self.signed
    }
    /// The value bits of the row.
    pub const fn mask(self) -> u16 {
        low_bits(self.width) as u16
    }
}

impl Fifo {
    /// The row address as a DMA source: for a `Burst` implementation only (its CPU read is
    /// `Bus::pop`).
    pub const fn dma_source(self) -> u8 {
        self.0
    }
}

impl Events {
    pub const fn addr(self) -> u8 {
        self.0
    }
}

impl Pointer {
    pub const fn addr(self) -> u8 {
        self.0
    }
}

impl Stream {
    pub const fn addr(self) -> u8 {
        self.0
    }
}

impl<const N: usize> Wide<N> {
    /// Word addresses, low word first.
    pub const fn words(self) -> [u8; N] {
        self.0
    }
    /// Write the value, 16 bits per word, low word first (the FPGA drops the bits above its width).
    pub fn write<B: Bus>(self, bus: &mut B, value: impl Into<u64>) {
        let value = value.into();
        for (k, reg) in self.0.into_iter().enumerate() {
            bus.write_raw(reg, (value >> (16 * k)) as u16);
        }
    }
}

impl Wide<2> {
    /// Low word address.
    pub const fn lo(self) -> u8 {
        self.0[0]
    }
    /// High word address.
    pub const fn hi(self) -> u8 {
        self.0[1]
    }
}

impl<const N: usize> ReadWide<N> {
    /// Row addresses, low row first.
    pub const fn rows(self) -> [u8; N] {
        self.rows
    }
    pub const fn width(self) -> u8 {
        self.width
    }
    /// The value bits.
    pub const fn mask(self) -> u64 {
        if self.width >= 64 { u64::MAX } else { (1 << self.width) - 1 }
    }
}

/// One 16-bit register access on the FPGA bus. An implementation gives the raw access (`write_raw`
/// / `read_raw`); a program uses the typed method of the row's kind (`set`, `strobe`, `read_row`,
/// `pop`, ...). Raw access by address is for the console (`R` / `W` by number) and the bus
/// implementations / models only. A new method is forwarded in `impl Bus for &mut T` too.
pub trait Bus {
    fn write_raw(&mut self, reg: u8, value: u16);
    fn read_raw(&mut self, reg: u8) -> u16;

    /// Write a settings row.
    fn set(&mut self, row: Setting, value: u16) {
        self.write_raw(row.addr, value);
    }
    /// Fire a strobe (data 0).
    fn strobe(&mut self, row: Strobe) {
        self.write_raw(row.0, 0);
    }
    /// Fire a strobe with data `word`. Only CMD_GEN_APPLY reads its word (bit 0 = restart the
    /// phase); the FPGA ignores the word of every other strobe. The callers send 1 with
    /// CMD_TAKE, CMD_RELEASE, CMD_REWINDOW, CMD_CAP_PHASE, CMD_GEN_BURST and SHOT_STROBE (the
    /// register writes stay as they were); `strobe` sends 0.
    fn strobe_word(&mut self, row: Strobe, word: u16) {
        self.write_raw(row.0, word);
    }
    /// Read a read row (the raw 16-bit word; `ReadRow::mask` / `signed` describe the value).
    fn read_row(&mut self, row: ReadRow) -> u16 {
        self.read_raw(row.addr)
    }
    /// A read row as a number: the value bits, sign-extended from `width` when the row is signed.
    fn read_signed(&mut self, row: ReadRow) -> i32 {
        let value = i32::from(self.read_row(row) & row.mask());
        if row.signed {
            let shift = 32 - u32::from(row.width);
            (value << shift) >> shift
        } else {
            value
        }
    }
    /// Pop one FIFO word.
    fn pop(&mut self, row: Fifo) -> u16 {
        self.read_raw(row.0)
    }
    /// The pending event bits.
    fn read_events(&mut self, row: Events) -> u16 {
        self.read_raw(row.0)
    }
    /// Clear the event bits set in `bits` (write 1 clears).
    fn clear_events(&mut self, row: Events, bits: u16) {
        self.write_raw(row.0, bits);
    }
    /// Set a stream pointer.
    fn set_ptr(&mut self, row: Pointer, value: u16) {
        self.write_raw(row.0, value);
    }
    /// Write one stream word (at the pointer, then the pointer +1).
    fn push(&mut self, row: Stream, value: u16) {
        self.write_raw(row.0, value);
    }
    /// `push` of every word of `words` (a bus with a write gate asks it once for the block).
    #[inline(always)]
    fn push_all(&mut self, row: Stream, words: impl Iterator<Item = u16>)
    where
        Self: Sized,
    {
        for w in words {
            self.push(row, w);
        }
    }
    /// The 0xBE reload trigger (an image-ID row write, regmap_v3.STROBE_PATH): `key` = RELOAD_KEY
    /// (or a slot's key) starts the reload, 0 ends the pulse.
    fn write_reload(&mut self, key: u16) {
        self.write_raw(addr::IMAGE_ID, key);
    }
    /// An N-row value: the rows low first (16 bits each; reads have no side effect), masked to its
    /// width. The reads are separate, but see one value, because the FPGA holds every such value:
    /// the stats rows between `CMD_STATS_SNAP` strobes (`fpga/scope` module `stats`), `SEG_TIME`
    /// between writes of `SEG_SEL` (module `facade`, `_segment_time`). A new N-row value needs such
    /// a hold.
    fn read_wide<const N: usize>(&mut self, row: ReadWide<N>) -> u64 {
        read_rows(self, &row.rows) >> row.lsb & row.mask()
    }
}

/// The rows low first as one value (16 bits each); one body for every row count of
/// `Bus::read_wide`.
fn read_rows<B: Bus + ?Sized>(bus: &mut B, rows: &[u8]) -> u64 {
    let mut value = 0u64;
    for (k, &reg) in rows.iter().enumerate() {
        value |= u64::from(bus.read_raw(reg)) << (16 * k);
    }
    value
}

/// A borrowed bus is a bus (generic helpers that take a `B: Bus` by value get `&mut bus`). Every
/// method of the trait is forwarded: a provided method that is missing here would run its default
/// and pass by the override of the borrowed bus (test `a_borrowed_bus_keeps_every_override`).
impl<T: Bus> Bus for &mut T {
    fn write_raw(&mut self, reg: u8, value: u16) {
        (**self).write_raw(reg, value);
    }
    fn read_raw(&mut self, reg: u8) -> u16 {
        (**self).read_raw(reg)
    }
    #[inline(always)]
    fn set(&mut self, row: Setting, value: u16) {
        (**self).set(row, value);
    }
    #[inline(always)]
    fn strobe(&mut self, row: Strobe) {
        (**self).strobe(row);
    }
    #[inline(always)]
    fn strobe_word(&mut self, row: Strobe, word: u16) {
        (**self).strobe_word(row, word);
    }
    #[inline(always)]
    fn read_row(&mut self, row: ReadRow) -> u16 {
        (**self).read_row(row)
    }
    #[inline(always)]
    fn read_signed(&mut self, row: ReadRow) -> i32 {
        (**self).read_signed(row)
    }
    #[inline(always)]
    fn pop(&mut self, row: Fifo) -> u16 {
        (**self).pop(row)
    }
    #[inline(always)]
    fn read_events(&mut self, row: Events) -> u16 {
        (**self).read_events(row)
    }
    #[inline(always)]
    fn clear_events(&mut self, row: Events, bits: u16) {
        (**self).clear_events(row, bits);
    }
    #[inline(always)]
    fn set_ptr(&mut self, row: Pointer, value: u16) {
        (**self).set_ptr(row, value);
    }
    #[inline(always)]
    fn push(&mut self, row: Stream, value: u16) {
        (**self).push(row, value);
    }
    #[inline(always)]
    fn push_all(&mut self, row: Stream, words: impl Iterator<Item = u16>) {
        (**self).push_all(row, words);
    }
    #[inline(always)]
    fn write_reload(&mut self, key: u16) {
        (**self).write_reload(key);
    }
    #[inline(always)]
    fn read_wide<const N: usize>(&mut self, row: ReadWide<N>) -> u64 {
        (**self).read_wide(row)
    }
}

/// A FIFO burst on the FPGA bus: `buf.len()` pops of the FIFO row `fifo` into `buf` while `during`
/// runs, the transfer ended at return (the fw: one DMA transfer, `during` = the consumer of the
/// previous piece, overlapping it; dma.rs Dma::read_while). `buf` stays borrowed until the transfer
/// ended, so `during` cannot read it. `during` does not run when the start fails.
pub trait Burst {
    type Error;
    fn read_while<R>(
        &mut self,
        fifo: Fifo,
        buf: &mut [u16],
        during: impl FnOnce() -> R,
    ) -> Result<R, Self::Error>;
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;
    use std::vec::Vec;

    #[derive(Default)]
    struct Log(Vec<(char, u8, u16)>);
    impl Bus for Log {
        fn write_raw(&mut self, reg: u8, value: u16) {
            self.0.push(('w', reg, value));
        }
        fn read_raw(&mut self, reg: u8) -> u16 {
            self.0.push(('r', reg, 0xFFFF));
            0xFFFF
        }
    }

    /// A bus that overrides every method of `Bus` and logs which one ran.
    struct Named(Vec<&'static str>);
    impl Bus for Named {
        fn write_raw(&mut self, _: u8, _: u16) {
            self.0.push("write_raw");
        }
        fn read_raw(&mut self, _: u8) -> u16 {
            self.0.push("read_raw");
            0
        }
        fn set(&mut self, _: Setting, _: u16) {
            self.0.push("set");
        }
        fn strobe(&mut self, _: Strobe) {
            self.0.push("strobe");
        }
        fn strobe_word(&mut self, _: Strobe, _: u16) {
            self.0.push("strobe_word");
        }
        fn read_row(&mut self, _: ReadRow) -> u16 {
            self.0.push("read_row");
            0
        }
        fn read_signed(&mut self, _: ReadRow) -> i32 {
            self.0.push("read_signed");
            0
        }
        fn pop(&mut self, _: Fifo) -> u16 {
            self.0.push("pop");
            0
        }
        fn read_events(&mut self, _: Events) -> u16 {
            self.0.push("read_events");
            0
        }
        fn clear_events(&mut self, _: Events, _: u16) {
            self.0.push("clear_events");
        }
        fn set_ptr(&mut self, _: Pointer, _: u16) {
            self.0.push("set_ptr");
        }
        fn push(&mut self, _: Stream, _: u16) {
            self.0.push("push");
        }
        fn write_reload(&mut self, _: u16) {
            self.0.push("write_reload");
        }
        fn push_all(&mut self, _: Stream, _: impl Iterator<Item = u16>) {
            self.0.push("push_all");
        }
        fn read_wide<const N: usize>(&mut self, _: ReadWide<N>) -> u64 {
            self.0.push("read_wide");
            0
        }
    }

    /// Every method of a bus called through `impl Bus for &mut T`.
    fn call_every_method(mut bus: impl Bus) {
        bus.write_raw(addr::STATUS, 0);
        bus.read_raw(addr::STATUS);
        bus.set(FE_CH1, 0);
        bus.strobe(CMD_ARM);
        bus.strobe_word(CMD_ARM, 1);
        bus.read_row(STATUS);
        bus.read_signed(STATUS);
        bus.pop(RECORD_FIFO);
        bus.read_events(EVENTS);
        bus.clear_events(EVENTS, 0);
        bus.set_ptr(SPAN_PTR, 0);
        bus.push(SPAN_DATA, 0);
        bus.push_all(SPAN_DATA, core::iter::empty());
        bus.write_reload(0);
        bus.read_wide(SEG_TIME);
    }

    /// The overrides of a bus are the ones that run when it is lent as `&mut bus`.
    #[test]
    fn a_borrowed_bus_keeps_every_override() {
        let mut lent = Named(Vec::new());
        call_every_method(&mut lent);
        let every = [
            "write_raw",
            "read_raw",
            "set",
            "strobe",
            "strobe_word",
            "read_row",
            "read_signed",
            "pop",
            "read_events",
            "clear_events",
            "set_ptr",
            "push",
            "push_all",
            "write_reload",
            "read_wide",
        ];
        assert_eq!(lent.0, every);
    }

    /// Each kind's method makes the raw accesses of its rows: a wide value low word first, a
    /// ReadWide low row first + mask.
    #[test]
    fn kind_methods_bus_traffic() {
        let mut b = Log::default();
        GEN_PHASE.write(&mut b, 0x0003_0002_0001u64);
        b.strobe(CMD_ARM);
        assert_eq!(b.read_wide(EVENTS_CH1), EVENTS_CH1.mask());
        assert_eq!(b.pop(RECORD_FIFO), 0xFFFF);
        let want = [
            ('w', addr::GEN_PHASE_LO, 1),
            ('w', addr::GEN_PHASE_MID, 2),
            ('w', addr::GEN_PHASE_HI, 3),
            ('w', addr::CMD_ARM, 0),
            ('r', addr::EVENTS_LO_CH1, 0xFFFF),
            ('r', addr::EVENTS_HI_CH1, 0xFFFF),
            ('r', addr::RECORD_FIFO, 0xFFFF),
        ];
        assert_eq!(b.0, want);
    }

    /// The generated N-row read, 3-word write, pairs, image kinds and SPI1 map.
    #[test]
    #[expect(
        clippy::assertions_on_constants,
        reason = "the assertion pins a compile-time layout / table fact next to the code that relies on it; a const assertion would hide it from the test report"
    )]
    fn wide_rows_pairs_and_constants() {
        let mut b = Log::default();
        GEN_PHASE.write(&mut b, 0x0001_2345_6789_ABCDu64);
        assert_eq!(b.read_wide(SEG_TIME), 0xFF_FFFF_FFFF);
        let want = [
            ('w', addr::GEN_PHASE_LO, 0xABCD),
            ('w', addr::GEN_PHASE_MID, 0x6789),
            ('w', addr::GEN_PHASE_HI, 0x2345),
            ('r', addr::SEG_TIME_LO, 0xFFFF),
            ('r', addr::SEG_TIME_MID, 0xFFFF),
            ('r', addr::SEG_TIME_HI, 0xFFFF),
        ];
        assert_eq!(b.0, want);
        assert_eq!(SEG_TIME.rows(), [addr::SEG_TIME_LO, addr::SEG_TIME_MID, addr::SEG_TIME_HI]);
        assert_eq!(OFFSET_CH, [OFFSET_CH1, OFFSET_CH2]);
        assert_eq!(TRIG_MEAN_CH, [TRIG_MEAN_CH1, TRIG_MEAN_CH2]);
        assert_eq!(EVENTS_CH, [EVENTS_CH1, EVENTS_CH2]);
        assert_eq!(
            image_kind::ALL,
            [
                (image_kind::PRODUCT, "product"),
                (image_kind::DEBUG, "debug"),
                (image_kind::UNIT, "unit")
            ]
        );
        assert!(
            image_kind::ALL.iter().all(|k| (1..16).contains(&k.0)),
            "0 = no kind; a mask bit of test_rows::ROWS"
        );
        assert!(
            SLOT_A_END <= RECORD_BASE
                && RECORD_BASE + BLOCK <= RELOAD_SLOT_B
                && RELOAD_SLOT_B < SPI1_SIZE
        );
        assert_eq!(BLOCK % PAGE, 0);
    }

    /// The generated packer: fe_ch fields = the FE_CH1 write slices, values masked to the width.
    #[test]
    fn fe_ch_pack_matches_slices() {
        assert_eq!(fe_ch::pack(3, 1, 1, 7), 0x7F);
        assert_eq!(fe_ch::pack(0xFF, 0, 0, 0), 3);
        assert_eq!(fe_ch::GAIN.get(fe_ch::pack(0, 0, 0, 5)), 5);
        let fields = [fe_ch::COUPLING, fe_ch::ATTEN, fe_ch::BW_LIMIT, fe_ch::GAIN];
        let slices: Vec<Field> = W_SLICES
            .iter()
            .filter(|s| s.0 == addr::FE_CH1)
            .map(|&(_, lsb, width)| Field { lsb, width })
            .collect();
        assert_eq!(slices, fields);
    }
}
