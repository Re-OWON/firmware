//! The bytes and errors of a `:DECode:DATA?` reply that waits for its page and leaves in parts.
use super::*;
use scope_core::decode::job::{DecodeJob, Key};
use scope_core::decode::menu::{DEFAULT, DecodeItem};
use scope_core::timebase::Tb;
use scope_core::window::{Mode as WMode, Window};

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
    /// The stop of RUN/STOP is written.
    Stop,
}

/// Takes the need the query suspended with.
fn need(i: &mut Instrument) -> Need {
    match i.suspended.start(0).expect("a suspension names what it waits for") {
        crate::scpi_tree::Need::Page { page, list } => {
            Need::Page { page, table: list.then_some(page) }
        }
        crate::scpi_tree::Need::Room { .. } => Need::Room,
        crate::scpi_tree::Need::Stop => Need::Stop,
        crate::scpi_tree::Need::Record { .. } => unreachable!("a decode query asks no record"),
    }
}

/// The wait ended: the need is met, or its deadline passed.
fn end_wait(i: &mut Instrument, met: bool) {
    assert!(i.suspended.poll(scope_core::acq::READY_MAX_MS, met));
}

/// 70 entries: page 0 has 64 rows, page 1 has 6. The list is on, the record is held.
fn bench() -> Bench {
    let mut b = Bench::new();
    b.app.settings.set_decode(DecodeItem::Decode.put(DEFAULT, 1));
    b.app.settings.set_decode_list(true);
    b.facts.stopped = true;
    b.facts.record_gen = 2; // the generation `job` decoded
    b.facts.decode = job(0);
    b
}

/// The job once it decoded `page`, with the options of `bench`.
fn job(page: u8) -> &'static DecodeJob {
    job_of(page, DecodeItem::Decode.put(DEFAULT, 1))
}

/// The job once it decoded `page` of the record under `options`.
fn job_of(page: u8, options: scope_core::decode::menu::DecodeOptions) -> &'static DecodeJob {
    job_kind(page, options, true)
}

/// The job once it decoded `page` of the record under `options`: of the event list (`list`) or of
/// the display window.
fn job_kind(
    page: u8,
    options: scope_core::decode::menu::DecodeOptions,
    list: bool,
) -> &'static DecodeJob {
    let bytes: Vec<u8> = (0..70u8).map(|k| 0x20 + k).collect();
    let rec = uart_record(&bytes, 32768, DEC_RATE);
    let win = Window::new(WMode::Pass, 0, 8000);
    let key = Key::new(2, options, win, DEC_RATE);
    let key = if list { key.listing(Depth::K32) } else { key };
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
    let sent = parts(&mut b, ":DEC:COUN?;DATA? 1;DATA? 0;:MODe?", |b, need| {
        needs.push(need);
        if let Need::Page { page, .. } = need {
            b.facts.decode = job(page);
        }
        true
    });
    b.no_error();
    let page = |page| Need::Page { page, table: Some(page) };
    assert_eq!(needs, [page(1), page(0), Need::Room]);
    assert_eq!(sent.concat(), format!("70;{};{};OSC\n", rows(65, 70), rows(1, 64)));
    assert_eq!(sent.iter().map(String::len).collect::<Vec<_>>(), [1019, 957]);
}

/// With the list off nothing moves the table; the query still waits for its page.
#[test]
fn a_page_wait_moves_the_table_only_with_the_list_on() {
    let mut b = bench();
    b.app.settings.set_decode_list(false);
    // no shown setup = no window to compare: the job's window key is the window of now
    b.app.acq_setup = None;
    let mut needs = Vec::new();
    let options = DecodeItem::Decode.put(DEFAULT, 1);
    let sent = parts(&mut b, ":DEC:DATA? 0", |b, need| {
        needs.push(need);
        b.facts.decode = job_kind(0, options, false);
        true
    });
    // the rows of 64 entries do not fit the buffer at once: the second wait is for room
    assert_eq!(needs, [Need::Page { page: 0, table: None }, Need::Room]);
    // the window's own rows (times from its origin, not those of the whole record)
    let sent = sent.concat();
    assert_eq!(sent.matches("\r\n").count(), 64);
    assert!(sent.starts_with("1,") && sent.contains(",Data,20,\r\n2,") && sent.ends_with("\r\n\n"));
    b.no_error();
}

