//! Host tests: `cargo test -p usbtmc --target x86_64-unknown-linux-gnu` (mcu/). The host side
//! follows the Linux usbtmc driver: DEV_DEP_MSG_OUT with alignment, REQUEST_DEV_DEP_MSG_IN, reads
//! until a short packet, again until EOM.

use super::*;
use std::vec::Vec;

#[path = "../../testdata/garbage.rs"]
mod garbage;

type T = Tmc<128, 300>;

fn out_transfer(tag: u8, data: &[u8], eom: bool) -> Vec<Vec<u8>> {
    let mut w = std::vec![DEV_DEP_MSG_OUT, tag, !tag, 0];
    w.extend_from_slice(&(data.len() as u32).to_le_bytes());
    w.extend_from_slice(&[u8::from(eom), 0, 0, 0]);
    w.extend_from_slice(data);
    while w.len() % 4 != 0 {
        w.push(0);
    }
    packets(&w)
}

fn packets(w: &[u8]) -> Vec<Vec<u8>> {
    let mut p: Vec<Vec<u8>> = w.chunks(PACKET).map(|c| c.to_vec()).collect();
    if w.len().is_multiple_of(PACKET) {
        p.push(Vec::new()); // host sends a ZLP after a full last packet
    }
    p
}

fn request(tag: u8, size: u32) -> Vec<u8> {
    let mut w = std::vec![REQUEST_DEV_DEP_MSG_IN, tag, !tag, 0];
    w.extend_from_slice(&size.to_le_bytes());
    w.extend_from_slice(&[0, 0, 0, 0]);
    w
}

/// The end of a run whose writes all fitted (`fitted`) or not: then the glue replaces the reply by
/// the empty line (fw/src/tmc.rs `Reply::overflowed`).
fn ended(sink: &mut Sink<'_>, fitted: bool) -> MessageRun {
    if !fitted {
        sink.clear();
        sink.write(b"\n").unwrap();
    }
    MessageRun::Complete
}

/// A run that suspends after a write that must fit.
fn held(written: Result<(), Full>) -> MessageRun {
    written.unwrap();
    MessageRun::Suspended
}

/// Device main loop for one message: echo-style "engine" (a message `Q<n>` answers n bytes 'a'..,
/// else nothing). Runs through `respond` (the fw path); the begin_response/write path is covered by
/// the -410 test.
fn execute(t: &mut T) {
    t.respond(|msg, sink| {
        if let Some(n) = msg.strip_prefix(b"Q") {
            let n: usize = std::str::from_utf8(n).unwrap().trim().parse().unwrap();
            let fitted = (0..n).all(|i| sink.write(&[b'a' + (i % 26) as u8]).is_ok());
            ended(sink, fitted)
        } else {
            MessageRun::Complete
        }
    });
}

fn send<const I: usize, const O: usize>(t: &mut Tmc<I, O>, pkts: Vec<Vec<u8>>) {
    for p in pkts {
        assert_eq!(t.bulk_out(&p), OutResult::Ok);
    }
}

/// Reads one Bulk-IN transfer: returns (tag, eom, data, packet lengths).
fn read_transfer(t: &mut T) -> (u8, bool, Vec<u8>, Vec<usize>) {
    let mut wire = Vec::new();
    let mut lens = Vec::new();
    let mut buf = [0u8; PACKET];
    loop {
        let n = t.in_packet(&mut buf).expect("transfer armed");
        // the same packet again until in_sent
        let mut again = [0u8; PACKET];
        assert_eq!(t.in_packet(&mut again), Some(n));
        assert_eq!(buf[..n], again[..n]);
        t.in_sent();
        wire.extend_from_slice(&buf[..n]);
        lens.push(n);
        if n < PACKET {
            break;
        }
    }
    assert_eq!(wire[0], DEV_DEP_MSG_IN);
    assert_eq!(wire[1], !wire[2]);
    let n = u32::from_le_bytes([wire[4], wire[5], wire[6], wire[7]]) as usize;
    assert_eq!(wire.len(), (12 + n + 3) & !3, "header + data + alignment (the ZLP adds nothing)");
    // USBTMC 3.3: a transfer whose total length is a multiple of the packet size ends with a ZLP
    assert_eq!(
        lens.last() == Some(&0),
        wire.len() % PACKET == 0,
        "ZLP exactly after a full last packet"
    );
    assert!(wire[12 + n..].iter().all(|&b| b == 0));
    (wire[1], wire[8] & 1 != 0, wire[12..12 + n].to_vec(), lens)
}

fn query(t: &mut T, tag: u8, msg: &[u8], size: u32) -> Vec<u8> {
    send(t, out_transfer(tag, msg, true));
    execute(t);
    let mut data = Vec::new();
    let mut tag = tag;
    loop {
        tag = tag.wrapping_add(1).max(1);
        assert_eq!(t.bulk_out(&request(tag, size)), OutResult::Ok);
        let (rtag, eom, d, _) = read_transfer(t);
        assert_eq!(rtag, tag);
        data.extend_from_slice(&d);
        if eom {
            return data;
        }
    }
}

/// Reads the reply of the executed message with one REQUEST_DEV_DEP_MSG_IN (bTag `tag`).
fn query_reply(t: &mut T, tag: u8) -> Vec<u8> {
    assert_eq!(t.bulk_out(&request(tag, 4096)), OutResult::Ok);
    let (rtag, eom, data, _) = read_transfer(t);
    assert_eq!((rtag, eom), (tag, true));
    data
}

fn expected(n: usize) -> Vec<u8> {
    (0..n).map(|i| b'a' + (i % 26) as u8).collect()
}

#[test]
fn simple_query() {
    let mut t = T::new();
    assert_eq!(query(&mut t, 1, b"Q5\n", 4096), expected(5));
    assert!(!t.message_available());
    assert!(!t.take_unterminated());
    let mut buf = [0u8; PACKET];
    assert_eq!(t.in_packet(&mut buf), None, "nothing armed after EOM");
}

#[test]
fn every_length_round_trips_and_never_ends_on_a_full_packet() {
    for n in 0..=300 {
        for size in [4096u32, 1, 7, 52, 53, 64, 100] {
            let mut t = T::new();
            let got = query(&mut t, 9, std::format!("Q{n}").as_bytes(), size);
            if n == 0 {
                assert!(t.take_unterminated(), "n=0: empty EOM reply + -420");
            }
            assert_eq!(got, expected(n), "n={n} size={size}");
        }
    }
}

#[test]
fn transfer_size_limits_and_eom() {
    let mut t = T::new();
    send(&mut t, out_transfer(1, b"Q100", true));
    execute(&mut t);
    assert!(t.message_available());
    t.bulk_out(&request(2, 30));
    let (_, eom, d, _) = read_transfer(&mut t);
    assert!(!eom);
    assert_eq!(d, expected(30));
    t.bulk_out(&request(3, 1000));
    let (_, eom, d, lens) = read_transfer(&mut t);
    assert!(eom);
    assert_eq!(d, expected(100)[30..]);
    assert_eq!(lens, [64, 20]);
}

/// Data lengths 49..52 make 64 wire bytes (header + data + alignment). They leave as ONE transfer
/// with EOM=1 (header and data not split into a second transfer), a full packet followed by a ZLP;
/// every other length is unchanged (short last packet).
#[test]
fn full_packet_boundary_one_transfer_eom_zlp() {
    // (data length, packet lengths of the one transfer)
    let cases: [(usize, &[usize]); 9] = [
        (48, &[60]),
        (49, &[64, 0]),
        (50, &[64, 0]),
        (51, &[64, 0]),
        (52, &[64, 0]),
        (53, &[64, 4]),
        (64, &[64, 12]),
        (116, &[64, 64, 0]), // 128 wire bytes
        (128, &[64, 64, 12]),
    ];
    for (n, want_lens) in cases {
        let mut t = T::new();
        send(&mut t, out_transfer(1, std::format!("Q{n}").as_bytes(), true));
        execute(&mut t);
        t.bulk_out(&request(2, 4096));
        let (tag, eom, d, lens) = read_transfer(&mut t);
        assert_eq!(tag, 2, "n={n}");
        assert!(eom, "n={n}: EOM in the one transfer");
        assert_eq!(d, expected(n), "n={n}");
        assert_eq!(lens, want_lens, "n={n}");
        let mut buf = [0u8; PACKET];
        assert_eq!(t.in_packet(&mut buf), None, "n={n}: nothing after the ZLP / short packet");
        assert!(!t.message_available(), "n={n}");
        assert_eq!(query(&mut t, 7, b"Q3", 4096), expected(3), "n={n}: next query clean");
    }
}

