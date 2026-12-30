//! `SETUP2?` / `SETUP3?` replies with a value of its own in every field, as record and as text,
//! read back into the state `--scope` draws; every keyword and refusal of the text form. The
//! console crate's test `setup_records_with_distinct_values` writes the bytes of the records.
use crate::scope_reply::{ScopeState, Ui3, scope_state};
use ui::menu::Setting;

const SETUP: &str = "SETUP tb 10 running false sweep Auto trig 2 lv 0 ch1 on r10 p0 ch2 on r10 p0 depth K4 hpos 0 slope Rising xy 0 mode Sample tac 0 math 0 cpl1 Dc cpl2 Dc probe1 10 probe2 10 dec 12 why off show 0 meas 0 msrc 0 cnt 0 cur 0 0 69 169 110 210 trend 0 seg 0 ";
const SETUP2: &str = "%SETUP2 7ff 2 1 3 4 155 10f0900 100501 1110701 120600 3 9 1 0 1 4 1 1 0 1 2 0 1 25 1004 da04d2 -39 1 c000a -3 2bc -63 1 2a05f200 1\r\n";
const SETUP3: &str = "%SETUP3 5 12345 7 product 9 Saved \"x\" 8 Run\\ning 7f 4 1 2 0 ff 3 fde8 1 8 10 1 5 2 1e240 2 1234 7 9 64 3 0 51 55 3 1235 6 1 2 b 4\r\n";
const TEXT2: &str = "SETUP2 fft on 2 1 3 4 341 r1 0 9 15 1 r2 1 5 16 0 r3 1 7 17 1 r4 0 6 18 0 miss 3 BadFile mask 1 inv 0 1 hold 4 rfr 1 ui 1 0 1 2 0 1 mres 37 4100 pk 1234 -57 1 ln1 10 -3 ln2 700 -99 cf 1 5000000000";
const TEXT3: &str = r#"SETUP3 mp 4 1 2 0 255 3 on 4295032296 sg 8 16 1 5 2 8590058048 ab 12345 product 4660 7 9 12884901988 im 0 81 85 3 4661 6 4 nt 1 "Saved \"x\"" ar 2 bx 11 "Run\\ning""#;

/// The state of one text operand.
pub fn setup_of_reply(text: &str) -> Result<ScopeState, String> {
    scope_state(&[text])
}

/// The detail of the `SETUP3` text `raw`.
pub fn setup3_of_reply(raw: &str) -> Result<Ui3, String> {
    setup_of_reply(&format!("{SETUP}{TEXT2} {raw}")).map(|s| s.ui3.unwrap())
}

fn state_of(records: &[&str]) -> ScopeState {
    scope_state(&[&[SETUP], records].concat()).unwrap()
}

#[test]
fn every_word_of_setup2_reaches_its_field() {
    // the text form is of logs from before the offsets of the peaks
    let text = setup_of_reply(&format!("{SETUP}{TEXT2}")).unwrap();
    for (s, fine) in [(state_of(&[SETUP2]), [-38, 12]), (text, [0, 0])] {
        setup2_state(s, fine);
    }
}

/// `fine`: the offsets of the peak of the run and of CH1.
fn setup2_state(s: ScopeState, fine: [i8; 2]) {
    use scope_core::fft::{Peak, RunPeak, Source, Window};
    let f = s.fft.unwrap();
    assert_eq!((f.source, f.window as u16), (Source::Ch1.with_option(2), Window::Hann as u16));
    assert_eq!((f.size as u16, f.zoom, f.start_bin), (3, 4, 0x155));
    let shown: [_; 4] = std::array::from_fn(|k| s.refs.info(k));
    let refs = shown.map(|i| i.map(|i| [i.source, i.range, i.tb as u8, i.probe]));
    assert_eq!(refs, [[0, 9, 15, 1], [1, 5, 16, 0], [1, 7, 17, 1], [0, 6, 18, 0]].map(Some));
    assert_eq!(s.refs.missing(), Some((3, ui::refs::Missing::BadFile)));
    assert!(s.mask);
    assert_eq!(
        [
            s.user.invert(scope_core::channel::ChannelId::Ch1),
            s.user.invert(scope_core::channel::ChannelId::Ch2)
        ]
        .map(u8::from),
        [0, 1]
    );
    assert_eq!((s.user.hold(), s.user.get(Setting::Refresh)), (4, 1));
    assert_eq!(s.held.to_string(), "menu,seg,image,note");
    assert_eq!(s.mask_counts, Some(scope_core::hold::MaskCounts { failed: 37, tested: 4100 }));
    assert_eq!(
        s.fft_peak,
        Some(RunPeak { peak: Peak { bin: 1234, code: -57, fine: fine[0] }, of_view: true })
    );
    assert_eq!(
        s.fft_lanes,
        [
            Some(Peak { bin: 10, code: -3, fine: fine[1] }),
            Some(Peak { bin: 700, code: -99, fine: 0 })
        ]
    );
    assert_eq!(s.counter, (1, Some(0x1_2a05_f200)));
}

