//! The one result list of a decode: `Entry` = one decoded item of any protocol (12 B), `EntryList`
//! = at most `MAX_ENTRIES` of them, owned by `decode::job::DecodeJob` (one list whichever protocol
//! runs). Sample indices count from the first sample fed, the shown window's first. A live decode
//! fills one half (`LIVE_ENTRIES`) while the other keeps the last finished list (`shown`); a held
//! decode uses all of it (`clear`). `clear_paged` lists the entries page x MAX_ENTRIES onward and
//! counts every entry, so the next page is the same decode again.
//! RAM: `Entry` 12 B, `EntryList` 784 B (test `ram_size`).

/// Most entries of one decode (the result list holds 64 entries).
pub const MAX_ENTRIES: usize = 64;

/// Most entries of one live decode (one half of the list).
pub const LIVE_ENTRIES: usize = MAX_ENTRIES / 2;

/// What an entry is; `Entry::value` per kind. The decoders use these and may add kinds (the view
/// draws the value by kind).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    /// A data word: UART, I2C, SPI, CAN, LIN, DMX512, 1-Wire or Modbus data byte. value = the word.
    Data = 0,
    /// I2C address byte. value = the 7-bit address and the R/W bit as the decoder packs them.
    Address = 1,
    /// I2C START / repeated START, NEC leader (value 0).
    Start = 2,
    /// I2C STOP (value 0).
    Stop = 3,
    /// CAN identifier (11 or 29 bits: value < 2^29) or LIN identifier (6 bits, without the parity
    /// bits).
    Id = 4,
    /// CAN control field. value = DLC | RTR << 4 | IDE << 5 (RTR = remote frame, IDE = 29-bit
    /// identifier).
    Control = 5,
    /// CAN CRC / LIN checksum / CRC byte of a 1-Wire ROM code. value = the received check word.
    Check = 6,
    /// LIN or DMX512 break (value 0).
    Break = 7,
    /// LIN sync byte (value 0x55 when good).
    Sync = 8,
    /// CAN ACK slot. value 1 = acknowledged (a dominant slot), 0 = not (`Fault::NoAck`).
    Ack = 9,
    /// A frame the decoder gives up on: CAN (`Fault::Stuff` / `Form` / `Fd`, spans the offending
    /// bit), NEC or WS2812 (`Fault::Framing`); value 0.
    Error = 10,
    /// DMX512 start code (the byte after the break; value = the code, 0x00 = dimmer data).
    Code = 11,
    /// 1-Wire reset: value 1 = a presence pulse followed, 0 = none (`Fault::NoAck`).
    Reset = 12,
    /// NEC address (value = 8 bits, or 16 for the extended address), DALI address byte, Modbus
    /// station address.
    Device = 13,
    /// NEC command byte (fault `Checksum` = the inverted byte after it does not match), the last
    /// byte of a DALI forward frame, Modbus function code.
    Command = 14,
    /// NEC repeat code (value 0).
    Repeat = 15,
    /// WS2812 LED: value = its number in the frame, 0 to 254, and its colour (`led_value`).
    Led = 16,
    /// WS2812 LED with a white channel: value = its colour 0xRRGGBBWW, which leaves no bits for its
    /// number: the entries of a frame are its LEDs in order.
    LedRgbw = 17,
    /// 1-Wire ROM command. value = its byte, one of `decode::onewire::rom_command`.
    RomCommand = 18,
}

/// The value of a `Kind::Led` entry: the LED's number (0 to 254) in bits 24..31, 255 there = None,
/// and its colour 0xRRGGBB below.
pub(crate) fn led_value(number: Option<u8>, colour: u32) -> u32 {
    u32::from(number.unwrap_or(u8::MAX)) << 24 | colour
}

/// The number and the colour of a `led_value`.
pub(crate) fn led_parts(value: u32) -> (Option<u8>, u32) {
    let [number, ..] = value.to_be_bytes();
    ((number != u8::MAX).then_some(number), value & 0xFF_FFFF)
}