/// A TransferSize-limited transfer that ends on a full packet also gets its ZLP (EOM stays clear).
#[test]
fn limited_transfer_on_full_packet_gets_zlp() {
    let mut t = T::new();
    send(&mut t, out_transfer(1, b"Q100", true));
    execute(&mut t);
    t.bulk_out(&request(2, 52));
    let (_, eom, d, lens) = read_transfer(&mut t);
    assert!(!eom);
    assert_eq!(d, expected(52));
    assert_eq!(lens, [64, 0]);
    t.bulk_out(&request(3, 4096));
    let (_, eom, d, _) = read_transfer(&mut t);
    assert!(eom);
    assert_eq!(d, expected(100)[52..]);
}

#[test]
fn multi_packet_and_multi_transfer_out() {
    let mut t = T::new();
    // 100-byte message in one transfer (2 packets), then a message split over two transfers (EOM
    // only on the last)
    let mut msg = std::vec![b'Q', b'3'];
    msg.extend(core::iter::repeat_n(b' ', 98));
    assert_eq!(query(&mut t, 1, &msg, 4096), expected(3));
    send(&mut t, out_transfer(5, b"Q", false));
    assert!(t.message().is_none());
    send(&mut t, out_transfer(6, b"7", true));
    assert_eq!(t.message(), Some(&b"Q7"[..]));
    execute(&mut t);
    t.bulk_out(&request(7, 64));
    assert_eq!(read_transfer(&mut t).2, expected(7));
    // a 52-byte message = exactly 64 wire bytes: the host's ZLP is accepted
    let mut msg = std::vec![b'Q', b'1'];
    msg.extend(core::iter::repeat_n(b' ', 50));
    assert_eq!(query(&mut t, 8, &msg, 4096), expected(1));
}

#[test]
fn alignment_bytes_may_be_missing() {
    let mut t = T::new();
    let mut p = out_transfer(1, b"Q3", true).remove(0);
    p.truncate(12 + 2);
    assert_eq!(t.bulk_out(&p), OutResult::Ok);
    assert_eq!(t.message(), Some(&b"Q3"[..]));
}

/// Every message length around one and two packets, with its alignment bytes and without them: the
/// message is complete with the packet of its last data byte and the next header is read as one.
#[test]
fn alignment_bytes_never_reach_the_next_packet() {
    let msg = expected(120);
    for n in 0..=msg.len() {
        for aligned in [true, false] {
            let mut wire: Vec<u8> = out_transfer(1, &msg[..n], true).concat();
            if !aligned {
                wire.truncate(HEADER + n);
            }
            let mut t = T::new();
            send(&mut t, packets(&wire));
            assert_eq!(t.message(), Some(&msg[..n]), "n={n} aligned={aligned}");
            assert_eq!(t.bulk_out(&request(2, 4096)), OutResult::Ok, "n={n} aligned={aligned}");
        }
    }
}

#[test]
fn protocol_errors_stall() {
    let mut t = T::new();
    let mut p = out_transfer(1, b"Q3", true).remove(0);
    p[2] = 0; // bTagInverse wrong
    assert_eq!(t.bulk_out(&p), OutResult::Stall);
    let mut p = out_transfer(1, b"Q3", true).remove(0);
    p[1] = 0;
    p[2] = 0xff; // bTag 0 not allowed
    assert_eq!(t.bulk_out(&p), OutResult::Stall);
    assert_eq!(t.bulk_out(&[1, 2, 3]), OutResult::Stall, "short header");
    let mut p = request(4, 10);
    p[0] = 128; // USB488 TRIGGER: DT0
    assert_eq!(t.bulk_out(&p), OutResult::Stall);
    p[0] = 126; // vendor specific
    assert_eq!(t.bulk_out(&p), OutResult::Stall);
    // a transfer that ends before TransferSize is dropped
    let mut p = out_transfer(1, &[b' '; 80], true).remove(0);
    p.truncate(40);
    assert_eq!(t.bulk_out(&p), OutResult::Stall);
    assert!(t.message().is_none());
    // and the next message works
    assert_eq!(query(&mut t, 2, b"Q2", 4096), expected(2));
}

/// The first transfer of a message (no EOM) followed by a bad header: the started message goes with
/// the refused transfer, the next command is executed alone.
#[test]
fn bad_header_drops_the_started_message() {
    let mut bad_tag = out_transfer(2, b"Q3", true).remove(0);
    bad_tag[2] = 0;
    let mut bad_id = request(2, 10);
    bad_id[0] = 126;
    let short: &[u8] = &[1, 2, 3];
    for started in [&b"*IDN?;"[..], &[b'x'; 200]] {
        for refused in [&bad_tag[..], &bad_id, short] {
            let mut t = T::new();
            send(&mut t, out_transfer(1, started, false));
            assert_eq!(t.bulk_out(refused), OutResult::Stall);
            send(&mut t, out_transfer(3, b"Q2", true));
            assert_eq!(t.message(), Some(&b"Q2"[..]));
            execute(&mut t);
            assert_eq!(query_reply(&mut t, 4), expected(2));
        }
    }
}

/// A bad header while a flushed response is read refuses that transfer only: the message that
/// produces the response keeps its text and runs on.
#[test]
fn bad_header_keeps_the_flushing_message() {
    let mut t = T::new();
    send(&mut t, out_transfer(1, b"Q3", true));
    assert_eq!(t.respond(|_, sink| held(sink.write(b"ab"))), MessageStart::Started);
    t.flush();
    assert_eq!(t.bulk_out(&[1, 2, 3]), OutResult::Stall);
    assert!(t.resume(|message, sink| {
        assert_eq!(message, b"Q3");
        let fitted = sink.write(b"c").is_ok();
        ended(sink, fitted)
    }));
    t.bulk_out(&request(2, 4096));
    assert_eq!(read_transfer(&mut t).2, b"abc");
}

#[test]
fn input_overrun() {
    let mut t = T::new();
    let big = [b'x'; 200];
    send(&mut t, out_transfer(1, &big, true));
    assert!(t.message().is_none());
    assert!(t.take_overrun());
    assert!(!t.take_overrun());
    assert!(t.can_receive());
    assert_eq!(query(&mut t, 2, b"Q2", 4096), expected(2));
}

#[test]
fn an_overflowed_reply_is_the_empty_line() {
    let mut t = T::new();
    send(&mut t, out_transfer(1, b"Q301", true));
    execute(&mut t);
    t.bulk_out(&request(2, 4096));
    let (_, eom, d, _) = read_transfer(&mut t);
    assert_eq!((eom, d), (true, b"\n".to_vec()));
}

/// The flushed part is on its way when the resumed run overflows: the host gets that part whole,
/// then the empty line as the end of the message.
#[test]
fn an_overflow_during_a_flushed_transfer_keeps_the_transfer() {
    let mut t = T::new();
    send(&mut t, out_transfer(1, b"Q400", true));
    t.respond(|_, sink| held(sink.write(&[b'x'; 200])));
    t.flush();
    t.bulk_out(&request(2, 4096));
    let mut buf = [0u8; PACKET];
    assert_eq!(t.in_packet(&mut buf), Some(PACKET));
    t.in_sent();
    assert!(t.resume(|_, sink| {
        let fitted = sink.write(&[b'y'; 50]).is_ok() && sink.write(&[b'y'; 200]).is_ok();
        assert!(!fitted);
        ended(sink, fitted)
    }));
    let mut rest = Vec::new();
    while rest.len() < 200 - (PACKET - HEADER) {
        let n = t.in_packet(&mut buf).unwrap();
        t.in_sent();
        rest.extend_from_slice(&buf[..n]);
    }
    assert_eq!(rest, [b'x'; 200 - (PACKET - HEADER)]);
    t.bulk_out(&request(3, 4096));
    let (_, eom, d, _) = read_transfer(&mut t);
    assert_eq!((eom, d), (true, b"\n".to_vec()));
    assert!(!t.take_unterminated());
}