#[test]
fn every_word_of_setup3_reaches_its_field() {
    let text = format!("{SETUP}{TEXT2} {TEXT3}");
    for s in [state_of(&[SETUP2, SETUP3]), setup_of_reply(&text).unwrap()] {
        setup3_detail(s.ui3.unwrap());
    }
}

#[test]
fn setup3_of_a_saved_log_with_the_upgrade_state_reads_the_same() {
    let old = TEXT3.replacen(" sg ", " up 1 sg ", 1);
    setup3_detail(setup3_of_reply(&old).unwrap());
    let old = SETUP3.replacen(" 1 8 10 ", " 1 1 8 10 ", 1);
    setup3_detail(state_of(&[SETUP2, &old]).ui3.unwrap());
}

fn setup3_detail(u: Ui3) {
    assert_eq!((u.path, u.on_ms), ([4, 1, 2, 0, 255, 3], 0x1_0000_fde8));
    let g = u.seg;
    assert_eq!((g.count, g.max, g.held, g.finished, g.k), (8, 16, true, 5, 2));
    assert_eq!(g.ts_clocks, 0x2_0001_e240);
    let about = ("12345".into(), "product".into(), 0x1234, Some((7, 9)), 0x3_0000_0064);
    assert_eq!(u.about, Some(about));
    let i = u.image.unwrap();
    assert_eq!((i.missing, i.ready, i.id, i.map_rev), (false, 0x51, 0x55, 3));
    assert_eq!((i.expect, i.kind), (fpgamap::image::ImageId { id: 0x1235, map_rev: 6 }, Some(4)));
    assert_eq!(u.note, Some((true, "Saved \"x\"".into())));
    assert_eq!(u.armed, Some(2));
    assert_eq!(u.item_note, Some((ui::menu::Act::from_code(11).unwrap(), "Run\\ning".into())));
}

/// `reply` with `from` (in it once) as `to` is refused, the message says `how` ("bad" or
/// "missing") and names `key`.
fn refused_as(how: &str, reply: &str, from: &str, to: &str, key: &str) {
    assert_eq!(reply.matches(from).count(), 1, "{from:?} in {reply:?}");
    let e = setup_of_reply(&reply.replace(from, to)).err();
    let e = e.unwrap_or_else(|| panic!("{from:?} as {to:?} is read"));
    assert!(e.contains(&format!("{how} {key} in ")), "{from:?} as {to:?}: {e}");
}

/// A value that is there but wrong: the message says "bad".
fn refused(reply: &str, from: &str, to: &str, key: &str) {
    refused_as("bad", reply, from, to, key);
}

const ALL_OF_SETUP: &str = "SETUP tb 15 running true sweep Auto trig 1 lv -33 ch1 on r9 p-12 ch2 off r3 p7 depth K8 hpos -2500000 slope Falling xy 1 mode Peak tac 1 math 2 cpl1 Ac cpl2 Gnd probe1 10 probe2 1 dec 291 why peak show 2 meas 2053 msrc 2 cnt 1 cur 3 2 60 150 100 220 trend 1 seg 3";