/// The words of one entry kind, `Kind::words`.
pub struct KindWords {
    /// The Type column word.
    pub name: &'static str,
    /// The `DECODE?` token tag.
    pub tag: &'static str,
    /// The token carries the value in hex after the tag.
    pub tag_value: bool,
}

const fn words(name: &'static str, tag: &'static str, tag_value: bool) -> KindWords {
    KindWords { name, tag, tag_value }
}

impl Kind {
    /// The number of the value in the console records (a new variant gets the next free one).
    pub const fn wire_code(self) -> u8 {
        self as u8
    }

    /// The words of this kind.
    pub const fn words(self) -> &'static KindWords {
        match self {
            Kind::Data => const { &words("Data", "D", true) },
            Kind::Address => const { &words("Addr", "A", true) },
            Kind::Start => const { &words("Start", "S", false) },
            Kind::Stop => const { &words("Stop", "P", false) },
            Kind::Id => const { &words("ID", "ID", true) },
            Kind::Control | Kind::RomCommand => const { &words("Ctrl", "C", true) },
            Kind::Check => const { &words("Check", "CK", true) },
            Kind::Break => const { &words("Break", "BRK", false) },
            Kind::Sync => const { &words("Sync", "SYN", true) },
            Kind::Ack => const { &words("Ack", "ACK", true) },
            Kind::Error => const { &words("Error", "ERR", false) },
            Kind::Code => const { &words("Code", "SC", true) },
            Kind::Reset => const { &words("Reset", "RST", true) },
            Kind::Device => const { &words("Dev", "DV", true) },
            Kind::Command => const { &words("Cmd", "CM", true) },
            Kind::Repeat => const { &words("Rep", "REP", false) },
            Kind::Led => const { &words("LED", "LD", true) },
            Kind::LedRgbw => const { &words("LED", "LW", true) },
        }
    }

    /// The Type column word of an entry kind.
    pub const fn name(self) -> &'static str {
        self.words().name
    }
}

/// Why an entry is flagged (drawn red). The decoders may add faults (NAK, CRC / checksum, stuff
/// bit).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Fault {
    None,
    Parity,
    Framing,
    /// SPI or 1-Wire: a word cut short (a clock pause, a reset or an odd pulse); value = the bits
    /// shifted in so far.
    Partial,
    /// I2C: the 9th bit of the byte was high (no acknowledge).
    Nak,
    /// I2C: a START / STOP came inside a byte (value = the bits received so far, LSB = last bit
    /// received).
    Misplaced,
    /// LIN: the sync byte after the break is not 0x55, or missing.
    Sync,
    /// LIN: the protected identifier's parity bits are wrong.
    PidParity,
    /// LIN: the checksum matches neither the classic nor the enhanced sum; NEC: the second command
    /// byte is not the inverse of the first.
    Checksum,
    /// CAN: six equal bits in the stuffed part of the frame.
    Stuff,
    /// CAN, Modbus, 1-Wire ROM code: the received CRC differs from the computed one (on the
    /// `Kind::Check` entry).
    Crc,
    /// CAN: a fixed-form bit has the wrong level (CRC or ACK delimiter dominant); DMX512: the break
    /// or the MAB is shorter than the standard.
    Form,
    /// CAN: nobody acknowledged (the ACK slot is recessive); 1-Wire: no presence pulse.
    NoAck,
    /// CAN: an FD frame (FDF recessive); the frame is not decoded (one entry, then the decoder
    /// waits for idle).
    Fd,
    /// DALI: a frame of another length than 8, 16 or 24 bits.
    Length,
}

impl Fault {
    /// The Error column word of a fault ("" = none).
    pub const fn name(self) -> &'static str {
        match self {
            Fault::None => "",
            Fault::Parity => "Parity",
            Fault::Framing => "Framing",
            Fault::Partial => "Partial",
            Fault::Nak => "NAK",
            Fault::Misplaced => "Misplaced",
            Fault::Sync => "Sync",
            Fault::PidParity => "PID parity",
            Fault::Checksum => "Checksum",
            Fault::Stuff => "Stuff",
            Fault::Crc => "CRC",
            Fault::Form => "Form",
            Fault::NoAck => "No ACK",
            Fault::Fd => "FD frame",
            Fault::Length => "Length",
        }
    }
}