/// A wait that ends without its need: the error, the bytes that still leave, and the next query
/// answers its whole page from the first row.
#[test]
fn a_paged_reply_that_cannot_go_on_answers_its_error() {
    // the rows of page 0 that fit the buffer with the final LF
    let part = (1..=64).rev().map(|n| rows(1, n)).find(|r| r.len() < CAP).unwrap();
    let unsent = format!("{part};OSC\n");
    type Fw = fn(&mut Bench, Need) -> bool;
    let cases: [(&str, &str, Fw, &str, &[&str]); 5] = [
        (
            "the page is not decoded in time",
            ":DEC:DATA? 1;:MODe?",
            |_, _| false,
            STALE,
            &[";OSC\n"],
        ),
        ("the part does not leave in time", ":DEC:DATA? 0;:MODe?", |_, _| false, STALE, &[&unsent]),
        (
            "the record goes while the part leaves",
            ":DEC:DATA? 0;:MODe?",
            |b, _| {
                b.facts.decode = leak(DecodeJob::new());
                true
            },
            STALE,
            &[&part, ";OSC\n"],
        ),
        (
            "Run while the page decodes",
            ":DEC:DATA? 1;:MODe?",
            |b, _| {
                b.facts.stopped = false;
                true
            },
            CONFLICT,
            &[";OSC\n"],
        ),
        (
            "Run while a part that is late leaves",
            ":DEC:DATA? 0;:MODe?",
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

/// A set of the same message that makes the held list old: neither its rows nor its count are
/// answered. A set that changes nothing keeps them.
#[test]
fn a_list_query_after_a_set_never_answers_the_list_before_it() {
    let bench = || {
        let mut b = bench();
        b.facts.seg = crate::scpi_tree::SegFacts { count: 3, index: 0, time_clocks: 0 };
        b
    };
    for set in [":DEC:TYPE I2C", ":DEC:BAUD 19200", ":DEC:TYPE OFF", ":ACQ:SEGM:IND 2"] {
        for query in [":DEC:DATA? 0", ":DEC:COUN?"] {
            let mut b = bench();
            let sent = parts(&mut b, &format!("{set};{query}"), |_, _| true).concat();
            assert_eq!((sent.trim_end(), b.err().as_str()), ("", CONFLICT), "{set};{query}");
        }
    }
    for set in [":DEC:TYPE UART", ":DEC:BAUD 9600", ":ACQ:SEGM:IND 0"] {
        let mut b = bench();
        let sent = parts(&mut b, &format!("{set};:DEC:COUN?;DATA? 0"), |_, _| true).concat();
        assert_eq!(sent, format!("70;{}\n", rows(1, 64)), "{set}");
        b.no_error();
    }
}

/// A page the job does not hold waits for the settings the message set, also when they switch the
/// decode on.
#[test]
fn a_page_not_held_waits_for_the_set_before_it() {
    let mut b = bench();
    b.app.settings.set_decode(DEFAULT);
    b.facts.decode = leak(DecodeJob::new());
    let sent = parts(&mut b, ":DEC:TYPE UART;DATA? 1", |b, need| {
        assert_eq!(need, Need::Page { page: 1, table: Some(1) });
        b.fold();
        b.facts.decode = job(1);
        true
    });
    assert_eq!(sent, [rows(65, 70) + "\n"]);
    b.no_error();
}

/// The message after a decode set: the job still holds the list of the options before it until it
/// took the new ones, and its rows are not answered meanwhile: the query waits for the job.
#[test]
fn a_list_of_the_options_before_the_last_set_is_never_answered() {
    let after = DecodeItem::Parity.put(DecodeItem::Decode.put(DEFAULT, 1), 1);
    let mut b = bench();
    b.app.settings.set_decode(after); // the set of the message before, applied
    let mut waited = false;
    let sent = parts(&mut b, ":DEC:DATA? 0", |b, need| {
        if need == Need::Room {
            return true; // the page streams through the reply buffer
        }
        assert_eq!(need, Need::Page { page: 0, table: Some(0) });
        waited = true;
        b.facts.decode = job_of(0, after); // the job took the options
        true
    });
    assert!(waited, "the query answered at once: {:?}", sent.concat().get(..40));
    let mut now = bench();
    now.app.settings.set_decode(after);
    now.facts.decode = job_of(0, after);
    let expect = parts(&mut now, ":DEC:DATA? 0", |_, need| {
        assert_eq!(need, Need::Room, "the job holds the list: no wait");
        true
    });
    assert_eq!(sent, expect);
    b.no_error();
}

/// `:DECode:COUNt?` does not wait: the list of the old options is no answer either (-230).
#[test]
fn a_count_of_the_options_before_the_last_set_is_never_answered() {
    let mut b = bench();
    b.app.settings.set_decode(DecodeItem::Parity.put(DecodeItem::Decode.put(DEFAULT, 1), 1));
    let sent = parts(&mut b, ":DEC:COUN?", |_, _| unreachable!("COUNt? does not wait"));
    assert_eq!((sent.concat().trim_end(), b.err().as_str()), ("", STALE));
}

/// The job holds the list of an earlier record: the page waits for the record held now.
#[test]
fn a_list_of_another_record_is_never_answered() {
    let mut b = bench();
    b.facts.record_gen = 3;
    let mut waited = false;
    let sent = parts(&mut b, ":DEC:DATA? 0", |b, need| {
        if need == Need::Room {
            return true;
        }
        waited = true;
        b.facts.record_gen = 2; // the job decoded the record held now
        true
    });
    assert!(waited, "the old record answered: {:?}", sent.concat().get(..40));
    let mut b = bench();
    b.facts.record_gen = 3;
    let sent = parts(&mut b, ":DEC:COUN?", |_, _| unreachable!("COUNt? does not wait"));
    assert_eq!((sent.concat().trim_end(), b.err().as_str()), ("", STALE));
}

/// With the event list off the job's key holds the display window and the rate of the setup it
/// decoded. `window_bench` = the list off, the record held (generation 2), the shown setup `shown`,
/// the job keyed with the window of `decoded_of`.
fn window_bench(shown: Setup, decoded_of: &Setup) -> Bench {
    let mut b = Bench::new();
    b.app.settings.set_decode(DecodeItem::Decode.put(DEFAULT, 1));
    b.facts.stopped = true;
    b.facts.record_gen = 2;
    b.app.acq_setup = Some(shown);
    b.facts.decode = window_job(decoded_of);
    b
}

/// The record view the key of `setup` is made at (generation 2, held).
fn held_record() -> scope_core::record_view::RecordView {
    scope_core::record_view::RecordView {
        stopped: false,
        shot_hold: false,
        gen: 2,
        gain: [1024; 2],
        rail: scope_core::meas_stream::Rail::HIGHEST,
        hyst: scope_core::acq::Hyst::full(0, true),
        split: 0,
        view: None,
        view_steps: 0,
        other_setup: false,
    }
}

/// The job once it decoded the window of `setup` (a silent record: no entries, the page is answered
/// all the same).
fn window_job(setup: &Setup) -> &'static DecodeJob {
    let options = DecodeItem::Decode.put(DEFAULT, 1);
    let win = scope_core::setup::display_window(setup, &held_record());
    let key =
        Key::new(2, options, win, 0).with_rate_milli_sps(setup.acq().derive().rate_milli_sps());
    let mut j = DecodeJob::new();
    decoded(&mut j, key, &std::vec![0x0032u16; 140_000]);
    leak(j)
}

/// Two setups whose key differs: the time base.
fn two_time_bases() -> (Setup, Setup) {
    let a = Setup::default();
    let b = Setup { tb: a.tb.slower(1), ..a };
    let rec = held_record();
    let key =
        |s: &Setup| (scope_core::setup::display_window(s, &rec), s.acq().derive().rate_milli_sps());
    assert!(key(&a) != key(&b), "premise: the time base changes the window or the rate");
    (a, b)
}

/// A set of this message makes the window of the held list old: -221 as the other sets of the
/// message, for DATA? and COUNt? (the list is off).
#[test]
fn a_window_set_in_the_message_makes_the_held_list_old() {
    let (a, b2) = two_time_bases();
    let mut b = window_bench(a, &a);
    // control: the same message without the set answers
    let sent = parts(&mut b, ":DEC:DATA? 0", |_, need| panic!("a held list waits: {need:?}"));
    assert_eq!(sent.concat().trim_end(), "");
    b.no_error();
    for query in [":DEC:DATA? 0", ":DEC:COUN?"] {
        let mut b = window_bench(a, &a);
        let msg = std::format!(":HOR:SCAL {};{query}", b2.tb.ns() as f64 * 1e-9);
        let sent = parts(&mut b, &msg, |_, need| panic!("{msg}: waited for {need:?}"));
        assert_eq!((sent.concat().trim_end(), b.err().as_str()), ("", CONFLICT), "{msg}");
    }
}

/// A set of an earlier message is applied but the job decoded the window before it: DATA? waits for
/// the job (the deadline ends it with -230), COUNt? answers -230.
#[test]
fn a_window_set_of_an_earlier_message_is_never_answered_with_the_old_rows() {
    let (a, b2) = two_time_bases();
    let mut b = window_bench(b2, &a);
    let mut waited = false;
    let sent = parts(&mut b, ":DEC:DATA? 0", |b, need| {
        waited = true;
        assert_eq!(need, Need::Page { page: 0, table: None });
        b.facts.decode = window_job(&b2); // the job took the window
        true
    });
    assert!(waited, "the old window answered: {:?}", sent.concat().get(..40));
    b.no_error();
    // the job never takes the window: the deadline ends the wait with -230, as it did before
    let mut b = window_bench(b2, &a);
    let sent = parts(&mut b, ":DEC:DATA? 0", |_, _| false);
    assert_eq!((sent.concat().trim_end(), b.err().as_str()), ("", STALE));
    let mut b = window_bench(b2, &a);
    let sent = parts(&mut b, ":DEC:COUN?", |_, _| unreachable!("COUNt? does not wait"));
    assert_eq!((sent.concat().trim_end(), b.err().as_str()), ("", STALE));
}

/// Decode List goes on or off and the query comes before the job's next take run: the count and the
/// rows of the list before the key press are not answered as those of the list in force.
#[test]
fn a_list_query_after_the_decode_list_key_never_answers_the_list_before_it() {
    let options = DecodeItem::Decode.put(DEFAULT, 1);
    // 10 ms/div, 8K: the window leaves out the first bytes of the record
    let mut s = Setup { tb: Tb::Ms10, depth: Depth::K8, ..Setup::default() };
    s.ch[0].on = true;
    let record = scope_core::record_view::RecordView {
        gen: 2,
        ..scope_core::record_view::RecordView::STOPPED
    };
    let window = scope_core::decode::job::want(options, false, Some(&s), &record, |_| true)
        .expect("a held record");
    let bytes: Vec<u8> = (0..40u8).map(|k| 0x20 + k).collect();
    let rec = uart_record(&bytes, 8192, window.sample_rate());
    let count = |key: Key| {
        let mut j = DecodeJob::new();
        decoded(&mut j, key, &rec);
        let total = j.remote_page(None).expect("decoded").total;
        (leak(j) as &'static DecodeJob, total)
    };
    let (window, whole) = (count(window), count(window.listing(Depth::K8)));
    assert!(0 < window.1 && window.1 < whole.1, "{} of {}", window.1, whole.1);

    let mut wrong = Vec::new();
    for (now, before, after) in [(true, window, whole), (false, whole, window)] {
        let mut b = bench();
        b.app.acq_setup = Some(s);
        b.facts.record_stopped = record.stopped;
        b.app.settings.set_decode_list(!now);
        b.facts.decode = before.0;
        assert_eq!(b.run(":DEC:COUN?"), format!("{}", before.1), "the list before the key");
        b.app.settings.set_decode_list(now);
        let early = b.run(":DEC:COUN?");
        if b.err() != STALE {
            wrong.push(format!("list on {now}: COUNt? {early}, not -230"));
        }
        let mut waits = 0;
        let sent = parts(&mut b, ":DEC:DATA? 0", |b, need| {
            if let Need::Page { .. } = need {
                waits += 1;
                b.facts.decode = after.0;
            }
            true
        });
        if waits != 1 {
            wrong.push(format!(
                "list on {now}: DATA? 0 {} rows at once",
                sent.concat().matches("\r\n").count()
            ));
        }
        b.facts.decode = after.0;
        assert_eq!(b.run(":DEC:COUN?"), format!("{}", after.1), "the list after the take run");
    }
    assert_eq!(wrong, [""; 0]);
}

/// With the event list off only the shown window is decoded, so `:DECode:COUNt?` counts that
/// window's entries cut at 64, not the 70 of the record.
#[test]
fn a_count_with_the_list_off_is_of_the_window_cut_at_64() {
    let mut b = bench();
    b.app.settings.set_decode_list(false);
    b.app.acq_setup = None; // the window of the setup is not asked
    let bytes: Vec<u8> = (0..70u8).map(|k| 0x20 + k).collect();
    let rec = uart_record(&bytes, 32768, DEC_RATE);
    let win = Window::new(WMode::Pass, 0, 32768);
    let key = Key::new(2, DecodeItem::Decode.put(DEFAULT, 1), win, DEC_RATE);
    let mut j = DecodeJob::new();
    decoded(&mut j, key, &rec);
    b.facts.decode = leak(j);
    let sent = parts(&mut b, ":DEC:COUN?", |_, _| unreachable!("COUNt? does not wait"));
    b.no_error();
    assert_eq!(sent.concat(), "64\n");
}

/// A read while RUN/STOP waits for the record it holds, or in the message of the stop itself,
/// answers from the held record: the length of HEAD is that of the CHn? behind it, and a decode
/// list is of that record.
#[test]
fn reads_behind_a_stop_answer_from_the_held_record() {
    let old = job_of(0, DecodeItem::Decode.put(DEFAULT, 0));
    for (msg, reply) in [
        (":DATa:WAVe:SCReen:HEAD?", "\"DATALEN\":150,"),
        (":DECode:COUNt?", "70"),
        (":DECode:DATA? 0", "1,-"),
    ] {
        let mut b = bench();
        (b.facts.stopping, b.facts.decode) = (true, old);
        let mut waits = 0;
        let sent = parts(&mut b, msg, |b, need| {
            if need == Need::Stop {
                waits += 1;
                (b.facts.stopping, b.facts.screen_len, b.facts.decode) = (false, 150, job(0));
            }
            true
        });
        assert!(waits == 1 && sent[0].contains(reply), "{msg}: {waits} waits, {sent:?}");
        b.no_error();
    }
    let mut b = Bench::new();
    (b.facts.stopped, b.facts.stopping, b.facts.screen_available) = (true, true, true);
    (b.fake, b.fake_codes) = (ScreenRead::Ready(&[]), |_| std::vec![1; 600]);
    assert_eq!(b.bytes(":DATa:WAVe:SCReen:CH1?;CH2?").len(), 2 * 604);
    assert_eq!(b.suspensions, 3, "one wait for the stop, one per record");
}

/// `:RUN` in the wait takes the stop back at once: it waits for nothing.
#[test]
fn a_run_in_the_wait_of_a_stop_does_not_wait() {
    let mut b = bench();
    b.facts.stopping = true;
    assert_eq!(b.run(":RUNN RUN"), "");
    assert!(!b.facts.stopped && b.suspensions == 0);
}
