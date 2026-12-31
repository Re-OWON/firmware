//! A read of the PC over USBTMC that timed out, then the next one (FWHOST harness: the fw's own
//! passes). The PC asks for the packet right behind its request, long before the next pass: what
//! the endpoint holds at that moment is what the PC gets. A fault here is a lost answer: the Linux
//! driver refuses a reply under the bTag of the read it gave up.
use super::host_harness::{Harness, drive_with};
use crate::usb;
use crate::usbd_model::Handshake;

/// The USBTMC interface's bulk endpoint, IN and OUT (the first class of `init_usb`).
const ENDPOINT: usize = 1;
/// Bytes of the Bulk header (USBTMC 1.0 table 1).
const HEADER: usize = 12;
/// Passes the PC waits for an answer.
const PASSES_MAX: u32 = 2_000;

/// `text` as a complete program message (USBTMC 1.0 table 3).
fn message(tag: u8, text: &str) -> Vec<u8> {
    let mut packet = Vec::from([1, tag, !tag, 0, text.len() as u8, 0, 0, 0, 1, 0, 0, 0]);
    packet.extend(text.bytes());
    packet.resize(packet.len().next_multiple_of(4), 0);
    packet
}

/// The request of a read of at most 512 bytes (USBTMC 1.0 table 4).
fn request(tag: u8) -> [u8; HEADER] {
    [2, tag, !tag, 0, 0, 2, 0, 0, 0, 0, 0, 0]
}

/// The PC reads one transfer to its end: it must come under `tag`; its data.
fn read(h: &mut Harness, tag: u8) -> Vec<u8> {
    let mut transfer = Vec::new();
    for _ in 0..PASSES_MAX {
        if let Handshake::Data(packet) = usb::host::receive(ENDPOINT) {
            transfer.extend(&packet);
            if packet.len() < 64 {
                assert_eq!(transfer[..4], [2, tag, !tag, 0], "header of the reply");
                let length = u32::from_le_bytes(transfer[4..8].try_into().unwrap()) as usize;
                return transfer[HEADER..HEADER + length].to_vec();
            }
        }
        h.passes(1);
    }
    panic!("no reply under bTag {tag}");
}

/// The answer was complete and its packet loaded when the PC gave the first read up.
#[test]
fn fwhost_a_second_read_gets_the_answer_the_first_one_left() {
    let mut h = Harness::boot(drive_with(&[]));
    let console = h.line("*IDN?");
    assert_eq!(usb::host::send(ENDPOINT, &message(1, "*IDN?\n")), Handshake::Ack);
    h.passes(1);
    assert_eq!(usb::host::send(ENDPOINT, &request(2)), Handshake::Ack);
    h.passes(3);
    assert_eq!(usb::host::send(ENDPOINT, &request(3)), Handshake::Ack);
    assert_eq!(usb::host::receive(ENDPOINT), Handshake::Nak, "before the next pass");
    let reply = read(&mut h, 3);
    assert_eq!(String::from_utf8(reply).unwrap().trim(), console.trim());
}

/// The second read is given up too, with an abort: the PC hears that this transfer ends, not the
/// tag of the one before, and nothing of the old answer comes.
#[test]
fn fwhost_a_second_read_can_be_aborted_at_once() {
    const SUCCESS: u8 = 1;
    let mut h = Harness::boot(drive_with(&[]));
    h.line("*IDN?"); // attaches the PC
    assert_eq!(usb::host::send(ENDPOINT, &message(1, "*IDN?\n")), Handshake::Ack);
    h.passes(1);
    assert_eq!(usb::host::send(ENDPOINT, &request(2)), Handshake::Ack);
    h.passes(3);
    assert_eq!(usb::host::send(ENDPOINT, &request(3)), Handshake::Ack);
    assert_eq!(usb::host::abort_bulk_in(ENDPOINT, 3), Handshake::Ack);
    h.passes(1);
    assert_eq!(usb::host::receive(0), Handshake::Data(vec![SUCCESS, 3]));
    h.passes(3);
    assert_eq!(usb::host::receive(ENDPOINT), Handshake::Nak);
}

/// Both reads were asked for while the query still waited for its record.
#[cfg(feature = "debug-cmds")]
#[test]
fn fwhost_a_second_read_during_the_query_gets_its_answer() {
    let mut h = Harness::boot(drive_with(&[]));
    h.line("*IDN?"); // attaches the PC
    let query = message(1, ":DATA:WAVE:SCREEN:CH1?;*IDN?\n");
    assert_eq!(usb::host::send(ENDPOINT, &query), Handshake::Ack);
    h.passes(1);
    assert!(h.s.usb.scpi.busy(), "the query waits");
    assert_eq!(usb::host::send(ENDPOINT, &request(2)), Handshake::Ack);
    let mut left = PASSES_MAX;
    while usb::host::send(ENDPOINT, &request(3)) != Handshake::Ack {
        assert_ne!(left, 0, "the query did not end");
        left -= 1;
        h.passes(1);
    }
    assert_eq!(usb::host::receive(ENDPOINT), Handshake::Nak, "before the next pass");
    let reply = read(&mut h, 3);
    assert!(String::from_utf8_lossy(&reply).contains("OWON,"), "{reply:?}");
}
