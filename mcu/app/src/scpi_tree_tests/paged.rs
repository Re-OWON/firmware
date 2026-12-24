//! The bytes and errors of a `:DECode:DATA?` reply that waits for its page and leaves in parts.
use super::*;
use fpgamap::decode_job::{DecodeJob, Key};
use fpgamap::decode_menu::{DEFAULT, DecodeItem};
use fpgamap::window::{Mode as WMode, Window};

/// The reply buffer of both transports, bytes.
const CAP: usize = 1024;

const STALE: &str = "-230,\"Data corrupt or stale\"";
const CONFLICT: &str = "-221,\"Settings conflict\"";

/// What a suspended `:DECode:DATA?` waits for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Need {
    /// The job holds this page; `table` = the page the event list's table is moved to.
    Page { page: u8, table: Option<u8> },
    /// The part of the reply in the buffer left.
    Room,
}

/// Takes the need the query suspended with.
fn need(i: &mut Instrument) -> Need {
    match i.suspended.start(0).expect("a suspension names what it waits for") {
        crate::scpi_tree::Need::Page { page, list } => {
            Need::Page { page, table: list.then_some(page) }
        }
        crate::scpi_tree::Need::Room { .. } => Need::Room,
        crate::scpi_tree::Need::Record { .. } => unreachable!("a decode query asks no record"),
    }
}

/// The wait ended: the need is met, or its deadline passed.
fn end_wait(i: &mut Instrument, met: bool) {
    assert!(i.suspended.poll(fpgamap::acq::READY_MAX_MS, met));
}

/// 70 entries: page 0 has 64 rows, page 1 has 6. The list is on, the record is held.
fn bench() -> Bench {
    let mut b = Bench::new();
    b.app.settings.set_decode(DecodeItem::Decode.put(DEFAULT, 1));
    b.app.settings.set_decode_list(true);
    b.facts.stopped = true;
    b.facts.decode = job(0);
    b
}

/// The job once it decoded `page`.
fn job(page: u8) -> &'static DecodeJob {
    let bytes: Vec<u8> = (0..70u8).map(|k| 0x20 + k).collect();
    let rec = uart_record(&bytes, 32768, DEC_RATE);
    let win = Window { mode: WMode::Pass, win_start: 0, win_len: 8000 };
    let key = Key::new(2, DecodeItem::Decode.put(DEFAULT, 1), win, DEC_RATE).listing(Depth::K32);
    let mut j = DecodeJob::new();
    decoded(&mut j, key, &rec);
    if page > 0 {
        assert!(j.set_page(page));
        decoded(&mut j, key, &rec);
    }
    leak(j)
}

/// The parts of the reply in the order they leave. `fw` stands for the main loop: it changes the
/// facts of the resumed run and says whether the need is met.
fn parts(b: &mut Bench, msg: &str, mut fw: impl FnMut(&mut Bench, Need) -> bool) -> Vec<String> {
    let mut out = Sink::with_cap(CAP);
    let mut sent = Vec::new();
    let mut run = b.engine.execute(
        Transport::Usbtmc,
        &mut Remote::new(&mut b.i, &b.app, &b.facts),
        msg.as_bytes(),
        &mut out,
    );
    while run == Ok(Run::Suspended) {
        assert!(sent.len() < 8, "{msg}: still suspended");
        let need = need(&mut b.i);
        let met = fw(b, need);
        if need == Need::Room && met {
            sent.push(String::from_utf8(core::mem::take(&mut out.0)).unwrap());
        }
        end_wait(&mut b.i, met);
        let mut resumed = Remote::resumed(&mut b.i, &b.app, &b.facts, ScreenRead::Idle);
        run = b.engine.resume(&mut resumed, msg.as_bytes(), &mut out);
    }
    assert_eq!(run, Ok(Run::Complete), "{msg}");
    sent.push(String::from_utf8(out.0).unwrap());
    sent
}