impl Fault {
    /// The fault ladder of a framed byte: `Framing` without its stop bit, else `bad` unless the
    /// protocol check `ok` holds.
    pub const fn of(stop: bool, ok: bool, bad: Fault) -> Fault {
        if !stop {
            Fault::Framing
        } else if !ok {
            bad
        } else {
            Fault::None
        }
    }
}

/// One decoded item: `start` = its first sample, `end()` = its last sample, `value` (up to 32 bits:
/// an RGBW colour) read by `kind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub start: u32,
    pub value: u32,
    /// end - start, saturated: an item longer than 65535 samples (only when its last sample lies
    /// past a 64K record's end, a frame end computed from the bit period) ends at start + 65535;
    /// the plot clips at the window's end anyway.
    len: u16,
    pub kind: Kind,
    pub fault: Fault,
}

const EMPTY: Entry = Entry::new(Kind::Data, 0, 0, 0, Fault::None);

impl Entry {
    /// An entry from `start` to `end` (end >= start; an end before start gives a one-sample entry).
    pub const fn new(kind: Kind, start: u32, end: u32, value: u32, fault: Fault) -> Entry {
        let d = end.saturating_sub(start);
        let len = if d > u16::MAX as u32 { u16::MAX } else { d as u16 };
        Entry { start, value, len, kind, fault }
    }

    /// A UART byte (`Kind::Data`).
    pub const fn uart(start: u32, end: u32, byte: u8, fault: Fault) -> Entry {
        Entry::new(Kind::Data, start, end, byte as u32, fault)
    }

    /// The last sample of the item.
    pub const fn end(&self) -> u32 {
        self.start.saturating_add(self.len as u32)
    }

    /// The value's low byte (a UART / data byte).
    pub const fn byte(&self) -> u8 {
        self.value as u8
    }
}

/// The decode's result list: entries in decode order, at most `MAX_ENTRIES`.
pub struct EntryList {
    list: [Entry; MAX_ENTRIES],
    /// Entries filled from `lo`.
    n: u8,
    /// First index of the part being filled (0 = whole list or the low half, LIVE_ENTRIES = high
    /// half).
    lo: u8,
    /// Entries the part being filled holds (MAX_ENTRIES held, LIVE_ENTRIES live).
    cap: u8,
    /// Entries of the last finished live half (the half at `lo ^ LIVE_ENTRIES`).
    shown: u8,
    /// The bus row's list (with its pre-roll floor) or a page of the event list (`clear_paged`).
    mode: ListMode,
}

/// What an `EntryList` fills.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ListMode {
    /// The bus row's list (the first entries, then cut). `floor` = decoder samples before the
    /// shown window (the held window read's pre-roll, decode::job `Key::preroll`; `set_floor`): an
    /// entry starting earlier is not listed (nor counted), a later one is stored counting from the
    /// window's first sample. `cut` = an entry found no room (`is_cut`), `shown_cut` = the same of
    /// the shown live half.
    Bus { floor: u16, cut: bool, shown_cut: bool },
    /// Event list page `page`; `seen` = entries the paged decode produced so far, all pages
    /// (saturating): the event list total once the decode is done; `faults` = those with a fault,
    /// `next` = the first of them after this page, else the first of the record (only listed ones:
    /// `decode::table::PAGES`).
    Paged { page: u8, seen: u16, faults: u16, next: Option<u16> },
}

impl Default for EntryList {
    fn default() -> Self {
        Self::new()
    }
}

impl ListMode {
    /// An empty bus row list without a pre-roll.
    const BUS: ListMode = ListMode::Bus { floor: 0, cut: false, shown_cut: false };
}