#[test]
fn request_waits_for_execution() {
    let mut t = T::new();
    send(&mut t, out_transfer(1, b"Q3", true));
    assert!(!t.can_receive());
    t.bulk_out(&request(2, 4096));
    let mut buf = [0u8; PACKET];
    assert_eq!(t.in_packet(&mut buf), None, "not before execution");
    execute(&mut t);
    assert!(t.can_receive());
    assert_eq!(read_transfer(&mut t).2, expected(3));
}

#[test]
fn unread_response_interrupted() {
    let mut t = T::new();
    send(&mut t, out_transfer(1, b"Q3", true));
    execute(&mut t);
    send(&mut t, out_transfer(2, b"Q4", true));
    let _ = t.message().unwrap();
    assert!(t.begin_response(), "-410");
    t.write(b"abcd").unwrap();
    t.drop_message();
    t.bulk_out(&request(3, 4096));
    assert_eq!(read_transfer(&mut t).2, b"abcd");
}

#[test]
fn abort_bulk_in_mid_transfer() {
    let mut t = T::new();
    let mut c = [0u8; CONTROL_REPLY_MAX];
    assert_eq!(t.control_in(INITIATE_ABORT_BULK_IN, 5, Target::BulkIn, false, &mut c), Some(2));
    assert_eq!(c[0], STATUS_FAILED, "nothing in progress");
    send(&mut t, out_transfer(1, b"Q200", true));
    execute(&mut t);
    t.bulk_out(&request(2, 4096));
    let mut buf = [0u8; PACKET];
    assert_eq!(t.in_packet(&mut buf), Some(64));
    t.in_sent();
    t.control_in(INITIATE_ABORT_BULK_IN, 3, Target::BulkIn, false, &mut c);
    assert_eq!(c[..2], [STATUS_TRANSFER_NOT_IN_PROGRESS, 2]);
    t.control_in(INITIATE_ABORT_BULK_IN, 2, Target::BulkIn, false, &mut c);
    assert_eq!(c[..2], [STATUS_SUCCESS, 2]);
    // the full packet still in the FIFO (host drains it), then the ZLP (the endpoint takes it after
    // the drain)
    t.control_in(CHECK_ABORT_BULK_IN_STATUS, 0, Target::BulkIn, true, &mut c);
    assert_eq!(c[..2], [STATUS_PENDING, 1]);
    t.control_in(CHECK_ABORT_BULK_IN_STATUS, 0, Target::BulkIn, false, &mut c);
    assert_eq!(c[..2], [STATUS_PENDING, 1], "drained, the ZLP still due");
    assert_eq!(t.in_packet(&mut buf), Some(0), "ZLP ends the aborted transfer");
    t.in_sent();
    t.control_in(CHECK_ABORT_BULK_IN_STATUS, 0, Target::BulkIn, true, &mut c);
    assert_eq!(c[..2], [STATUS_PENDING, 1], "the ZLP waits in the FIFO");
    assert_eq!(t.control_in(CHECK_ABORT_BULK_IN_STATUS, 0, Target::BulkIn, false, &mut c), Some(8));
    assert_eq!(c[0], STATUS_SUCCESS);
    assert_eq!(u32::from_le_bytes([c[4], c[5], c[6], c[7]]), 52);
    assert_eq!(t.in_packet(&mut buf), None);
    assert!(!t.message_available());
    assert_eq!(query(&mut t, 7, b"Q2", 4096), expected(2));
}

#[test]
fn abort_bulk_out_mid_transfer() {
    let mut t = T::new();
    let mut c = [0u8; CONTROL_REPLY_MAX];
    let p = out_transfer(4, &[b' '; 100], true);
    t.bulk_out(&p[0]);
    t.control_in(INITIATE_ABORT_BULK_OUT, 9, Target::BulkOut, false, &mut c);
    assert_eq!(c[..2], [STATUS_TRANSFER_NOT_IN_PROGRESS, 4]);
    t.control_in(INITIATE_ABORT_BULK_OUT, 4, Target::BulkOut, false, &mut c);
    assert_eq!(c[..2], [STATUS_SUCCESS, 4]);
    assert_eq!(
        t.control_in(CHECK_ABORT_BULK_OUT_STATUS, 0, Target::BulkOut, false, &mut c),
        Some(8)
    );
    assert_eq!(c[0], STATUS_SUCCESS);
    assert_eq!(u32::from_le_bytes([c[4], c[5], c[6], c[7]]), 52);
    t.control_in(INITIATE_ABORT_BULK_OUT, 4, Target::BulkOut, false, &mut c);
    assert_eq!(c[0], STATUS_FAILED);
    assert_eq!(query(&mut t, 5, b"Q2", 4096), expected(2));
}

#[test]
fn clear() {
    let mut t = T::new();
    let mut c = [0u8; CONTROL_REPLY_MAX];
    send(&mut t, out_transfer(1, b"Q200", true));
    execute(&mut t);
    t.bulk_out(&request(2, 4096));
    let mut buf = [0u8; PACKET];
    t.in_packet(&mut buf);
    t.in_sent();
    assert_eq!(t.control_in(INITIATE_CLEAR, 0, Target::Interface, false, &mut c), Some(1));
    assert_eq!(c[0], STATUS_SUCCESS);
    assert!(t.take_cleared());
    t.control_in(CHECK_CLEAR_STATUS, 0, Target::Interface, false, &mut c);
    assert_eq!(c[..2], [STATUS_PENDING, 1]);
    assert_eq!(t.in_packet(&mut buf), Some(0));
    t.in_sent();
    t.control_in(CHECK_CLEAR_STATUS, 0, Target::Interface, false, &mut c);
    assert_eq!(c[..2], [STATUS_SUCCESS, 0]);
    assert!(!t.message_available());
    // a half-received message is dropped too
    t.bulk_out(&out_transfer(3, &[b' '; 100], true)[0]);
    t.control_in(INITIATE_CLEAR, 0, Target::Interface, false, &mut c);
    assert!(t.take_cleared());
    assert_eq!(query(&mut t, 4, b"Q2", 4096), expected(2));
}

#[test]
fn capabilities() {
    let mut t = T::new();
    let mut c = [0xAAu8; 24];
    assert_eq!(t.control_in(GET_CAPABILITIES, 0, Target::Interface, false, &mut c), Some(24));
    assert_eq!(c[0], STATUS_SUCCESS);
    assert_eq!(c[2..4], [0x00, 0x01]);
    assert_eq!(c[12..14], [0x00, 0x01]);
    assert_eq!(c[14], 0b100);
    assert_eq!(c[15], 0b1000);
    assert_eq!(c[4..6], [0, 0]);
    assert!(c[16..].iter().all(|&b| b == 0));
    assert_eq!(
        t.control_in(GET_CAPABILITIES, 0, Target::BulkIn, false, &mut c),
        None,
        "wrong recipient stalls"
    );
    assert_eq!(
        t.control_in(64, 0, Target::Interface, false, &mut c),
        None,
        "INDICATOR_PULSE not supported"
    );
    assert_eq!(
        t.control_in(160, 0, Target::Interface, false, &mut c),
        None,
        "REN_CONTROL not supported"
    );
}