/// The rows of entries `from..=to` (1-based). Frame k starts at sample 120 k + 160, the trigger is
/// sample 2000, the time is cut to 12 decimals.
fn rows(from: i64, to: i64) -> String {
    let row = |n: i64| {
        let samples: i64 = 120 * (n - 1) + 160 - 2000;
        let ps = samples.abs() * 1_000_000_000_000 / i64::from(DEC_RATE);
        let sign = if samples < 0 { "-" } else { "" };
        format!("{n},{sign}0.{ps:012},Data,{:02X},\r\n", 0x20 + n - 1)
    };
    (from..=to).map(row).collect()
}

/// Two pages and their neighbours in one message: the waits, the parts and every byte.
#[test]
fn a_paged_reply_keeps_its_bytes() {
    let mut b = bench();
    let mut needs = Vec::new();
    let sent = parts(&mut b, ":DEC:COUN?;DATA? 1;DATA? 0;:MODel?", |b, need| {
        needs.push(need);
        if let Need::Page { page, .. } = need {
            b.facts.decode = job(page);
        }
        true
    });
    b.no_error();
    let page = |page| Need::Page { page, table: Some(page) };
    assert_eq!(needs, [page(1), page(0), Need::Room]);
    assert_eq!(sent.concat(), format!("70;{};{};HDS307S\n", rows(65, 70), rows(1, 64)));
    assert_eq!(sent.iter().map(String::len).collect::<Vec<_>>(), [1019, 961]);
}

/// With the list off nothing moves the table; the query still waits for its page.
#[test]
fn a_page_wait_moves_the_table_only_with_the_list_on() {
    let mut b = bench();
    b.app.settings.set_decode_list(false);
    let mut needs = Vec::new();
    let sent = parts(&mut b, ":DEC:DATA? 1", |b, need| {
        needs.push(need);
        b.facts.decode = job(1);
        true
    });
    assert_eq!(needs, [Need::Page { page: 1, table: None }]);
    assert_eq!(sent, [rows(65, 70) + "\n"]);
    b.no_error();
}

/// A wait that ends without its need: the error, the bytes that still leave, and the next query
/// answers its whole page from the first row.
#[test]
fn a_paged_reply_that_cannot_go_on_answers_its_error() {
    // the rows of page 0 that fit the buffer with the final LF
    let part = (1..=64).rev().map(|n| rows(1, n)).find(|r| r.len() < CAP).unwrap();
    let unsent = format!("{part};HDS307S\n");
    type Fw = fn(&mut Bench, Need) -> bool;
    let cases: [(&str, &str, Fw, &str, &[&str]); 5] = [
        (
            "the page is not decoded in time",
            ":DEC:DATA? 1;:MODel?",
            |_, _| false,
            STALE,
            &[";HDS307S\n"],
        ),
        (
            "the part does not leave in time",
            ":DEC:DATA? 0;:MODel?",
            |_, _| false,
            STALE,
            &[&unsent],
        ),
        (
            "the record goes while the part leaves",
            ":DEC:DATA? 0;:MODel?",
            |b, _| {
                b.facts.decode = leak(DecodeJob::new());
                true
            },
            STALE,
            &[&part, ";HDS307S\n"],
        ),
        (
            "Run while the page decodes",
            ":DEC:DATA? 1;:MODel?",
            |b, _| {
                b.facts.stopped = false;
                true
            },
            CONFLICT,
            &[";HDS307S\n"],
        ),
        (
            "Run while a part that is late leaves",
            ":DEC:DATA? 0;:MODel?",
            |b, _| {
                b.facts.stopped = false;
                false
            },
            CONFLICT,
            &[&unsent],
        ),
    ];
    for (name, msg, fw, error, want) in cases {
        let mut b = bench();
        let sent = parts(&mut b, msg, fw);
        assert_eq!(sent, want, "{name}");
        assert_eq!(b.err(), error, "{name}");
        b.facts.stopped = true;
        b.facts.decode = job(0);
        assert_eq!(parts(&mut b, ":DEC:DATA? 0", |_, _| true).concat(), rows(1, 64) + "\n");
        b.no_error();
    }
}