#[test]
fn every_name_of_the_setup_text_is_read() {
    use scope_core::acq::{Depth, Slope, Sweep};
    use scope_core::decode::job::Idle;
    use scope_core::{fe::Coupling, setup::AcqMode};
    let with = |from: &str, to: &str| {
        assert!(ALL_OF_SETUP.contains(from), "{from}");
        setup_of_reply(&format!("{} {TEXT2}", ALL_OF_SETUP.replace(from, to))).unwrap()
    };
    let s = with("tb 15", "tb 15").setup;
    assert_eq!((s.xy, s.ch[1].range, s.ch[1].pos), (true, 3, 7));
    assert!(!with("running true", "running false").running);
    for v in Sweep::ALL {
        assert_eq!(with("sweep Auto", &format!("sweep {}", v.name())).setup.sweep, v);
    }
    for v in Depth::ALL {
        assert_eq!(with("depth K8", &format!("depth {}", v.name())).setup.depth, v);
    }
    for v in Slope::ALL {
        assert_eq!(with("slope Falling", &format!("slope {}", v.name())).setup.slope, v);
    }
    for v in AcqMode::ALL {
        assert_eq!(with("mode Peak", &format!("mode {}", v.name())).setup.mode, v);
    }
    for v in Coupling::ALL {
        assert_eq!(with("cpl2 Gnd", &format!("cpl2 {}", v.name())).setup.ch[1].coupling, v);
    }
    for v in [None, Some(Idle::Off), Some(Idle::LoopHold), Some(Idle::NoSetup), Some(Idle::Peak)] {
        assert_eq!(with("why peak", &format!("why {}", Idle::word(v))).idle, v);
    }
    assert_eq!(with("why peak", "why inputoff").idle, Some(Idle::InputOff));
}

/// The decode job's idle reason `Idle::Rate` (the timebase is too slow for the bus rate) is a
/// word the firmware sends in `SETUP?` (scope-core decode/job.rs `Idle::word`): the reply is read,
/// not refused.
#[test]
fn why_rate_of_the_setup_text_is_read() {
    use scope_core::decode::job::Idle;
    let text = format!("{} {TEXT2}", ALL_OF_SETUP.replace("why peak", "why rate"));
    assert_eq!(setup_of_reply(&text).unwrap().idle, Some(Idle::Rate));
}

#[test]
fn a_bad_value_of_the_setup_text_is_refused() {
    let t = format!("{ALL_OF_SETUP} {TEXT2}");
    for (from, to, key) in [
        ("tb 15", "tb x", "tb"),
        ("tb 15", "tb 35", "tb"),
        ("tb 15", "tb 256", "tb"),
        ("tb 15", "zz 15", "zz"),
        ("running true", "running True", "running"),
        ("running true", "running yes", "running"),
        ("xy 1", "xy 2", "xy"),
        ("tac 1", "tac on", "tac"),
        ("cnt 1", "cnt 2", "cnt"),
        ("trend 1", "trend true", "trend"),
        ("ch2 off", "ch2 ON", "ch2"),
        ("sweep Auto", "sweep auto", "sweep"),
        ("trig 1", "trig 3", "trig"),
        ("trig 1", "trig 0", "trig"),
        ("lv -33", "lv x", "lv"),
        ("ch1 on r9", "ch1 on 9", "ch1"),
        ("r3 p7", "r3 7", "ch2"),
        ("depth K8", "depth K9", "depth"),
        ("hpos -2500000", "hpos -", "hpos"),
        ("slope Falling", "slope Both", "slope"),
        ("mode Peak", "mode Average", "mode"),
        ("math 2", "math x", "math"),
        ("cpl2 Gnd", "cpl2 GND", "cpl2"),
        ("probe1 10", "probe1 100", "probe1"),
        ("dec 291", "dec 65536", "dec"),
        ("why peak", "why xx", "why"),
        ("show 2", "show x", "show"),
        ("meas 2053", "meas x", "meas"),
        ("msrc 2", "msrc x", "msrc"),
        ("cur 3 2 60", "cur 3 2 x", "cur"),
        ("seg 3", "seg x", "seg"),
        ("seg 3", "seg", "seg"),
    ] {
        refused(&t, from, to, key);
    }
    refused_as("missing", &t, "running true ", "", "running");
    for t in ["", "SETUP3", TEXT2, &format!("SETUPX tb 1 {TEXT2}")] {
        assert!(setup_of_reply(t).err().unwrap().contains("not a SETUP? reply"), "{t}");
    }
}