/// A: a write and READ_STATUS_BYTE in one main-loop pass. The request (inside the USB poll, before
/// the glue executes the message) stores its bTag only; the packet is built by answer_status_byte
/// after the message ran, with the status of that call: MAV for a query's unread reply, EAV (0x04)
/// for a message that queued an error.
#[test]
fn read_status_byte() {
    let mut t = T::new();
    let mut c = [0u8; CONTROL_REPLY_MAX];
    // *IDN? received, not yet executed (same pass): the request answers SUCCESS, no packet yet.
    send(&mut t, out_transfer(1, b"*IDN?\n", true));
    assert_eq!(t.control_in(READ_STATUS_BYTE, 5, Target::Interface, false, &mut c), Some(3));
    assert_eq!(c[..3], [STATUS_SUCCESS, 5, 0]);
    assert_eq!(t.interrupt_packet(), None, "built after the message ran, not at the request");
    t.control_in(READ_STATUS_BYTE, 6, Target::Interface, false, &mut c);
    assert_eq!(c[0], STATUS_INTERRUPT_IN_BUSY, "one request at a time");
    t.respond(|_, sink| {
        let fitted = sink.write(b"OWON,HDS307S\n").is_ok();
        ended(sink, fitted)
    });
    t.answer_status_byte(|mav| if mav { 0x10 } else { 0x00 });
    assert_eq!(t.interrupt_packet(), Some([0x85, 0x10]), "MAV of the executed query");
    t.control_in(READ_STATUS_BYTE, 6, Target::Interface, false, &mut c);
    assert_eq!(c[0], STATUS_INTERRUPT_IN_BUSY, "packet not yet sent");
    t.interrupt_sent();
    t.answer_status_byte(|_| panic!("no request stored: no status is computed"));
    assert_eq!(t.interrupt_packet(), None);
    assert_eq!(query_reply(&mut t, 2), b"OWON,HDS307S\n");
    // An error message (no reply, the engine queued an error: EAV) in the same pass as the request
    // -> 0x04.
    send(&mut t, out_transfer(3, b"FOO\n", true));
    t.control_in(READ_STATUS_BYTE, 7, Target::Interface, false, &mut c);
    assert_eq!(c[0], STATUS_SUCCESS);
    assert_eq!(t.interrupt_packet(), None);
    t.respond(|_, _| MessageRun::Complete);
    t.answer_status_byte(|mav| if mav { 0x14 } else { 0x04 });
    assert_eq!(t.interrupt_packet(), Some([0x87, 0x04]), "EAV, no MAV");
    t.interrupt_sent();
    // a device clear drops a stored request
    t.control_in(READ_STATUS_BYTE, 8, Target::Interface, false, &mut c);
    t.control_in(INITIATE_CLEAR, 0, Target::Interface, false, &mut c);
    t.answer_status_byte(|mav| if mav { 0x14 } else { 0x04 });
    assert_eq!(t.interrupt_packet(), None);
    t.control_in(READ_STATUS_BYTE, 1, Target::Interface, false, &mut c);
    assert_eq!(c[0], STATUS_FAILED, "bTag 2..127");
    t.control_in(READ_STATUS_BYTE, 128, Target::Interface, false, &mut c);
    assert_eq!(c[0], STATUS_FAILED);
    assert_eq!(t.interrupt_packet(), None);
}

/// Any byte sequence on Bulk-OUT keeps the state machine answering (no panic, the next good message
/// works).
#[test]
fn garbage_bulk_out() {
    let mut t = T::new();
    garbage::run("usbtmc bulk-out", 0x1234_5678, garbage::ROUNDS, |rng, round| {
        let len = rng.below(65) as usize;
        let mut p = rng.bytes(len);
        if round % 3 == 0 && len >= 12 {
            p[0] = 1 + (p[0] & 1);
            p[2] = !p[1];
        }
        let _ = t.bulk_out(&p);
        let _ = t.take_cleared(); // the glue takes it after its Bulk-OUT read loop
        if t.message().is_some() || t.take_overrun() {
            execute(&mut t);
        }
        let mut buf = [0u8; PACKET];
        let mut steps = garbage::Budget::new(200);
        while t.in_packet(&mut buf).is_some() {
            steps.tick();
            t.in_sent();
        }
        let mut c = [0u8; CONTROL_REPLY_MAX];
        let pick = rng.u32();
        let _ =
            t.control_in((pick % 8) as u8, (pick >> 8) as u16, Target::Interface, false, &mut c);
    });
    let mut c = [0u8; CONTROL_REPLY_MAX];
    t.control_in(INITIATE_CLEAR, 0, Target::Interface, false, &mut c);
    assert!(t.take_cleared());
    let mut buf = [0u8; PACKET];
    if t.in_packet(&mut buf) == Some(0) {
        t.in_sent();
    }
    assert_eq!(query(&mut t, 3, b"Q4", 4096), expected(4));
}

/// A short last packet loaded but not collected (abandoned read) is reported by
/// CHECK_ABORT_BULK_IN_STATUS and CHECK_CLEAR_STATUS (PENDING, D0 = 1) exactly while the endpoint
/// FIFO holds it (`in_fifo_loaded`, read from the endpoint at the request): once drained, SUCCESS
/// at once, with no callback in between (a flag set by the IN-complete callback would still be set
/// when the USB stack handles the next SETUP first).
#[test]
fn loaded_short_packet_pending_while_in_fifo() {
    let mut t = T::new();
    let mut c = [0u8; CONTROL_REPLY_MAX];
    let mut buf = [0u8; PACKET];
    send(&mut t, out_transfer(1, b"Q2", true));
    execute(&mut t);
    t.bulk_out(&request(2, 4096));
    let n = t.in_packet(&mut buf).expect("response packet");
    assert!(n < PACKET, "one short packet");
    t.in_sent();
    assert_eq!(t.in_packet(&mut buf), None, "transfer complete: nothing more to load");
    t.control_in(CHECK_ABORT_BULK_IN_STATUS, 0, Target::BulkIn, true, &mut c);
    assert_eq!(c[..2], [STATUS_PENDING, 1]);
    t.control_in(CHECK_ABORT_BULK_IN_STATUS, 0, Target::BulkIn, false, &mut c);
    assert_eq!(c[..2], [STATUS_SUCCESS, 0]);
    t.control_in(INITIATE_CLEAR, 0, Target::Interface, true, &mut c);
    assert_eq!(c[0], STATUS_SUCCESS);
    t.control_in(CHECK_CLEAR_STATUS, 0, Target::Interface, true, &mut c);
    assert_eq!(c[..2], [STATUS_PENDING, 1], "clear: the host drains the loaded packet");
    t.control_in(CHECK_CLEAR_STATUS, 0, Target::Interface, false, &mut c);
    assert_eq!(c[..2], [STATUS_SUCCESS, 0], "drained: SUCCESS at once");
    assert_eq!(t.in_packet(&mut buf), None, "no ZLP after a short packet");
}

/// A message that continues over passes holds the request and Bulk-OUT; the transfer carries the
/// response written before and after the suspension.
#[test]
fn suspended_message_resumes() {
    let mut t = T::new();
    send(&mut t, out_transfer(1, b"Q3", true));
    t.bulk_out(&request(2, 4096));
    assert_eq!(t.respond(|_, sink| held(sink.write(b"ab"))), MessageStart::Started);
    let mut buf = [0u8; PACKET];
    assert_eq!(t.in_packet(&mut buf), None, "held while executing");
    assert!(!t.can_receive());
    assert_eq!(t.respond(|_, _| panic!("a second start")), MessageStart::Nothing);
    assert!(t.resume(|msg, sink| {
        assert_eq!(msg, b"Q3");
        let fitted = sink.write(b"c").is_ok();
        ended(sink, fitted)
    }));
    assert!(t.can_receive());
    assert_eq!(read_transfer(&mut t).2, expected(3));
    assert!(!t.resume(|_, _| panic!("nothing executing")));
}

/// A reply that overflowed after a suspension (seen on the device) is replaced by the glue's
/// failure reply (Sink::clear + the empty line): the waiting read gets that line, not an empty
/// transfer (-420).
#[test]
fn overflowed_reply_replaced_after_resume() {
    let mut t = T::new();
    send(&mut t, out_transfer(1, b"Q3", true));
    t.bulk_out(&request(2, 4096));
    assert_eq!(t.respond(|_, sink| held(sink.write(b"ab"))), MessageStart::Started);
    assert!(t.resume(|_, sink| { ended(sink, false) }));
    assert_eq!(read_transfer(&mut t).2, b"\n".to_vec());
    assert!(!t.take_unterminated());
}

/// INITIATE_CLEAR drops a suspended message (resume false, Bulk-OUT open again).
#[test]
fn clear_drops_suspended_message() {
    let mut t = T::new();
    send(&mut t, out_transfer(1, b"Q3", true));
    assert_eq!(t.respond(|_, _| MessageRun::Suspended), MessageStart::Started);
    let mut c = [0u8; CONTROL_REPLY_MAX];
    t.control_in(INITIATE_CLEAR, 0, Target::Interface, false, &mut c);
    assert!(!t.resume(|_, _| panic!("cleared")));
    assert!(t.can_receive());
}

