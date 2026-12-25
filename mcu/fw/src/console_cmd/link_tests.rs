//! CMD-34: what a terminal that opens on the CDC port (DTR set) gets (FWHOST harness: the fw's
//! own passes).
use super::host_harness::{Harness, drive_with};

/// A terminal closed in mid-line, then a new terminal sends a new line: the reply holds only that
/// line's answer (before: `ID?` + `ID?` was one line, "ERR unknown command").
#[test]
fn a_terminal_closed_in_mid_line_leaves_no_half_line_for_the_next() {
    let mut h = Harness::boot(drive_with(&[]));
    h.terminal(true);
    h.type_half_line("ID?");
    h.terminal(false);
    h.terminal(true);
    let reply = h.line("ID?");
    assert!(reply.starts_with("ID Re:OWON HDS307S "), "{reply:?}");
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
    assert!(reply.starts_with("ID Re:OWON HDS307S "), "{reply:?}");
}