/// The picture of a unit names a saved spectrum as one, drawn or not, with its Hz per division.
#[test]
fn a_ref_slot_of_a_spectrum_reaches_the_picture() {
    use scope_core::{ref_shown::ShownRef, refwave::HzPerDiv};
    let hz = |exp| HzPerDiv { digits: 50_000u16.to_le_bytes(), exp };
    for (word, slot) in [
        (0xc350_0002_u32, ShownRef::Spectrum(hz(0))),
        (0xc350_fd03, ShownRef::HiddenSpectrum(hz(-3))),
    ] {
        assert_eq!(console::reply::fields::ref_bytes(slot), word.to_le_bytes());
        let s = state_of(&[&SETUP2.replace("10f0900", &format!("{word:x}"))]);
        assert_eq!(s.refs.slot(0), Some(slot));
    }
}

/// A saved REF slot's time base counts 0 to 34 (`Tb`): 34 is taken, 35 is refused as a bad word of
/// that slot (console reply/fields.rs `Info::take`), in the SETUP2 text and in the SETUP2 record.
#[test]
fn a_ref_slot_time_base_past_the_slowest_step_is_refused() {
    let text = format!("{SETUP}{TEXT2}");
    let slowest = setup_of_reply(&text.replace("r1 0 9 15 1", "r1 0 9 34 1")).unwrap();
    assert_eq!(slowest.refs.info(0).map(|i| i.tb), Some(scope_core::timebase::Tb::SLOWEST));
    refused(&text, "r1 0 9 15 1", "r1 0 9 35 1", "r1");
    // the record word is source | range << 8 | tb << 16 | probe << 24 (0x10f0900: tb 15)
    let slowest = state_of(&[&SETUP2.replace("10f0900", "1220900")]);
    assert_eq!(slowest.refs.info(0).map(|i| i.tb), Some(scope_core::timebase::Tb::SLOWEST));
    let past = SETUP2.replace("10f0900", "1230900");
    assert!(scope_state(&[SETUP, &past]).is_err(), "tb 35 in the SETUP2 record is read");
}

#[test]
fn a_bad_value_of_the_setup2_text_is_refused() {
    let t = format!("{SETUP}{TEXT2}");
    for (from, to, key) in [
        ("fft on", "fft maybe", "fft"),
        ("fft on 2 1", "fft on 2 3", "fft"),
        ("fft on 2 1 3", "fft on 2 1 200", "fft"),
        ("r1 0", "r1 x", "r1"),
        ("miss 3 BadFile", "miss 3 Gone", "miss"),
        ("mask 1", "mask -", "mask"),
        ("inv 0 1", "inv", "inv"),
        ("hold 4", "hold x", "hold"),
        ("rfr 1", "rfr x", "rfr"),
        ("rfr 1", "rfr 256", "rfr"),
        ("miss 3 BadFile", "miss 4 BadFile", "miss"),
        ("rfr 1", "zz 1", "zz"),
        ("ui 1 0 1 2", "ui 1 0 1 3", "ui"),
        ("ui 1 0", "ui 2 0", "ui"),
        ("mres 37 4100 ", "", "mres"),
        ("pk 1234 -57 1 ", "", "pk"),
        ("pk 1234 -57", "pk 1234 x", "pk"),
        ("ln1 10 -3 ", "", "ln1"),
        ("ln2 700 -99 ", "", "ln2"),
        ("ln2 700 -99", "ln2 700 x", "ln2"),
        (" cf 1 5000000000", "", "cf"),
        ("cf 1 5000000000", "cf 1 x", "cf"),
    ] {
        refused(&t, from, to, key);
    }
    for (from, to) in [("4 341", "4"), ("9 15 1", "9 15"), ("37 4100", "37"), ("-57 1", "-57")] {
        assert!(setup_of_reply(&t.replace(from, to)).is_err(), "{from} as {to}");
    }
    use ui::refs::Missing;
    for m in Missing::ALL {
        let s = setup_of_reply(&t.replace("BadFile", m.name())).unwrap();
        assert_eq!(s.refs.missing(), Some((3, m)));
    }
}