/// A USB reset in every phase of a message leaves nothing of it: no packet, no error, no unread
/// response, and the next query is answered by its own reply.
#[test]
fn usb_reset_forgets_the_message() {
    let started = |phase: usize| {
        let mut t = T::new();
        let long = std::vec![b'x'; 100];
        if phase == 0 {
            assert_eq!(t.bulk_out(&out_transfer(1, &long, true)[0]), OutResult::Ok);
            return t;
        }
        send(&mut t, out_transfer(1, b"Q200", true));
        if phase == 2 {
            execute(&mut t);
        }
        if phase >= 3 {
            t.respond(|_, sink| held(sink.write(&expected(200))));
            t.flush();
        }
        t.bulk_out(&request(2, 4096));
        if phase == 4 {
            assert_eq!(t.in_packet(&mut [0; PACKET]), Some(PACKET));
            t.in_sent();
        }
        t
    };
    for phase in 0..5 {
        let mut t = started(phase);
        t.reset();
        assert_eq!(t.in_packet(&mut [0; PACKET]), None, "phase {phase}");
        assert!(t.can_receive() && t.drained() && !t.message_available(), "phase {phase}");
        assert!(!t.take_cleared() && !t.take_overrun() && !t.take_unterminated());
        assert!(!t.resume(|_, _| panic!("nothing executes")), "phase {phase}");
        assert_eq!(query(&mut t, 5, b"Q3", 4096), expected(3), "phase {phase}");
    }
}

// ---- reply lengths at the 1024 B output buffer and at the Linux driver's 4096 B bulk-IN URB ----

/// Linux usbtmc.c USBTMC_BUFSIZE (line 41): every bulk-IN URB is 4096 B and completes when full or
/// on a short packet.
const URB: usize = 4096;

/// Executes the waiting `Q<n>` message (same engine as `execute`) on any buffer size.
fn execute_any<const I: usize, const O: usize>(t: &mut Tmc<I, O>) {
    t.respond(|msg, sink| {
        let n: usize = std::str::from_utf8(&msg[1..]).unwrap().trim().parse().unwrap();
        let fitted = (0..n).all(|i| sink.write(&[b'a' + (i % 26) as u8]).is_ok());
        ended(sink, fitted)
    });
}

/// One bulk-IN URB of the Linux driver (usbtmc.c:1427 `usb_bulk_msg_killable`, :917-925
/// generic-read URBs): IN tokens until 4096 bytes arrived or a short packet (also a ZLP) ended it;
/// a full URB does NOT read the ZLP behind it. Err = the device had nothing to send (the driver's
/// timeout).
fn linux_urb<const I: usize, const O: usize>(
    t: &mut Tmc<I, O>,
) -> Result<Vec<u8>, std::string::String> {
    let mut got = Vec::new();
    let mut buf = [0u8; PACKET];
    while got.len() < URB {
        let n = t.in_packet(&mut buf).ok_or("timeout: device has no packet")?;
        t.in_sent();
        got.extend_from_slice(&buf[..n]);
        if n < PACKET {
            break;
        }
    }
    Ok(got)
}

/// `usbtmc_read` of Linux 6.18 (usbtmc.c:1374-1520): REQUEST_DEV_DEP_MSG_IN with `count`, one URB,
/// header checks (:1441 "too small first packet" = a stale ZLP), padding cut (:1475), and when the
/// first URB carried exactly 4096 - 12 data bytes the `usbtmc_generic_read` with
/// USBTMC_FLAG_IGNORE_TRAILER (:1507, :842-846: a request that is a packet multiple gets 63 more
/// bytes of room, so the trailing ZLP is read). Returns (data, EOM bit).
fn linux_read<const I: usize, const O: usize>(
    t: &mut Tmc<I, O>,
    tag: u8,
    count: u32,
) -> Result<(Vec<u8>, bool), std::string::String> {
    t.bulk_out(&request(tag, count));
    let first = linux_urb(t)?;
    if first.len() < HEADER {
        return Err(std::format!("too small first packet: {} B", first.len()));
    }
    assert_eq!((first[0], first[1], first[2]), (DEV_DEP_MSG_IN, tag, !tag));
    let n = u32::from_le_bytes([first[4], first[5], first[6], first[7]]) as usize;
    assert!(n <= count as usize);
    let actual = (first.len() - HEADER).min(n);
    let mut data = first[HEADER..HEADER + actual].to_vec();
    let mut remaining = n - actual;
    if actual + HEADER == URB {
        let mut max = remaining;
        if max.is_multiple_of(PACKET) {
            max += PACKET - 1;
        }
        while max > 0 {
            let u = linux_urb(t)?;
            max = max.saturating_sub(u.len());
            let part = remaining.min(u.len());
            data.extend_from_slice(&u[..part]);
            remaining -= part;
            if u.len() < URB {
                break;
            }
        }
    }
    Ok((data, first[8] & 1 != 0))
}

/// A user-space read to EOM (several `read()` calls when the reply is split): (data, number of
/// reads, EOM count).
fn linux_query<const I: usize, const O: usize>(
    t: &mut Tmc<I, O>,
    tag: &mut u8,
    n: usize,
    count: u32,
) -> Result<(Vec<u8>, usize, usize), std::string::String> {
    send(t, out_transfer(*tag, std::format!("Q{n}").as_bytes(), true));
    execute_any(t);
    let (mut data, mut reads, mut eoms) = (Vec::new(), 0, 0);
    loop {
        *tag = tag.wrapping_add(1).max(1);
        let (d, eom) = linux_read(t, *tag, count)?;
        data.extend_from_slice(&d);
        reads += 1;
        if eom {
            eoms += 1;
            return Ok((data, reads, eoms));
        }
        if reads > 4 {
            return Err("no EOM after 4 reads".into());
        }
    }
}

/// The longest replies a `Tmc` can hold: wire 4088 (4073..4076) and 4092 (4077..4080), one URB
/// is 4096. Every reply arrives complete in one read with EOM once, the driver never meets a stale
/// ZLP, and the next query is answered by its first read (no resync).
#[test]
fn linux_reads_up_to_one_4096_urb() {
    for n in 4073..=4080 {
        for count in [4096u32, 20480] {
            let mut t = Tmc::<128, 4080>::new();
            let mut tag = 1u8;
            let (data, reads, eoms) = linux_query(&mut t, &mut tag, n, count)
                .unwrap_or_else(|e| panic!("n={n} count={count}: {e}"));
            assert_eq!(data, expected(n), "n={n} count={count}");
            assert_eq!((reads, eoms), (1, 1), "n={n} count={count}: one transfer, EOM once");
            let mut buf = [0u8; PACKET];
            assert_eq!(
                t.in_packet(&mut buf),
                None,
                "n={n} count={count}: nothing left on the bus (no stale ZLP)"
            );
            assert!(!t.message_available(), "n={n}");
            // the next query: one read, its own header first
            let (data, reads, eoms) = linux_query(&mut t, &mut tag, 3, count)
                .unwrap_or_else(|e| panic!("n={n} count={count} next: {e}"));
            assert_eq!((data, reads, eoms), (expected(3), 1, 1), "n={n} count={count}: next query");
        }
    }
}

/// Lengths 1021..1028 against the fw's 1024 B response buffer (fw/src/tmc.rs OUTPUT_SIZE): up to
/// 1024 B leave complete with EOM once, 1025.. overflow the buffer: the reply is dropped whole and
/// the request gets the empty line.
#[test]
fn replies_around_the_1024_byte_output_buffer() {
    for n in 1021..=1028 {
        let mut t = Tmc::<128, 1024>::new();
        let mut tag = 1u8;
        let (data, reads, eoms) =
            linux_query(&mut t, &mut tag, n, 4096).unwrap_or_else(|e| panic!("n={n}: {e}"));
        if n <= 1024 {
            assert_eq!(data, expected(n), "n={n}");
        } else {
            assert_eq!(data, b"\n", "n={n}: the empty line stands for the reply");
        }
        assert_eq!((reads, eoms), (1, 1), "n={n}");
        assert!(!t.take_unterminated(), "n={n}");
        let mut buf = [0u8; PACKET];
        assert_eq!(t.in_packet(&mut buf), None, "n={n}: bus clean");
        assert_eq!(
            linux_query(&mut t, &mut tag, 3, 4096).unwrap(),
            (expected(3), 1, 1),
            "n={n}: next query"
        );
    }
}