impl EntryList {
    pub const fn new() -> EntryList {
        EntryList {
            list: [EMPTY; MAX_ENTRIES],
            n: 0,
            lo: 0,
            cap: MAX_ENTRIES as u8,
            shown: 0,
            mode: ListMode::BUS,
        }
    }

    /// Empty the list, all MAX_ENTRIES to fill (held; no live half shown; the old entries stay
    /// unread); not paged, no pre-roll (`set_floor`).
    pub fn clear(&mut self) {
        (self.n, self.lo, self.cap, self.shown, self.mode) =
            (0, 0, MAX_ENTRIES as u8, 0, ListMode::BUS);
    }

    /// The decode read starts `floor` samples before the shown window (the held window read's
    /// pre-roll, so a frame stream cut by the window's first sample keeps the framing of the
    /// samples before it): entries starting before it are dropped, the rest count from the window's
    /// first sample. Set after `clear` / `begin_half`. A paged list (the event list reads from its
    /// first sample) keeps none; a floor past 65535 samples (no window starts there: a 64K record's
    /// last sample is 65535) is held at 65535.
    pub fn set_floor(&mut self, floor: u32) {
        if let ListMode::Bus { floor: f, .. } = &mut self.mode {
            *f = floor.min(u32::from(u16::MAX)) as u16;
        }
    }

    /// The pre-roll floor (`set_floor`; 0 when paged).
    fn floor(&self) -> u32 {
        match self.mode {
            ListMode::Bus { floor, .. } => u32::from(floor),
            ListMode::Paged { .. } => 0,
        }
    }

    /// Empty the list for event list page `page` (None = `clear`): the decode keeps entries number
    /// page x MAX_ENTRIES .. + MAX_ENTRIES and counts all of them (`seen`); the list is never
    /// cut.
    pub fn clear_paged(&mut self, page: Option<u8>) {
        self.clear();
        if let Some(page) = page {
            self.mode = ListMode::Paged { page, seen: 0, faults: 0, next: None };
        }
    }

    /// The event list page being listed (None = not paged).
    pub fn page(&self) -> Option<u8> {
        match self.mode {
            ListMode::Paged { page, .. } => Some(page),
            ListMode::Bus { .. } => None,
        }
    }

    /// Entry number of `entries()[0]` (0 when not paged).
    pub fn first_number(&self) -> u16 {
        self.page().map_or(0, |p| u16::from(p) * MAX_ENTRIES as u16)
    }

    /// Entries the paged decode produced so far (0 when not paged).
    pub fn seen(&self) -> u16 {
        match self.mode {
            ListMode::Paged { seen, .. } => seen,
            ListMode::Bus { .. } => 0,
        }
    }

    /// Entries with a fault the paged decode produced so far, on every page (0 when not paged).
    pub fn faults(&self) -> u16 {
        match self.mode {
            ListMode::Paged { faults, .. } => faults,
            ListMode::Bus { .. } => 0,
        }
    }

    /// Number of the first entry with a fault after this page, else of the record's first one (None
    /// = no such entry, or not paged).
    pub fn next_fault(&self) -> Option<u16> {
        match self.mode {
            ListMode::Paged { next, .. } => next,
            ListMode::Bus { .. } => None,
        }
    }

    /// Start filling the live half that is not shown (LIVE_ENTRIES entries); the shown half stays.
    pub fn begin_half(&mut self) {
        if self.cap != LIVE_ENTRIES as u8 {
            (self.lo, self.cap, self.shown, self.mode) = (0, LIVE_ENTRIES as u8, 0, ListMode::BUS);
        }
        self.n = 0;
        if let ListMode::Bus { cut, .. } = &mut self.mode {
            *cut = false;
        }
    }