#[test]
fn a_bad_value_of_the_setup3_text_is_refused() {
    let t = format!("{SETUP}{TEXT2} {TEXT3}");
    for (from, to, key) in [
        ("mp 4", "mp x", "mp"),
        ("mp 4", "mp 256", "mp"),
        ("on 4295032296", "on x", "on"),
        ("sg 8", "zz 1 sg 8", "zz"),
        ("sg 8", "sg x", "sg"),
        ("im 0", "im x", "im"),
        (r#"nt 1 "Saved \"x\"" "#, "", "nt"),
        ("ar 2", "ar x", "ar"),
        ("ar 2 ", "", "ar"),
        ("bx 11", "bx 99", "bx"),
        ("bx 11 \"Run\\\\ning\"", "", "bx"),
        ("ning\"", "ning", "bx"),
        ("ning\"", "ning\" zz 1", "zz"),
    ] {
        refused(&t, from, to, key);
    }
    for (from, to) in [
        ("2 8590058048", "2"),
        ("x\\\"\"", "x"),
        ("7 9 12884901988", "7 9"),
        ("85 3 4661 6 4", "85 3"),
    ] {
        assert!(setup_of_reply(&t.replace(from, to)).is_err(), "{from} as {to}");
    }
}

/// Every enum value goes name -> value -> name, and a name is the `Debug` word the console prints
/// in `SETUP?` and `rawrec` writes into logs (a rename of a variant changes the text format).
#[test]
fn every_enum_value_goes_name_to_value_to_name() {
    use scope_core::{
        acq::{Depth, Slope, Sweep},
        fe::Coupling,
        setup::AcqMode,
    };
    use std::fmt::Debug;
    use ui::refs::Missing;
    fn round<T: Copy + PartialEq + Debug>(
        all: &[T],
        name: fn(T) -> &'static str,
        from_name: fn(&str) -> Option<T>,
    ) {
        for (i, &v) in all.iter().enumerate() {
            assert_eq!(name(v), format!("{v:?}"));
            assert_eq!(from_name(name(v)), Some(v));
            assert_eq!(all.iter().position(|&w| name(w) == name(v)), Some(i), "{v:?} twice");
        }
        assert_eq!(from_name("no such name"), None);
        assert_eq!(from_name(""), None);
    }
    round(&Sweep::ALL, Sweep::name, Sweep::from_name);
    round(&Depth::ALL, Depth::name, Depth::from_name);
    round(&Slope::ALL, Slope::name, Slope::from_name);
    round(&AcqMode::ALL, AcqMode::name, AcqMode::from_name);
    round(&Coupling::ALL, Coupling::name, Coupling::from_name);
    round(&Missing::ALL, Missing::name, Missing::from_name);
    for (word, m) in Missing::ALL.into_iter().enumerate() {
        assert_eq!(m as usize, word, "{m:?}: the wire word is the position");
    }
}

/// The keys of a whole `SETUP?` text in the order the fw writes them (console reply/keys.rs).
const SETUP_KEYS: [&str; 27] = [
    "tb", "running", "sweep", "trig", "lv", "ch1", "ch2", "depth", "hpos", "slope", "xy", "mode",
    "tac", "math", "cpl1", "cpl2", "probe1", "probe2", "dec", "why", "show", "meas", "msrc", "cnt",
    "cur", "trend", "seg",
];

/// A `SETUP` text cut after any key (and after any word of a key) is refused, the message names the
/// first key the reply lacks.
#[test]
fn a_cut_setup_text_is_refused_naming_the_missing_key() {
    let words: Vec<&str> = ALL_OF_SETUP.split_whitespace().collect();
    let at: Vec<usize> = (1..words.len()).filter(|&i| SETUP_KEYS.contains(&words[i])).collect();
    assert_eq!(at.len(), SETUP_KEYS.len(), "one position per key");
    for (n, &i) in at.iter().enumerate() {
        let cut = format!("{} {TEXT2}", words[..i].join(" "));
        let e = setup_of_reply(&cut).err().unwrap_or_else(|| panic!("cut before {}", words[i]));
        assert!(e.contains(&format!("missing {}", SETUP_KEYS[n])), "cut before {}: {e}", words[i]);
    }
    for n in 1..words.len() {
        let cut = format!("{} {TEXT2}", words[..n].join(" "));
        assert!(setup_of_reply(&cut).is_err(), "cut after {}", words[n - 1]);
    }
    assert!(setup_of_reply(&format!("{ALL_OF_SETUP} {TEXT2}")).is_ok());
}
