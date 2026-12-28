//! The rows of the rescue's serial port (`crate::load`): the same grammar as the app console, the
//! answers, and a start only of a whole and good image.

use crate::load::{Load, PACKET_BYTES, Port, Row, parse};
use crate::tests::{Flash, zlib};
use console::{Action, Console, RAMLOADW_MAX, RamLoadCmd};
use settings::loader_image::{CRC_AT, Header, LEN, LINK_ADDR, MAX_LEN};
use std::{collections::VecDeque, format, string::String, vec, vec::Vec};

/// Bytes of the test image: no multiple of a row or of a CRC word.
const IMAGE_BYTES: usize = 1021;
pub(crate) const ENTRY: u32 = LEN as u32 + 1;
/// What the RAM holds before the take.
const RAM: u8 = 0xEE;

fn good_header() -> Header {
    Header {
        link_addr: LINK_ADDR,
        entry_offset: ENTRY,
        image_length: IMAGE_BYTES as u32,
        loader_version: 1,
    }
}

/// An image with this header and the CRC that belongs to it.
fn image_with(header: Header) -> Vec<u8> {
    image_of(header, IMAGE_BYTES)
}

/// The same with `bytes` bytes, whatever the header says.
fn image_of(header: Header, bytes: usize) -> Vec<u8> {
    let mut image: Vec<u8> = (0..bytes).map(|at| (at * 7 + at / 256) as u8).collect();
    image[..LEN].copy_from_slice(&header.pack(0));
    let crc = zlib(&image);
    image[..LEN].copy_from_slice(&header.pack(crc));
    image
}

pub(crate) fn image() -> Vec<u8> {
    image_with(good_header())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The rows that bring `image`, as a PC sends them.
pub(crate) fn rows(image: &[u8]) -> Vec<String> {
    let writes = image
        .chunks(RAMLOADW_MAX)
        .enumerate()
        .map(|(at, bytes)| format!("RAMLOADW {:x} {}", at * RAMLOADW_MAX, hex(bytes)));
    [format!("RAMLOAD {}", image.len())].into_iter().chain(writes).collect()
}

/// The PC's end of the port.
#[derive(Default)]
struct Wire {
    to_unit: VecDeque<Vec<u8>>,
    from_unit: Option<String>,
}

impl Port for Wire {
    fn read(&mut self, packet: &mut [u8; PACKET_BYTES]) -> usize {
        let Some(sent) = self.to_unit.pop_front() else { return 0 };
        packet[..sent.len()].copy_from_slice(&sent);
        sent.len()
    }
    fn write(&mut self, packet: &[u8]) -> bool {
        assert!(packet.len() < PACKET_BYTES, "an answer is one short packet");
        if self.from_unit.is_some() {
            return false;
        }
        self.from_unit = Some(String::from_utf8(packet.to_vec()).unwrap());
        true
    }
}

struct Pc<'a> {
    load: Load<'a>,
    wire: Wire,
    chip: Flash,
}

impl<'a> Pc<'a> {
    fn new(ram: &'a mut [u8; MAX_LEN]) -> Self {
        Pc { load: Load::new(ram), wire: Wire::default(), chip: Flash::new() }
    }

    /// Sends `text` in packets of `size` bytes and polls until all of it is used up: the collected
    /// answers without their line ends, and the start address if one was given.
    fn send(&mut self, text: &str, size: usize) -> (Vec<String>, Option<u32>) {
        self.wire.to_unit.extend(text.as_bytes().chunks(size).map(<[u8]>::to_vec));
        let mut answers = vec![];
        // a line and its answer take two polls, a packet without a line end one
        for _ in 0..2 * text.len() + 2 {
            if let Some(entry) = self.load.poll(&mut self.wire, &mut self.chip) {
                return (answers, Some(entry));
            }
            answers.extend(
                self.wire.from_unit.take().map(|a| String::from(a.strip_suffix("\r\n").unwrap())),
            );
        }
        (answers, None)
    }

    /// The one answer to one line.
    fn line(&mut self, line: &str) -> String {
        let (mut answers, start) = self.send(&format!("{line}\n"), PACKET_BYTES);
        assert_eq!((answers.len(), start), (1, None), "{line}: {answers:?}");
        answers.remove(0)
    }

    fn take(&mut self, image: &[u8]) {
        for row in rows(image) {
            let word = row.split(' ').next().unwrap();
            assert_eq!(self.line(&row), format!("{word} ok"));
        }
    }
}

