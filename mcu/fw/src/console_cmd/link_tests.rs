//! What a terminal that opens on the CDC port (DTR set) gets (FWHOST harness: the fw's own passes).
use super::host_harness::{Harness, drive_with};
use super::queue_reply;
use crate::cdc_tx::TxQueue;
use crate::usbd_model::Handshake;

/// A terminal closed in mid-line, then a new terminal sends a new line: the reply holds only that
/// line's answer (not the broken line and the new one joined: "ERR unknown command").
#[test]
fn a_terminal_closed_in_mid_line_leaves_no_half_line_for_the_next() {
    let mut h = Harness::boot(drive_with(&[]));
    h.terminal(true);
    h.type_half_line("ID?");
    h.terminal(false);
    h.terminal(true);
    let reply = h.line("ID?");
    assert!(reply.starts_with("ID Re:OWON "), "{reply:?}");
    assert_eq!(reply.matches("\r\n").count(), 1, "{reply:?}");
}

/// Replies the closed terminal did not read are not the next terminal's.
#[test]
fn a_terminal_that_opens_gets_no_reply_of_the_one_before() {
    let mut h = Harness::boot(drive_with(&[]));
    h.terminal(true);
    h.terminal(false);
    assert!(h.s.usb.cdc_tx.push(b"OLD\r\n").is_ok());
    h.terminal(true);
    let reply = h.line("ID?");
    assert!(!reply.contains("OLD"), "{reply:?}");
    assert!(reply.starts_with("ID Re:OWON "), "{reply:?}");
}

/// A query whose reply waits for a record belongs to the terminal that asked: closed and opened
/// again, the port gives the next terminal neither that reply nor the lines typed behind the query,
/// and the engine takes the next query.
#[cfg(feature = "debug-cmds")]
#[test]
fn a_terminal_that_opens_gets_no_late_reply_of_a_waiting_query() {
    let mut h = Harness::boot(drive_with(&[]));
    h.terminal(true);
    h.type_half_line(":DATA:WAVE:SCREEN:CH1?\nNOTE?\n");
    assert_eq!(h.s.usb.scpi.owner(), Some(scpi::Transport::Cdc), "the query waits");
    h.terminal(false);
    h.terminal(true);
    let reply = h.line("ID?");
    assert!(reply.starts_with("ID Re:OWON "), "{reply:?}");
    assert_eq!(reply.matches("\r\n").count(), 1, "{reply:?}");
    assert_eq!(h.s.usb.instrument.suspended, app::scpi_tree::Suspended::Idle);
    assert!(h.line("*IDN?").contains("OWON,"));
}

/// The PC reads one serial number, that of the identity area, as `*IDN?` and as the serial string
/// of the USB device (string 3 of `usb-device`: after the maker and the product).
#[test]
fn fwhost_idn_and_the_usb_serial_string_are_the_serial_of_the_identity_area() {
    let mut h = Harness::boot(drive_with(&[]));
    let reply = h.line("*IDN?");
    // "unknown model" here: the image has the table of another board
    let model = crate::acquire::generator::HOST_MODEL.1;
    let start = format!("OWON,{model},12345678,Re:OWON-");
    assert!(reply.starts_with(&start), "{reply:?}");
    assert_eq!(crate::usb::host::get_string(3), Handshake::Ack);
    let mut descriptor = vec![18, 3];
    descriptor.extend("12345678".encode_utf16().flat_map(u16::to_le_bytes));
    // the control endpoint sends packets of 8 bytes
    for packet in descriptor.chunks(8) {
        h.passes(1);
        assert_eq!(crate::usb::host::receive(0), Handshake::Data(packet.to_vec()));
    }
}

/// A reply that finds the queue full is dropped; the next reply is led by the mark.
#[test]
fn a_dropped_reply_leaves_a_mark_the_host_reads() {
    let mut h = Harness::boot(drive_with(&[]));
    assert!(h.s.usb.cdc_tx.push(&[b'.'; 1010]).is_ok());
    let first = h.line("ID?");
    assert_eq!(first, ".".repeat(1010), "the reply of the full queue is dropped");
    let second = h.line("ID?");
    assert!(second.starts_with("ERR reply lost\r\nID Re:OWON "), "{second:?}");
}

/// The queue's own rule: a reply that does not fit is dropped whole; the next one that fits is led
/// by the mark, once; a terminal that opens starts without it.
#[test]
fn queue_reply_marks_a_dropped_reply_once() {
    let mut q = TxQueue::new();
    queue_reply(&mut q, &[b'a'; 1000]);
    queue_reply(&mut q, &[b'b'; 100]); // no room: dropped
    assert_eq!(q.pending().len(), 1000);
    queue_reply(&mut q, b""); // no reply: no mark, no loss
    q.consumed(1000);
    queue_reply(&mut q, b"next\r\n");
    assert_eq!(q.pending(), b"ERR reply lost\r\nnext\r\n");
    q.consumed(q.pending().len());
    queue_reply(&mut q, b"again\r\n");
    assert_eq!(q.pending(), b"again\r\n");
    q.clear();
    queue_reply(&mut q, &[b'a'; 1020]);
    queue_reply(&mut q, &[b'b'; 100]);
    q.clear();
    queue_reply(&mut q, b"x");
    assert_eq!(q.pending(), b"x");
}

/// A console query that waits for its record is answered from its own line, the rest of the message
/// too; the line typed behind it runs after it.
#[cfg(feature = "debug-cmds")]
#[test]
fn a_waiting_query_resumes_with_the_rest_of_its_message() {
    let mut h = Harness::boot(drive_with(&[]));
    h.type_half_line(":DATA:WAVE:SCREEN:CH1?;*IDN?\nNOTE?\n");
    assert_ne!(h.s.usb.instrument.suspended, app::scpi_tree::Suspended::Idle);
    let mut left = 2000;
    while h.s.usb.scpi.busy() {
        assert_ne!(left, 0, "the query did not end");
        left -= 1;
        h.passes(1);
    }
    let reply = h.line("ID?");
    let at = |text: &str| reply.find(text).unwrap_or_else(|| panic!("no {text:?} in {reply:?}"));
    assert!(at("OWON,") < at("NOTE ") && at("NOTE ") < at("ID Re:OWON"), "{reply:?}");
}