/// A response larger than the output buffer streams (a `:DECode:DATA?` page through the fw's 1024 B
/// OUTPUT_SIZE). The message suspends on a full buffer, `flush` sends the part in transfers without
/// EOM, `drained` tells the glue to resume, the last transfer carries EOM; the host's reads (Linux
/// usbtmc_read) get every byte once.
#[test]
fn flushed_response_streams_past_the_output_buffer() {
    const LEN: usize = 700;
    let mut t = Tmc::<128, 300>::new();
    send(&mut t, out_transfer(1, b"Q700", true));
    let byte = |i: usize| b'a' + (i % 26) as u8;
    let mut written = 0;
    // one run: write until the buffer is full, then suspend or end
    let run = |sink: &mut Sink<'_>, written: &mut usize| {
        while *written < LEN && sink.room() > 0 {
            sink.write(&[byte(*written)]).unwrap();
            *written += 1;
        }
        if *written == LEN { MessageRun::Complete } else { MessageRun::Suspended }
    };
    assert_eq!(t.respond(|_, sink| run(sink, &mut written)), MessageStart::Started);
    let mut data = Vec::new();
    let mut tag = 1u8;
    let mut transfers = 0;
    loop {
        // a request before the flush is held: the answer is still being produced
        if transfers == 0 {
            let mut buf = [0u8; PACKET];
            t.bulk_out(&request(2, 4096));
            assert_eq!(t.in_packet(&mut buf), None, "no transfer before the flush");
            t.flush();
            let (d, eom) = {
                let first = linux_urb(&mut t).unwrap();
                let n = u32::from_le_bytes([first[4], first[5], first[6], first[7]]) as usize;
                (first[HEADER..HEADER + n].to_vec(), first[8] & 1 != 0)
            };
            tag = 2;
            data.extend_from_slice(&d);
            assert!(!eom, "a flushed part has no EOM");
        } else {
            tag = tag.wrapping_add(1).max(1);
            let (d, eom) = linux_read(&mut t, tag, 4096).unwrap();
            data.extend_from_slice(&d);
            if eom {
                break;
            }
            assert!(!d.is_empty(), "no empty transfer while flushing");
        }
        transfers += 1;
        t.packet_collected();
        assert!(t.drained());
        assert!(transfers < 8);
        if written < LEN {
            assert!(t.resume(|_, sink| run(sink, &mut written)));
            if written < LEN {
                t.flush();
            }
        }
    }
    assert_eq!(data, (0..LEN).map(byte).collect::<Vec<u8>>());
    assert!(!t.message_available());
    // an overflow after a flush drops only the unsent part (the glue then writes its empty line)
    send(&mut t, out_transfer(1, b"Q0", true));
    t.respond(|_, sink| held(sink.write(&[b'x'; 300])));
    t.flush();
    let (d, eom) = linux_read(&mut t, 3, 4096).unwrap();
    assert_eq!((d.len(), eom), (300, false));
    t.packet_collected();
    assert!(t.resume(|_, sink| {
        sink.write(&[b'y'; 10]).unwrap();
        sink.clear();
        sink.write(b"\n").unwrap();
        MessageRun::Complete
    }));
    let (d, eom) = linux_read(&mut t, 4, 4096).unwrap();
    assert_eq!((d, eom), (b"\n".to_vec(), true));
}

/// A flushed response that ends with no further byte: the host read all of it in transfers without
/// EOM, so its next request gets the empty EOM transfer, which is no error. The request after that
/// has nothing to answer (-420).
#[test]
fn an_empty_end_of_a_flushed_response_is_no_error() {
    let mut t = T::new();
    send(&mut t, out_transfer(1, b"Q", true));
    t.respond(|_, sink| held(sink.write(&expected(300))));
    t.flush();
    let (data, eom) = linux_read(&mut t, 2, 4096).unwrap();
    assert_eq!((data, eom), (expected(300), false));
    assert!(t.resume(|_, _| MessageRun::Complete));
    assert_eq!(linux_read(&mut t, 3, 4096).unwrap(), (Vec::new(), true));
    assert!(!t.take_unterminated(), "the end of a response");
    assert_eq!(linux_read(&mut t, 4, 4096).unwrap(), (Vec::new(), true));
    assert!(t.take_unterminated(), "nothing was asked");
}

/// The end owed for a flushed response is dropped with it: a new message without a query answers
/// its request with -420.
#[test]
fn an_owed_end_does_not_outlive_its_message() {
    let mut t = T::new();
    send(&mut t, out_transfer(1, b"Q", true));
    t.respond(|_, sink| held(sink.write(&expected(300))));
    t.flush();
    assert!(!linux_read(&mut t, 2, 4096).unwrap().1);
    assert!(t.resume(|_, _| MessageRun::Complete));
    send(&mut t, out_transfer(3, b"X", true));
    execute(&mut t);
    assert_eq!(linux_read(&mut t, 4, 4096).unwrap(), (Vec::new(), true));
    assert!(t.take_unterminated());
}

/// The fw glue around the state machine, one main-loop pass in the fw's order (mcu/fw:
/// pass/usb_io.rs `pass_usb_service` -> tmc.rs `TmcClass::service`, then `decode_start`;
/// `pass_usb_resume` -> `usb_resume_read`, then `decode_start`). The engine = app
/// scpi_tree/scope.rs `decode_data_q`: rows while `room` takes the next one, else the message
/// suspends with `Need::Room`. The bus: host OUT packets queue up (read only while `can_receive`,
/// else NAK), Bulk-IN takes one packet per `service` (`bulk_in.write` then `in_sent`).
struct FwGlue {
    t: Tmc<512, 1024>,
    out: std::collections::VecDeque<Vec<u8>>,
    in_fifo: Option<Vec<u8>>,
    row: Vec<u8>,
    rows: usize,
    written: usize,
    /// ScpiSession `busy` (a suspended message).
    busy: bool,
    /// Instrument `decode_reply`: suspended with `Need::Room` / waiting for it.
    drain_flag: bool,
    draining: bool,
    errors: Vec<i16>,
}

impl FwGlue {
    fn new(rows: usize) -> Self {
        let row = b"12,0.001234567,0.001345678,U,0x41,'A'\n".to_vec(); // ~38 B, a decode list row
        FwGlue {
            t: Tmc::new(),
            out: Default::default(),
            in_fifo: None,
            row,
            rows,
            written: 0,
            busy: false,
            drain_flag: false,
            draining: false,
            errors: Vec::new(),
        }
    }

    fn page(&self) -> Vec<u8> {
        self.row.repeat(self.rows)
    }

    /// `decode_data_q`: complete = page done; suspended on a full buffer (`Need::Room`).
    fn run(
        row: &[u8],
        rows: usize,
        written: &mut usize,
        drain: &mut bool,
        sink: &mut Sink<'_>,
    ) -> MessageRun {
        while *written < rows {
            if sink.room() < row.len() {
                *drain = true;
                return MessageRun::Suspended;
            }
            sink.write(row).unwrap();
            *written += 1;
        }
        MessageRun::Complete
    }

    fn decode_start(&mut self) {
        if core::mem::take(&mut self.drain_flag) {
            self.draining = true;
            self.t.flush();
        }
    }

    fn pass(&mut self) {
        // TmcClass::service
        if self.in_fifo.is_none() {
            self.t.packet_collected();
        }
        while self.t.can_receive() {
            let Some(p) = self.out.pop_front() else { break };
            if self.in_fifo.take().is_some() {
                self.t.packet_withdrawn();
            }
            assert_eq!(self.t.bulk_out(&p), OutResult::Ok);
        }
        if self.t.take_cleared() {
            self.busy = false;
            self.draining = false;
        }
        let start = if self.busy {
            MessageStart::Nothing
        } else {
            let (row, rows, written, drain) =
                (&self.row, self.rows, &mut self.written, &mut self.drain_flag);
            *written = 0;
            self.t.respond(|_, sink| Self::run(row, rows, written, drain, sink))
        };
        if start != MessageStart::Nothing {
            self.busy = self.drain_flag;
        }
        if start == MessageStart::DroppedUnread {
            self.errors.push(-410);
        }
        let mut buf = [0u8; PACKET];
        if self.in_fifo.is_none() {
            if let Some(n) = self.t.in_packet(&mut buf) {
                self.in_fifo = Some(buf[..n].to_vec());
                self.t.in_sent();
            }
        }
        if self.t.take_unterminated() {
            self.errors.push(-420);
        }
        self.decode_start();
        // pass_usb_resume -> usb_resume_read (the drain bound READY_MAX_MS is not reached here)
        if self.busy && self.draining && self.t.drained() {
            self.draining = false;
            let (row, rows, written, drain) =
                (&self.row, self.rows, &mut self.written, &mut self.drain_flag);
            let alive = self.t.resume(|_, sink| Self::run(row, rows, written, drain, sink));
            self.busy = alive && self.drain_flag;
            self.decode_start();
        }
    }