/// A row with its bytes, whichever parser read it. None = refused.
type Fields = Option<(&'static str, u32, Vec<u8>)>;

fn by_console(line: &str) -> Fields {
    let mut console = Console::new();
    assert!(line.bytes().all(|byte| matches!(console.feed(byte), Action::None)));
    match console.feed(b'\n') {
        Action::RamLoad(RamLoadCmd::Begin { len }) => Some(("begin", len, vec![])),
        Action::RamLoad(RamLoadCmd::Write { off, data }) => {
            Some(("write", off, data.decode(&mut [0; RAMLOADW_MAX]).to_vec()))
        }
        Action::RamLoad(RamLoadCmd::Cancel) => Some(("cancel", 0, vec![])),
        Action::RamLoad(RamLoadCmd::Start) => Some(("start", 0, vec![])),
        Action::Reply(_) => None,
        _ => panic!("{line}: another command of the app"),
    }
}

fn by_bootloader(line: &str) -> Fields {
    match parse(&mut line.as_bytes().to_vec())? {
        Row::Begin { len } => Some(("begin", len, vec![])),
        Row::Write { off, bytes } => Some(("write", off, bytes.to_vec())),
        Row::Cancel => Some(("cancel", 0, vec![])),
        Row::Start => Some(("start", 0, vec![])),
    }
}

#[test]
fn the_app_console_and_the_bootloader_read_every_row_the_same() {
    let bytes = |count: usize| "5a".repeat(count);
    let good = [
        "RAMLOAD 0",
        "RAMLOAD 300",
        "RAMLOAD 0000000300",
        "RAMLOAD 4294967295",
        "RAMLOADW 0 00",
        "RAMLOADW 100 00ffA5",
        "RAMLOADW 00000100 Ff",
        "RAMLOADW fFfFfFfF 0123456789abcdefABCDEF",
        &format!("RAMLOADW 0 {}", bytes(RAMLOADW_MAX)),
        &format!("RAMLOADW 12345678 {}", bytes(RAMLOADW_MAX)),
        "RAMLOADX",
        "RAMLOADGO",
    ];
    let refused = [
        "RAMLOAD",
        "RAMLOAD ",
        "RAMLOAD  300",
        "RAMLOAD 300 ",
        "RAMLOAD +300",
        "RAMLOAD -1",
        "RAMLOAD 0x300",
        "RAMLOAD 3a",
        "RAMLOAD 4294967296",
        "RAMLOAD 9999999999",
        "RAMLOAD 00000000300",
        "RAMLOAD 300 1",
        "ramload 300",
        " RAMLOAD 300",
        "RAMLOAD\t300",
        "RAMLOADW",
        "RAMLOADW ",
        "RAMLOADW 100",
        "RAMLOADW 100 ",
        "RAMLOADW  100 00",
        "RAMLOADW 100  00",
        "RAMLOADW 100 00 ",
        "RAMLOADW 100 00 11",
        "RAMLOADW 100 123",
        "RAMLOADW 100 zz",
        "RAMLOADW 100 0g",
        "RAMLOADW 100 +1",
        "RAMLOADW 0x100 00",
        "RAMLOADW 10g 00",
        "RAMLOADW 000000100 00",
        &format!("RAMLOADW 0 {}", bytes(RAMLOADW_MAX + 1)),
        "RAMLOADX ",
        "RAMLOADX 1",
        "RAMLOADGO ",
        "RAMLOADGO 1",
        "RAMLOADG",
        "RAMLOADGOO",
        "NOPE",
    ];
    for line in good {
        assert!(by_console(line).is_some(), "the console refuses {line}");
        assert_eq!(by_bootloader(line), by_console(line), "{line}");
    }
    for line in refused {
        assert_eq!(by_console(line), None, "the console takes {line}");
        assert_eq!(by_bootloader(line), None, "{line}");
    }
}

/// Lines cut anywhere by the packets, several lines in one packet, CR LF and empty lines.
#[test]
fn an_image_lands_at_its_place_and_starts_however_the_packets_cut_it() {
    let image = image();
    let lines: String = rows(&image).iter().map(|row| format!("{row}\r\n\n")).collect();
    for size in [1, 7, 63, PACKET_BYTES] {
        let mut ram = [RAM; MAX_LEN];
        let mut pc = Pc::new(&mut ram);
        let (answers, start) = pc.send(&lines, size);
        assert_eq!(answers[0], "RAMLOAD ok");
        assert!(answers[1..].iter().all(|answer| answer == "RAMLOADW ok"), "{answers:?}");
        assert_eq!((answers.len(), start), (rows(&image).len(), None), "packets of {size}");
        assert_eq!(pc.send("RAMLOADGO\n", size), (vec![], Some(LINK_ADDR + ENTRY)));
        assert!(ram[..image.len()] == image, "packets of {size}");
        assert!(ram[image.len()..].iter().all(|&byte| byte == RAM), "bytes behind the image");
    }
}

#[test]
fn every_refused_row_names_its_reason_and_changes_nothing() {
    let image = image();
    let mut ram = [RAM; MAX_LEN];
    let mut pc = Pc::new(&mut ram);
    assert_eq!(pc.line("RAMLOADW 0 00"), "ERR not started");
    assert_eq!(pc.line("RAMLOAD 0"), "ERR length");
    assert_eq!(pc.line(&format!("RAMLOAD {}", MAX_LEN + 1)), "ERR length");
    let rows = rows(&image);
    for row in &rows[..2] {
        assert!(pc.line(row).ends_with(" ok"));
    }
    assert_eq!(pc.line(&rows[1]), "ERR offset", "a doubled row");
    assert_eq!(pc.line(&rows[3]), "ERR offset", "a missing row");
    assert_eq!(pc.line("NOPE"), "ERR syntax");
    for long in [275, 1000] {
        assert_eq!(pc.line(&"RAMLOADW ".repeat(long)[..long]), "ERR too long");
    }
    for row in &rows[2..] {
        assert_eq!(pc.line(row), "RAMLOADW ok");
    }
    assert_eq!(pc.line(&format!("RAMLOADW {IMAGE_BYTES:x} 00")), "ERR past end");
    assert_eq!(pc.send("RAMLOADGO\n", PACKET_BYTES), (vec![], Some(LINK_ADDR + ENTRY)));
    assert!(ram[..image.len()] == image);
}

#[test]
fn an_image_that_is_not_whole_is_not_started() {
    let mut ram = [RAM; MAX_LEN];
    let mut pc = Pc::new(&mut ram);
    assert_eq!(pc.line("RAMLOADGO"), "ERR incomplete", "no image");
    let rows = rows(&image());
    for row in &rows[..rows.len() - 1] {
        assert!(pc.line(row).ends_with(" ok"));
    }
    assert_eq!(pc.line("RAMLOADGO"), "ERR incomplete", "the last row is missing");
    assert_eq!(pc.line(&rows[rows.len() - 1]), "RAMLOADW ok");
    assert_eq!(pc.line("RAMLOADX"), "RAMLOADX ok");
    assert_eq!(pc.line("RAMLOADGO"), "ERR incomplete", "cancelled");
    pc.take(&image());
    pc.load.unplugged();
    assert_eq!(pc.line("RAMLOADGO"), "ERR incomplete", "the cable was out");
}

/// The half line and the answer nobody collected are gone too: the next PC starts afresh.
#[test]
fn nothing_of_the_pc_before_is_left_after_an_unplug() {
    let mut ram = [RAM; MAX_LEN];
    let mut pc = Pc::new(&mut ram);
    pc.wire.to_unit.extend([b"NOPE\nRAMLOAD 3".to_vec(), b"00".to_vec()]);
    pc.load.poll(&mut pc.wire, &mut pc.chip);
    pc.wire.to_unit.clear(); // the endpoint of the bus reset is empty
    pc.load.unplugged();
    assert_eq!(pc.send("RAMLOADX\n", PACKET_BYTES), (vec!["RAMLOADX ok".into()], None));
    pc.wire.to_unit.push_back(b"RAMLO".to_vec());
    pc.load.poll(&mut pc.wire, &mut pc.chip);
    pc.load.unplugged();
    assert_eq!(pc.line("RAMLOAD 300"), "RAMLOAD ok");
}

#[test]
fn a_bad_header_is_not_started() {
    let mut other_word = image();
    other_word[0] ^= 1;
    let cases = [
        ("ERR header", other_word),
        ("ERR link addr", image_with(Header { link_addr: LINK_ADDR + 4, ..good_header() })),
        ("ERR length", image_with(Header { image_length: 1020, ..good_header() })),
        ("ERR entry", image_with(Header { entry_offset: ENTRY - 1, ..good_header() })),
        ("ERR entry", image_with(Header { entry_offset: 1021, ..good_header() })),
    ];
    for (reason, image) in cases {
        let mut ram = [RAM; MAX_LEN];
        let mut pc = Pc::new(&mut ram);
        pc.take(&image);
        assert_eq!(pc.line("RAMLOADGO"), reason);
    }
}

#[test]
fn one_flipped_byte_of_the_image_is_not_started() {
    let good = image();
    for at in 0..good.len() {
        let mut image = good.clone();
        image[at] ^= 0x10;
        let mut ram = [RAM; MAX_LEN];
        let mut pc = Pc::new(&mut ram);
        pc.take(&image);
        let answer = pc.line("RAMLOADGO");
        if at >= CRC_AT {
            assert_eq!(answer, "ERR crc", "byte {at}");
        }
        // the header bytes before it have their own reasons; `line` refuses a start of any
    }
}

/// Lengths at the top of the region and with every tail of a CRC word; the RAM behind a shorter
/// image keeps what it held.
#[test]
fn an_image_of_any_length_up_to_the_region_is_taken_and_started() {
    for length in [MAX_LEN, MAX_LEN - 1, MAX_LEN - 2, MAX_LEN - 3, MAX_LEN - 4] {
        let header = Header { image_length: length as u32, ..good_header() };
        let image = image_of(header, length);
        let mut ram = [RAM; MAX_LEN];
        let mut pc = Pc::new(&mut ram);
        pc.take(&image);
        let started = (vec![], Some(LINK_ADDR + ENTRY));
        assert_eq!(pc.send("RAMLOADGO\n", PACKET_BYTES), started, "{length} bytes");
        assert!(ram[..length] == image, "{length} bytes");
        assert!(ram[length..].iter().all(|&byte| byte == RAM), "behind {length} bytes");
    }
}