    /// The filled half becomes the shown one (`shown`); the next `begin_half` fills the other.
    /// True = the shown entries or `shown_cut` changed (false also when not live), so the bus row's
    /// redraw follows the content, not each live decode (a steady signal decodes to the same
    /// entries every 100 ms).
    pub fn publish_half(&mut self) -> bool {
        if self.cap != LIVE_ENTRIES as u8 {
            return false;
        }
        let lo = self.lo as usize;
        let mut same = self.list[lo..lo + self.n as usize] == *self.shown();
        if let ListMode::Bus { cut, shown_cut, .. } = &mut self.mode {
            same &= cut == shown_cut;
            (*shown_cut, *cut) = (*cut, false);
        }
        (self.shown, self.lo, self.n) = (self.n, self.lo ^ LIVE_ENTRIES as u8, 0);
        !same
    }

    /// The last finished live half (empty while none, or after `clear`).
    pub fn shown(&self) -> &[Entry] {
        let at = (self.lo ^ LIVE_ENTRIES as u8) as usize;
        &self.list[at..at + self.shown as usize]
    }

    /// Entries were left out of the shown half (`is_cut` when it was filled).
    pub fn shown_cut(&self) -> bool {
        matches!(self.mode, ListMode::Bus { shown_cut: true, .. })
    }

    /// `push` of `Entry::new` with the same arguments, as one function: a decoder lists an entry in
    /// many places.
    #[inline(never)]
    pub fn add(&mut self, kind: Kind, start: u32, end: u32, value: u32, fault: Fault) -> bool {
        self.push(Entry::new(kind, start, end, value, fault))
    }

    /// Append `e`; false = the list was full (nothing stored, `is_cut` from now on). Paged: `e` is
    /// counted and stored only when its number falls on the page (true either way: the decode goes
    /// on to the record's end).
    pub fn push(&mut self, mut e: Entry) -> bool {
        // a pre-roll entry (before the shown window) is not listed and does not fill the list
        let floor = self.floor();
        if e.start < floor {
            return true;
        }
        e.start -= floor;
        let first = self.first_number();
        let full = self.n >= self.cap;
        match &mut self.mode {
            ListMode::Paged { seen, faults, next, .. } => {
                let at = *seen;
                *seen = seen.saturating_add(1);
                if e.fault != Fault::None {
                    *faults = faults.saturating_add(1);
                    let end = first + MAX_ENTRIES as u16;
                    let listed = at < crate::decode::table::PAGES * MAX_ENTRIES as u16;
                    if listed && next.is_none_or(|n| n < end && at >= end) {
                        *next = Some(at);
                    }
                }
                if at < first || full {
                    return true;
                }
            }
            ListMode::Bus { cut, .. } if full => {
                *cut = true;
                return false;
            }
            ListMode::Bus { .. } => {}
        }
        self.list[(self.lo + self.n) as usize] = e;
        self.n += 1;
        true
    }

    /// The entries filled (held: the list; live: the half being filled).
    pub fn entries(&self) -> &[Entry] {
        &self.list[self.lo as usize..(self.lo + self.n) as usize]
    }

    /// Add `by` to every entry's sample indices (a decode read that started `by` samples into the
    /// window).
    pub fn shift(&mut self, by: u32) {
        for e in &mut self.list[self.lo as usize..(self.lo + self.n) as usize] {
            e.start = e.start.saturating_add(by);
        }
    }

    /// An entry was left out because the list was full: a decoder may stop, the job reads on. A
    /// full list alone does not say so: the record can end with its last entry. Never for a paged
    /// list (every entry of the record is counted).
    pub fn is_cut(&self) -> bool {
        matches!(self.mode, ListMode::Bus { cut: true, .. })
    }
}