    /// One Linux `read()` (the host USBTMC script's `_transact`: os.read(fd, 65536)):
    /// REQUEST_DEV_DEP_MSG_IN, then IN packets until a short one; Err = no packet within `passes`
    /// main-loop passes (the driver's 5 s timeout).
    fn host_read(&mut self, tag: u8, passes: usize) -> Result<(Vec<u8>, bool), &'static str> {
        self.out.push_back(request(tag, 65536));
        let mut wire = Vec::new();
        for _ in 0..passes {
            self.pass();
            if let Some(p) = self.in_fifo.take() {
                let short = p.len() < PACKET;
                wire.extend_from_slice(&p);
                if short {
                    assert_eq!((wire[0], wire[1], wire[2]), (DEV_DEP_MSG_IN, tag, !tag));
                    let n = u32::from_le_bytes([wire[4], wire[5], wire[6], wire[7]]) as usize;
                    return Ok((wire[HEADER..HEADER + n].to_vec(), wire[8] & 1 != 0));
                }
            }
        }
        Err("read timeout")
    }

    fn host_write(&mut self, tag: u8, msg: &[u8]) {
        self.out.extend(out_transfer(tag, msg, true));
    }
}

/// A unit run failed: `:DECode:DATA? 0` with a reply > OUTPUT_SIZE gave 4 read timeouts, 0 bytes,
/// then -420. The suspended message kept Bulk-OUT NAKed (`can_receive`), so the host's
/// REQUEST_DEV_DEP_MSG_IN never reached the flushed partial response. Through the fw glue order:
/// the whole page arrives, only the last transfer has EOM, no error queued; the next query answers
/// normally.
#[test]
fn decode_page_streams_through_the_fw_glue_order() {
    let mut g = FwGlue::new(64); // 64 rows ~2.4 KB: three parts through the 1024 B buffer
    let page = g.page();
    assert!(page.len() > 2 * 1024);
    g.host_write(1, b":DECode:DATA? 0\n");
    let (mut data, mut tag, mut eoms, mut reads) = (Vec::new(), 1u8, 0, 0);
    loop {
        tag += 1;
        let (d, eom) = g.host_read(tag, 50).expect("each read gets a transfer");
        reads += 1;
        data.extend_from_slice(&d);
        if eom {
            eoms += 1;
            break;
        }
        assert!(!d.is_empty() && reads < 8);
    }
    assert_eq!(data, page);
    assert_eq!((eoms, reads > 1), (1, true));
    assert!(!g.busy && g.errors.is_empty(), "errors {:?}", g.errors);
    // the next query: one transfer, EOM
    g.rows = 2;
    g.host_write(tag + 1, b":DECode:DATA? 1\n");
    let (d, eom) = g.host_read(tag + 2, 50).unwrap();
    assert_eq!((d, eom), (g.page(), true));
    assert!(g.errors.is_empty());
}

/// A new message instead of the reads that the flushed response waits for: the suspended query is
/// dropped (-410 when the new one starts), the new one runs.
#[test]
fn new_message_interrupts_a_flushing_response() {
    let mut g = FwGlue::new(64);
    g.host_write(1, b":DECode:DATA? 0\n");
    let (d, eom) = g.host_read(2, 50).unwrap();
    assert!(!d.is_empty() && !eom);
    g.rows = 1;
    g.host_write(3, b":SYST:ERR?\n");
    for _ in 0..4 {
        g.pass();
    }
    let (d, eom) = g.host_read(4, 50).unwrap();
    assert_eq!((d, eom), (g.page(), true));
    assert_eq!(g.errors, [-410]);
}

/// INITIATE_ABORT_BULK_IN while a flushed response is read: the host gave the response up, so the
/// suspended message is dropped with it (resume false). Before: `executing`/`flushing` stayed,
/// `drained` turned true, the glue resumed the message and the next request got the middle of the
/// old reply.
#[test]
fn abort_bulk_in_drops_the_flushing_message() {
    let mut g = FwGlue::new(64);
    g.host_write(1, b":DECode:DATA? 0\n");
    // the host's read starts (request taken, first packet out) and is then aborted
    g.out.push_back(request(2, 65536));
    for _ in 0..3 {
        g.pass();
    }
    assert!(g.in_fifo.take().is_some());
    let mut c = [0u8; CONTROL_REPLY_MAX];
    g.t.control_in(INITIATE_ABORT_BULK_IN, 2, Target::BulkIn, false, &mut c);
    assert_eq!(c[..2], [STATUS_SUCCESS, 2]);
    for _ in 0..8 {
        g.pass();
        g.in_fifo.take(); // the host drains what the device still sends
    }
    assert!(!g.busy, "the glue's resume found the message gone");
    // the next query starts fresh: its reply is the whole new page, not the rest of the old one
    g.rows = 2;
    g.host_write(3, b":DECode:DATA? 0\n");
    let (d, eom) = g.host_read(4, 50).unwrap();
    assert_eq!((d, eom), (g.page(), true));
}

/// Same for a message that wrote its text before it suspended (a query earlier on the line): the
/// abort drops it, the message does not resume into the next request.
#[test]
fn abort_bulk_in_drops_a_suspended_message() {
    let mut t = T::new();
    send(&mut t, out_transfer(1, b"Q3", true));
    assert_eq!(t.respond(|_, sink| held(sink.write(b"abc"))), MessageStart::Started);
    t.bulk_out(&request(2, 4096));
    let mut c = [0u8; CONTROL_REPLY_MAX];
    t.control_in(INITIATE_ABORT_BULK_IN, 2, Target::BulkIn, false, &mut c);
    assert_eq!(c[..2], [STATUS_SUCCESS, 2]);
    assert!(!t.resume(|_, _| panic!("aborted")), "the message is gone");
    assert!(t.can_receive());
    assert_eq!(query(&mut t, 7, b"Q2", 4096), expected(2));
}

/// A command waits in Bulk-OUT while a message is suspended (the glue does not read it); the host
/// times out and clears. The glue reads Bulk-OUT after the clear (before `take_cleared`): that
/// packet is older than the clear and is dropped, a command sent after the clear (the glue has
/// taken the flag) runs.
#[test]
fn clear_drops_the_command_waiting_in_bulk_out() {
    let mut t = T::new();
    send(&mut t, out_transfer(1, b"Q3", true));
    assert_eq!(t.respond(|_, _| MessageRun::Suspended), MessageStart::Started);
    assert!(!t.can_receive(), "suspended: the glue leaves Bulk-OUT unread");
    let mut c = [0u8; CONTROL_REPLY_MAX];
    t.control_in(INITIATE_CLEAR, 0, Target::Interface, false, &mut c);
    assert!(t.can_receive());
    // the glue's receive loop in the pass that handled the clear: the old command, a transfer of
    // two packets
    send(&mut t, out_transfer(2, &[b'Q'; 100], true));
    assert!(t.message().is_none(), "the command from before the clear is dropped");
    assert!(t.take_cleared());
    // after the clear
    assert_eq!(query(&mut t, 3, b"Q2", 4096), expected(2));
    assert!(!t.take_cleared());
}

/// A read timed out, its reply came later and waits in the endpoint. The transfer is in progress
/// until the host took its short packet (USBTMC 1.0 table 26): the abort answers SUCCESS and the
/// host drains the old reply, so the next read gets its own.
#[test]
fn an_abort_behind_a_loaded_last_packet_keeps_the_old_reply_from_the_next_read() {
    // a short last packet; a full last packet (header + 52 bytes) with its ZLP owed
    for length in [6, 52] {
        let mut g = FwGlue::new(1);
        g.row = std::vec![b'x'; length];
        g.host_write(1, b"SLOW?\n");
        g.out.push_back(request(2, 65536));
        for _ in 0..3 {
            g.pass();
        }
        assert!(g.in_fifo.is_some(), "loaded, the host has given up its read");

        let mut c = [0u8; CONTROL_REPLY_MAX];
        g.t.control_in(INITIATE_ABORT_BULK_IN, 7, Target::BulkIn, true, &mut c);
        assert_eq!(c[..2], [STATUS_TRANSFER_NOT_IN_PROGRESS, 2], "length {length}");
        // the Linux driver reads on only after SUCCESS
        g.t.control_in(INITIATE_ABORT_BULK_IN, 2, Target::BulkIn, true, &mut c);
        assert_eq!(c[..2], [STATUS_SUCCESS, 2], "length {length}");
        while g.in_fifo.take().is_some_and(|packet| packet.len() == PACKET) {
            g.pass();
        }
        g.t.control_in(CHECK_ABORT_BULK_IN_STATUS, 0, Target::BulkIn, false, &mut c);
        assert_eq!(c[..2], [STATUS_SUCCESS, 0], "length {length}");
        assert_eq!(c[4..8], (length as u32).to_le_bytes(), "all data bytes were sent");
        g.t.control_in(INITIATE_ABORT_BULK_IN, 2, Target::BulkIn, false, &mut c);
        assert_eq!(c[..2], [STATUS_FAILED, 2], "nothing in progress, the endpoint is empty");

        g.row = b"new\n".to_vec();
        g.host_write(3, b"NEXT?\n");
        // `host_read` checks the bTag of the header
        assert_eq!(g.host_read(4, 10), Ok((b"new\n".to_vec(), true)), "length {length}");
    }
}

