//! Host tests of a generator file selection that ends without its file (FWHOST harness: the fw's
//! own passes on a RAM drive): what the error queue holds then, and what the generator plays.
use crate::console_cmd::host_harness::{Harness, drive_with};
use scope_core::gen::{Arb, Shape};

const NO_ERROR: &str = "0,\"No error\"";
const NOT_FOUND: &str = "-256,\"File name not found\"";
const NOT_LOADED: &str = "-250,\"Mass storage error\"";

/// A generator on Sine, output on, on a drive with `files`.
fn playing_sine(files: &[(&str, &[u8])]) -> Harness {
    let mut h = Harness::boot(drive_with(files));
    h.line(":FUNC SIN;:CHAN ON");
    assert_eq!(errors(&mut h), [NO_ERROR; 2]);
    h
}

/// The next two entries of the error queue.
fn errors(h: &mut Harness) -> [String; 2] {
    core::array::from_fn(|_| h.line(":SYST:ERR?").trim().to_string())
}

/// The shape the generator is set to, and its output.
fn playing(h: &Harness) -> (Shape, bool) {
    let g = h.s.acq.app.gen_settings();
    (g.shape(), g.on)
}

/// A script that asks for an arbitrary wave learns from `:SYSTem:ERRor?` that the shape before
/// plays instead of it.
#[test]
fn fwhost_a_file_selected_by_a_message_reports_its_failure_once() {
    let mut h = playing_sine(&[("ARB1.CSV", b"not a number\n")]);
    let sine = playing(&h);
    h.line(":FUNC FILE3;:CHAN ON");
    assert_eq!(errors(&mut h), [NOT_FOUND, NO_ERROR]);
    assert_eq!(playing(&h), sine);

    h.line(":FUNC FILE1");
    assert_eq!(errors(&mut h), [NOT_LOADED, NO_ERROR]);
    assert_eq!(playing(&h), sine);

    // both in one pass: the table never held FILE2, its replay fails too and built-in 0 plays
    h.line(":FUNC FILE2\n:FUNC FILE3");
    assert_eq!(playing(&h), (Shape::Arb(Arb::ALL[0]), true));
    assert_eq!(errors(&mut h), [NOT_FOUND, NO_ERROR]);
}

/// The FPGA configuration is loaded anew while the file is read: the file does not play.
#[test]
fn fwhost_a_file_load_that_a_reload_ends_reports_it_once() {
    let long = "0.500000000\n".repeat(8192); // read in more passes than a line takes
    let mut h = playing_sine(&[("ARB1.CSV", long.as_bytes())]);
    h.line(":FUNC FILE1");
    assert!(h.s.files.arb.loading());
    let s = &mut h.s;
    let loaded = fpgamap::image::Reloaded::Loaded;
    crate::pass::image::cold::after_reload(s.hw, s.acq, s.ui, s.files, loaded);
    h.passes(1); // the file pass follows the reload
    assert_eq!(errors(&mut h), [NOT_LOADED, NO_ERROR]);
}

/// The user at the scope sees the note: a key leaves nothing in the queue of a script.
#[cfg(feature = "debug-cmds")]
#[test]
fn fwhost_a_file_selected_by_a_key_queues_no_error() {
    let mut h = playing_sine(&[]);
    h.line(":FUNC X2;:MOD AG"); // the last built-in Type: the next one is FILE1
    let before = playing(&h);
    for key in ["KEY F4", "KEY F4", "KEY F4", "KEY F2"] {
        h.line(key); // down to the row Type, its next value
    }
    assert_eq!((h.s.ui.note.text(), playing(&h)), (Some("No file"), before));
    assert_eq!(errors(&mut h), [NO_ERROR; 2]);
}