// RAM bound, checked for the build target too.
const _: () = assert!(core::mem::size_of::<Entry>() <= 12);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ram_size() {
        assert_eq!(core::mem::size_of::<Entry>(), 12);
        assert_eq!(core::mem::size_of::<EntryList>(), 784);
    }

    /// The word table is in the order of `Kind`: each kind reads its own name and token tag.
    #[test]
    fn kind_words_follow_the_kind_order() {
        let all = [
            (Kind::Data, "Data", "D", true),
            (Kind::Address, "Addr", "A", true),
            (Kind::Start, "Start", "S", false),
            (Kind::Stop, "Stop", "P", false),
            (Kind::Id, "ID", "ID", true),
            (Kind::Control, "Ctrl", "C", true),
            (Kind::Check, "Check", "CK", true),
            (Kind::Break, "Break", "BRK", false),
            (Kind::Sync, "Sync", "SYN", true),
            (Kind::Ack, "Ack", "ACK", true),
            (Kind::Error, "Error", "ERR", false),
            (Kind::Code, "Code", "SC", true),
            (Kind::Reset, "Reset", "RST", true),
            (Kind::Device, "Dev", "DV", true),
            (Kind::Command, "Cmd", "CM", true),
            (Kind::Repeat, "Rep", "REP", false),
            (Kind::Led, "LED", "LD", true),
            (Kind::LedRgbw, "LED", "LW", true),
            (Kind::RomCommand, "Ctrl", "C", true),
        ];
        for (i, (k, name, tag, tag_value)) in all.into_iter().enumerate() {
            assert_eq!(k as usize, i);
            let w = k.words();
            assert_eq!((w.name, w.tag, w.tag_value), (name, tag, tag_value));
        }
    }

    /// A paged list keeps its page's entries, counts all, is never cut; pages concatenate to the
    /// whole.
    #[test]
    fn paged_list_keeps_its_page_and_counts_all() {
        let all: Vec<Entry> =
            (0..150u32).map(|i| Entry::uart(i * 10, i * 10 + 9, i as u8, Fault::None)).collect();
        let mut joined = Vec::new();
        for page in 0..4u8 {
            let mut l = EntryList::new();
            l.clear_paged(Some(page));
            for &e in &all {
                assert!(l.push(e) && !l.is_cut());
            }
            assert_eq!(
                (l.page(), l.seen(), l.first_number()),
                (Some(page), 150, u16::from(page) * 64)
            );
            joined.extend_from_slice(l.entries());
        }
        assert_eq!(joined, all);
        let mut l = EntryList::new();
        l.clear_paged(Some(1));
        l.clear();
        assert_eq!((l.page(), l.seen(), l.first_number()), (None, 0, 0));
    }

    /// An error past the last reachable page is counted, but is no next error: its entry cannot be
    /// listed.
    #[test]
    fn an_error_past_the_last_page_is_counted_not_selected() {
        let limit = u32::from(crate::decode::table::PAGES) * MAX_ENTRIES as u32;
        for (at, next) in [(limit - 1, Some(limit as u16 - 1)), (limit, None)] {
            let mut l = EntryList::new();
            l.clear_paged(Some(0));
            for i in 0..limit + 10 {
                let fault = if i == at { Fault::Framing } else { Fault::None };
                l.push(Entry::uart(i, i, 0, fault));
            }
            assert_eq!((l.faults(), l.next_fault()), (1, next), "error at entry {at}");
        }
    }

    #[test]
    fn entry_fields_and_list() {
        let e = Entry::new(Kind::Id, 10, 300, (1 << 29) - 1, Fault::None);
        assert_eq!((e.start, e.end(), e.value, e.kind), (10, 300, (1 << 29) - 1, Kind::Id));
        assert_eq!(Entry::uart(5, 5 + 70_000, 0x41, Fault::Parity).end(), 5 + 65_535);
        assert_eq!(Entry::uart(9, 3, 0x41, Fault::None).end(), 9);
        let mut l = EntryList::new();
        for i in 0..MAX_ENTRIES as u32 {
            assert!(l.push(Entry::uart(i, i + 1, i as u8, Fault::None)));
        }
        assert!(!l.is_cut() && !l.push(EMPTY) && l.is_cut());
        assert_eq!(l.entries().len(), MAX_ENTRIES);
        assert_eq!(l.entries()[63].byte(), 63);
        l.clear();
        assert!(l.entries().is_empty());
    }
}