/// The host has sent its next message before it aborts the read of the old one: the message has
/// ended that transfer, nothing is in progress, the message and its reply stay.
#[test]
fn an_abort_of_the_old_transfer_keeps_the_next_message() {
    let mut g = FwGlue::new(1);
    g.host_write(1, b"SLOW?\n");
    g.out.push_back(request(2, 65536));
    for _ in 0..3 {
        g.pass();
    }
    g.row = b"new\n".to_vec();
    g.host_write(3, b"NEXT?\n");
    g.pass();
    let mut c = [0u8; CONTROL_REPLY_MAX];
    assert!(g.in_fifo.is_none(), "withdrawn");
    g.t.control_in(INITIATE_ABORT_BULK_IN, 2, Target::BulkIn, false, &mut c);
    assert_eq!(c[..2], [STATUS_FAILED, 2]);
    assert_eq!(g.host_read(4, 10), Ok((b"new\n".to_vec(), true)));
}

/// A read timed out before its answer was there and the host goes on without an abort or a clear
/// (Linux usbtmc sends none by itself). The next query must get its own answer; else every later
/// read fails with a wrong bTag. The old answer (a short packet, a full one with its ZLP owed, a
/// running transfer of several) waits in the endpoint when the next message comes.
#[test]
fn a_query_after_a_timed_out_read_gets_its_own_answer() {
    for length in [6, 52, 300] {
        let mut g = FwGlue::new(1);
        g.row = std::vec![b'x'; length];
        g.host_write(1, b"SLOW?\n");
        g.out.push_back(request(2, 65536));
        for _ in 0..3 {
            g.pass();
        }
        assert!(g.in_fifo.is_some(), "loaded, the host has given up its read");
        g.row = b"new\n".to_vec();
        for tag in [3, 5] {
            g.host_write(tag, b"NEXT?\n");
            // `host_read` checks the bTag of the header
            assert_eq!(g.host_read(tag + 1, 10), Ok((b"new\n".to_vec(), true)), "length {length}");
        }
        assert_eq!(g.errors, [-410], "length {length}: one answer dropped");
    }
}

/// The same with the next message sent while the first query is suspended: it waits in Bulk-OUT
/// behind the old request, both are read when the query ends.
#[test]
fn a_query_sent_during_a_suspended_one_gets_its_own_answer() {
    let mut g = FwGlue::new(1);
    g.row = b"new\n".to_vec();
    send(&mut g.t, out_transfer(1, b"SLOW?\n", true));
    assert_eq!(g.t.respond(|_, _| MessageRun::Suspended), MessageStart::Started);
    g.busy = true;
    g.out.push_back(request(2, 65536));
    g.host_write(3, b"NEXT?\n");
    g.pass();
    assert_eq!(g.out.len(), 2, "Bulk-OUT NAKs");
    assert!(g.t.resume(|_, sink| {
        sink.write(b"old\n").unwrap();
        MessageRun::Complete
    }));
    g.busy = false;
    assert_eq!(g.host_read(4, 10), Ok((b"new\n".to_vec(), true)));
    assert_eq!(g.errors, [-410]);
}

/// A host that asks for the exact length leaves the ZLP behind the full last packet unread: it has
/// the whole answer, so the next message queues no -410 and its answer does not start with 0 bytes.
#[test]
fn an_unread_terminator_is_no_dropped_answer() {
    let mut g = FwGlue::new(1);
    g.row = std::vec![b'x'; PACKET - HEADER];
    g.host_write(1, b"FULL?\n");
    g.out.push_back(request(2, 52));
    g.pass();
    g.pass();
    assert_eq!(g.in_fifo.take().map(|packet| packet.len()), Some(PACKET));
    g.pass();
    assert_eq!(g.in_fifo, Some(Vec::new()), "the ZLP is loaded, nobody reads it");
    g.row = b"new\n".to_vec();
    g.host_write(3, b"NEXT?\n");
    assert_eq!(g.host_read(4, 10), Ok((b"new\n".to_vec(), true)));
    assert!(g.errors.is_empty(), "{:?}", g.errors);
}

/// A read timed out, then the host reads again without a new message; the answer waits in the
/// endpoint. The host gets the whole answer under the new bTag, also when it took `taken` packets
/// for the read it gave up; else the answer is lost and the read fails.
#[test]
fn a_second_read_gets_the_answer_of_a_timed_out_one() {
    for (length, taken) in [(6, 0), (52, 0), (300, 0), (300, 2), (300, 4)] {
        let mut g = FwGlue::new(1);
        g.row = (0..length).map(|i| b'a' + (i % 26) as u8).collect();
        g.host_write(1, b"SLOW?\n");
        g.out.push_back(request(2, 65536));
        g.pass();
        g.pass();
        for _ in 0..taken {
            assert!(g.in_fifo.take().is_some());
            g.pass();
        }
        assert!(g.in_fifo.is_some(), "loaded, the host has given up its read");
        // `host_read` checks the bTag of the header; the second one times out as well
        g.out.push_back(request(3, 65536));
        g.pass();
        assert_eq!(g.host_read(4, 10), Ok((g.page(), true)), "length {length}, taken {taken}");
        g.row = b"new\n".to_vec();
        g.host_write(5, b"NEXT?\n");
        assert_eq!(g.host_read(6, 10), Ok((b"new\n".to_vec(), true)));
        assert!(g.errors.is_empty(), "{:?}", g.errors);
    }
}

/// The second read comes while the query still runs: its request stays in Bulk-OUT
/// until the glue has read the first one, and arrives when the answer is loaded for that.
#[test]
fn a_second_read_during_the_query_gets_the_answer() {
    for length in [6, 300] {
        let mut g = FwGlue::new(1);
        let answer = std::vec![b'x'; length];
        send(&mut g.t, out_transfer(1, b"SLOW?\n", true));
        assert_eq!(g.t.respond(|_, _| MessageRun::Suspended), MessageStart::Started);
        g.busy = true;
        g.out.push_back(request(2, 65536));
        g.pass();
        assert_eq!(g.out.len(), 1, "Bulk-OUT NAKs");
        assert!(g.t.resume(|_, sink| {
            sink.write(&answer).unwrap();
            MessageRun::Complete
        }));
        g.busy = false;
        g.pass();
        assert!(g.in_fifo.is_some(), "loaded for the first request");
        assert_eq!(g.host_read(3, 10), Ok((answer, true)), "length {length}");
        assert!(g.errors.is_empty(), "{:?}", g.errors);
    }
}

/// Each part of a flushed response is read again after a read that timed out, with its last packet
/// in the endpoint: the parts join to the response, none is missing and none comes twice.
#[test]
fn a_second_read_repeats_only_the_uncollected_part() {
    let mut g = FwGlue::new(64);
    g.host_write(1, b":DECode:DATA? 0\n");
    let (mut data, mut tag) = (Vec::new(), 1);
    loop {
        tag += 1;
        g.out.push_back(request(tag, 65536));
        // all packets but the last one are taken for the read that times out
        for _ in 0..60 {
            g.pass();
            if g.in_fifo.as_ref().is_some_and(|packet| packet.len() == PACKET) {
                g.in_fifo = None;
            }
        }
        assert!(g.in_fifo.is_some(), "the last packet of the part");
        tag += 1;
        let (part, eom) = g.host_read(tag, 60).unwrap();
        data.extend_from_slice(&part);
        assert!(!part.is_empty() && tag < 20);
        if eom {
            break;
        }
    }
    assert_eq!(data, g.page());
    assert!(g.errors.is_empty(), "{:?}", g.errors);
}
