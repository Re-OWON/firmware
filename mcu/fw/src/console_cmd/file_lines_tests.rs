//! Host tests of the real `file_reply` mapping. The expected lines are the exact reply text the
//! host sees.
use super::file_lines::{FileReply, file_reply};
use files::refs::RefQuery;
use files::{FileName, FileResult, Outcome, SaveTail};
use scope_core::refwave::Info;
use scope_core::refwave::Stale;
use scope_core::timebase::Tb;

fn text(r: impl console::ReplyText) -> String {
    let mut line = console::Line::new();
    line.say(r);
    String::from_utf8(line.as_bytes().to_vec()).unwrap()
}

fn save(name: FileName, note: FileResult, ms: u32, tail: SaveTail) -> String {
    text(file_reply(FileReply::Save(&Outcome { note, name, ms, tail })))
}

#[test]
fn save_bytes_lines() {
    assert_eq!(
        save(FileName::Wave(5), FileResult::Busy, 0, SaveTail::Bytes(0)),
        "SAVE WAVE6.CSV Busy ms 0 bytes 0\r\n"
    );
    assert_eq!(
        save(FileName::Wave(1), FileResult::Saved, 30, SaveTail::Bytes(3434)),
        "SAVE WAVE2.CSV Saved ms 30 bytes 3434\r\n"
    );
    assert_eq!(
        save(FileName::Wave(0), FileResult::NoDrive, 20, SaveTail::Bytes(0)),
        "SAVE WAVE1.CSV No drive ms 20 bytes 0\r\n"
    );
    assert_eq!(
        save(FileName::Wave(0), FileResult::NotUsable, 20, SaveTail::Bytes(0)),
        "SAVE WAVE1.CSV Drive not usable ms 20 bytes 0\r\n"
    );
    assert_eq!(
        save(FileName::Wave(7), FileResult::ChannelOff, 0, SaveTail::Bytes(u32::MAX)),
        "SAVE WAVE8.CSV CH off ms 0 bytes 4294967295\r\n"
    );
}

#[test]
fn save_screenshot_lines() {
    assert_eq!(
        save(FileName::Image(6), FileResult::Saved, 490, SaveTail::None),
        "SAVE IMAGE7.BMP Saved ms 490\r\n"
    );
    assert_eq!(
        save(FileName::Image(6), FileResult::WriteError, 490, SaveTail::None),
        "SAVE IMAGE7.BMP Error ms 490\r\n"
    );
    assert_eq!(
        save(FileName::Image(2), FileResult::Busy, 3300, SaveTail::None),
        "SAVE IMAGE3.BMP Busy ms 3300\r\n"
    );
}

fn info(source: u8, range: u8, tb: Tb, probe: u8, crc: u32) -> Result<(Info, u32), Stale> {
    Ok((Info { source, range, tb, probe }, crc))
}

/// One saved reference slot: its number and what the file read gave.
type Slot = (usize, Result<(Info, u32), Stale>);

fn refs(mask: u8, read: usize, filled: &[Slot], err: Option<&'static str>) -> String {
    let mut slots = [Err(Stale::Empty); scope_core::refwave::SLOTS];
    for (i, s) in filled {
        slots[*i] = *s;
    }
    text(file_reply(FileReply::Ref(&RefQuery { mask, slots, read, err })))
}

#[test]
fn ref_all_slots_empty() {
    assert_eq!(refs(0, 4, &[], None), "REF mask 0 R1 - R2 - R3 - R4 -\r\n");
}

#[test]
fn ref_one_saved_slot_shows_source_range_tb_probe_crc() {
    // source is 0 = CH1 in the data; the CRC prints as 8 hex digits
    assert_eq!(
        refs(4, 4, &[(2, info(0, 10, Tb::Us500, 1, 0xab5144bb))], None),
        "REF mask 4 R1 - R2 - R3 CH1 range 10 tb 15 probe 1 crc ab5144bb R4 -\r\n"
    );
    assert_eq!(
        refs(1, 1, &[(0, info(1, 3, Tb::Ns100, 2, 0x1))], None),
        "REF mask 1 R1 CH2 range 3 tb 4 probe 2 crc 00000001\r\n"
    );
}

#[test]
fn ref_all_slots_saved() {
    let all: [Slot; 4] = [
        (0, info(0, 1, Tb::Ns20, 0, 0x11)),
        (1, info(1, 3, Tb::Ns100, 1, 0x22)),
        (2, info(0, 5, Tb::Ns500, 2, 0xdeadbeef)),
        (3, info(1, 7, Tb::Us2, 3, 0xffffffff)),
    ];
    assert_eq!(
        refs(0xf, 4, &all, None),
        "REF mask f R1 CH1 range 1 tb 2 probe 0 crc 00000011 \
         R2 CH2 range 3 tb 4 probe 1 crc 00000022 \
         R3 CH1 range 5 tb 6 probe 2 crc deadbeef R4 CH2 range 7 tb 8 probe 3 crc ffffffff\r\n"
    );
}

#[test]
fn ref_err_after_the_slots_read_and_only_read_slots_are_listed() {
    // refused at the third slot: R1, R2 read, then ERR; a slot beyond `read` is not listed even if
    // the array holds data
    assert_eq!(
        refs(
            4,
            2,
            &[(0, Err(Stale::Empty)), (1, Err(Stale::Empty)), (3, info(0, 1, Tb::Ns10, 1, 1))],
            Some("drive busy")
        ),
        "REF mask 4 R1 - R2 - ERR drive busy\r\n"
    );
    assert_eq!(
        refs(4, 3, &[(2, info(0, 10, Tb::Us500, 1, 0xab5144bb))], Some("drive busy")),
        "REF mask 4 R1 - R2 - R3 CH1 range 10 tb 15 probe 1 crc ab5144bb ERR drive busy\r\n"
    );
    assert_eq!(refs(4, 0, &[], Some("drive busy")), "REF mask 4 ERR drive busy\r\n");
    assert_eq!(refs(4, 0, &[], Some("No drive")), "REF mask 4 ERR No drive\r\n");
    assert_eq!(refs(4, 0, &[], Some("Bad NREF.BIN")), "REF mask 4 ERR Bad NREF.BIN\r\n");
}

#[test]
fn ref_other_format_and_lost_slots_are_named() {
    let slots = [
        (0, Err(Stale::OtherFormat)),
        (1, Err(Stale::Lost)),
        (2, info(0, 10, Tb::Us500, 1, 0xab5144bb)),
    ];
    assert_eq!(
        refs(0, 4, &slots, None),
        "REF mask 0 R1 format R2 lost R3 CH1 range 10 tb 15 probe 1 crc ab5144bb R4 -\r\n"
    );
}
