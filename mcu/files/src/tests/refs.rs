//! Host tests of the REF glue (`RefIo::key_event`, `image_loaded`, `query`, `Missing::Empty`). The
//! harness is the parent module's (`Ram`, `file`, `without`, `readout`).
use super::*;
use crate::refs::{RefIo, RefQuery, TakeRunView};
use fpgamap::regs::addr::REF_SHOW;
use scope_core::channel::ChannelId;
use scope_core::ref_shown::{Band, Missing, RefKey, RefSaved};
use scope_core::refwave::{COLS, Stale};
use scope_core::spans::{SPAN_COLS, Span};
use scope_core::timebase::Tb;
use scope_core::user::{Setting, UserSettings};

struct Run {
    setup: Setup,
    picture_tb: Tb,
    spans: [[Span; SPAN_COLS]; 2],
}

impl TakeRunView for Run {
    fn settled(&self) -> bool {
        true
    }
    fn setup(&self) -> Option<&Setup> {
        Some(&self.setup)
    }
    fn picture_tb(&self) -> Option<Tb> {
        Some(self.picture_tb)
    }
    fn trace(&self, ch: ChannelId) -> &[Span] {
        &self.spans[ch as usize]
    }
    fn tips(&self) -> &[Span] {
        &[]
    }
    fn spectrum(
        &self,
        _: ChannelId,
    ) -> Option<(scope_core::fft::Source, scope_core::refwave::SpectrumView)> {
        None
    }
    fn view_key(&self) -> fpgamap::take_run::ViewKey {
        fpgamap::take_run::ViewKey::default()
    }
}

fn run_of(setup: &Setup) -> Run {
    let mut spans = [[Span { top: 0, bottom: 0 }; SPAN_COLS]; 2];
    for (c, s) in spans[0].iter_mut().enumerate() {
        *s = Span { top: (c % 50) as i8, bottom: -((c % 40) as i8) };
    }
    Run { setup: *setup, picture_tb: setup.tb, spans }
}

type RefBus = fpga_model::RegFile<fpga_model::Answers>;

/// The scope image's id rows (REF layer present).
fn ref_fpga() -> RefBus {
    use fpgamap::regs;
    fpga_model::RegFile::with(fpga_model::Answers::new(&[
        (regs::addr::FPGA_READY, 1),
        (regs::addr::IMAGE_ID, regs::IMAGE_ID_V3),
        (regs::addr::MAP_REV, regs::MAP_REV_V3),
        (regs::addr::IMAGE_KIND, regs::image_kind::PRODUCT_WORD),
    ]))
}

fn ref_io(d: &mut Ram) -> RefIo {
    let mut io = RefIo::new();
    let mut buf = [0u8; fat::SECTOR];
    io.open(d, &mut buf);
    io
}

/// A RefIo whose slot `slot` holds a saved wave and is shown (Save does both).
fn saved(d: &mut Ram, f: &mut RefBus, u: &mut UserSettings, slot: u8) -> RefIo {
    let mut io = ref_io(d);
    u.set(Setting::RefSlot, slot);
    let setup = Setup::default();
    assert!(io.request_save(u, 0, readout()));
    let end = io.poll_save(&run_of(&setup), Some(&setup), u, 10, d, f).expect("the save ended");
    assert_eq!(end.note, RefSaved::Shown);
    end.menu.expect("the saved slot is shown").apply(u);
    assert_eq!(io.shown().mask(), 1 << slot);
    io
}

/// A reference saved from a stopped record looked at closer has the time base of the picture: its
/// label else gives a wrong time per division.
#[test]
fn a_reference_of_a_zoomed_record_has_the_time_base_of_the_picture() {
    let (mut d, mut f, u) = (ram(), ref_fpga(), UserSettings::default());
    let mut io = ref_io(&mut d);
    let setup = Setup { tb: Tb::Ms2, ..Setup::default() };
    let run = Run { picture_tb: Tb::Us10, ..run_of(&setup) };
    assert!(io.request_save(&u, 0, readout()));
    let end = io.poll_save(&run, Some(&setup), &u, 10, &mut d, &mut f).expect("the save ended");
    assert_eq!(end.note, RefSaved::Shown);
    assert_eq!(io.shown().info(0).map(|i| i.tb), Some(Tb::Us10));
}

fn key(
    io: &mut RefIo,
    key: RefKey,
    u: &mut UserSettings,
    d: &mut Ram,
    f: &mut impl fpgamap::Bus,
) -> (bool, bool) {
    let r = io.key_event(key, u, d, f);
    if let Some(w) = r.menu {
        w.apply(u);
    }
    (r.io, r.redraw)
}

#[test]
fn ref_display_on_an_empty_slot_reports_missing_empty_and_shows_nothing() {
    let (mut d, mut f, mut u) = (ram(), ref_fpga(), UserSettings::new());
    let mut io = ref_io(&mut d);
    u.set(Setting::RefSlot, 1);
    let (used, redraw) = key(&mut io, RefKey::Display(true), &mut u, &mut d, &mut f);
    assert!(used, "Display On accessed the drive");
    assert!(
        matches!(io.shown().missing(), Some((1, Missing::Empty))),
        "an empty slot names R2 and Missing::Empty"
    );
    assert_eq!(io.shown().mask(), 0, "nothing shown");
    assert_eq!(u.get(Setting::RefDisplay), 0, "the menu value falls back to Off");
    assert_eq!(f.writes_to(REF_SHOW), 0, "no REF layer write for a slot with no wave");
    assert!(redraw, "the info line asks a redraw");
}

#[test]
fn ref_display_on_names_usb_busy_for_a_held_drive_and_no_layer_on_a_foreign_image() {
    let (mut d, mut f, mut u) = (ram(), ref_fpga(), UserSettings::new());
    let mut io = ref_io(&mut d);
    d.refuse = true;
    key(&mut io, RefKey::Display(true), &mut u, &mut d, &mut f);
    assert!(
        matches!(io.shown().missing(), Some((0, Missing::UsbBusy))),
        "a host transfer holding the block"
    );
    d.refuse = false;
    let mut foreign = fpga_model::RegFile::default();
    key(&mut io, RefKey::Display(true), &mut u, &mut d, &mut foreign);
    assert!(
        matches!(io.shown().missing(), Some((0, Missing::NoLayer))),
        "no REF layer on another image"
    );
    assert!(foreign.writes().is_empty(), "nothing written to a foreign image");
}

/// The ref_show value last written to the FPGA.
fn ref_show(f: &RefBus) -> u16 {
    f.writes().iter().rev().find(|w| w.0 == REF_SHOW).expect("written").1
}

/// Hold = Mask is switched off while the PC transfers on the drive: R4, shown before, comes back
/// when the drive is free again and Display stays On; a record that cannot be read turns Display
/// Off.
#[test]
fn r4_returns_after_the_mask_when_the_drive_is_free_again() {
    let (mut d, mut f, mut u) = (ram(), ref_fpga(), UserSettings::new());
    let mut io = saved(&mut d, &mut f, &mut u, 3);
    assert!(io.mask_band_show(&mut f, [0u16; COLS]));
    d.refuse = true;
    for _ in 0..3 {
        assert_eq!(io.mask_band_end(&u, &mut d, &mut f), None);
        assert_eq!(ref_show(&f), 0, "the band is gone");
    }
    d.refuse = false;
    let menu = io.mask_band_end(&u, &mut d, &mut f).expect("R4 is back");
    assert_eq!((menu.display, io.shown().mask(), ref_show(&f)), (1, 8, 8));
    assert_eq!((io.shown().band(), io.shown().missing()), (Band::None, None));

    assert!(io.mask_band_show(&mut f, [0u16; COLS]));
    d.present = false;
    let menu = io.mask_band_end(&u, &mut d, &mut f).expect("the reload ended");
    assert_eq!((menu.display, io.shown().mask(), ref_show(&f)), (0, 0, 0));
    assert_eq!(io.shown().band(), Band::None);
}

/// A saved NREF.BIN keeps its words biased by 128 (a record saved before the REF layer took signed
/// spans still loads): Display On reads the file and uploads the signed span words of the layer.
#[test]
fn ref_display_on_uploads_the_signed_words_of_the_biased_record() {
    use super::save::slot_words;
    use fpgamap::regs::addr::SPAN_DATA;
    let (mut d, mut f, mut u) = (ram(), ref_fpga(), UserSettings::new());
    let mut io = saved(&mut d, &mut f, &mut u, 1);
    // the record holds the biased words: spans (top 0, bottom 0), (1, -1), (2, -2) of `run_of` as
    // 0x8080, 0x817F, 0x827E
    let first = |d: &mut Ram| slot_words(d, 1).expect("the saved slot")[..3].to_vec();
    assert_eq!(first(&mut d), [0x8080, 0x817F, 0x827E]);
    let before = f.writes().len();
    key(&mut io, RefKey::Display(false), &mut u, &mut d, &mut f);
    let off = f.writes().len();
    key(&mut io, RefKey::Display(true), &mut u, &mut d, &mut f);
    assert!(before < off && io.shown().mask() == 1 << 1);
    let sent: Vec<u16> =
        f.writes()[off..].iter().filter(|w| w.0 == SPAN_DATA).map(|w| w.1).collect();
    assert_eq!(sent.len(), 300);
    assert_eq!(sent[..3], [0x0000, 0x01FF, 0x02FE], "signed: the top bit of each byte flipped");
    let want: Vec<u16> = run_of(&Setup::default()).spans[0].iter().map(|s| s.port_word()).collect();
    assert_eq!(sent, want, "the layer holds the span words as a live lane would");
}

#[test]
fn ref_key_event_off_hides_the_slot_on_reloads_it_and_a_target_key_touches_no_drive() {
    let (mut d, mut f, mut u) = (ram(), ref_fpga(), UserSettings::new());
    let mut io = saved(&mut d, &mut f, &mut u, 2);
    let shows = f.writes_to(REF_SHOW);
    let (used, redraw) = key(&mut io, RefKey::Display(false), &mut u, &mut d, &mut f);
    assert!(
        used && io.shown().mask() == 0 && io.shown().info(2).is_none(),
        "Display Off hides the saved slot"
    );
    assert_eq!(f.writes_to(REF_SHOW), shows + 1, "one ref_show write");
    assert_eq!(u.get(Setting::RefDisplay), 0);
    assert!(redraw);
    let (used, _) = key(&mut io, RefKey::Display(true), &mut u, &mut d, &mut f);
    assert!(
        used && io.shown().mask() == 1 << 2 && io.shown().missing().is_none(),
        "Display On reloads slot R3 from NREF.BIN"
    );
    assert_eq!(u.get(Setting::RefDisplay), 1, "the menu value = the mask bit");
    // Target -> R4 (not shown): Display re-synced to Off without any drive access (every lend would
    // be refused)
    d.grants = Some(0);
    u.set(Setting::RefSlot, 3);
    let (used, redraw) = key(&mut io, RefKey::Target, &mut u, &mut d, &mut f);
    assert!(!used, "a Target change does no drive access");
    assert_eq!(
        (u.get(Setting::RefDisplay), io.shown().mask()),
        (0, 1 << 2),
        "Display follows R4's bit, R3 stays shown"
    );
    assert!(redraw);
    // any other event: no redraw and no drive access while nothing is missing
    let (used, _) = key(&mut io, RefKey::Other { on_reference: false }, &mut u, &mut d, &mut f);
    assert!(!used);
}

#[test]
fn ref_image_loaded_clears_the_shown_slots_and_drops_a_pending_save() {
    let (mut d, mut f, mut u) = (ram(), ref_fpga(), UserSettings::new());
    let mut io = saved(&mut d, &mut f, &mut u, 2);
    assert!(io.request_save(&u, 0, readout()));
    assert!(io.save_waiting());
    let shows = f.writes_to(REF_SHOW);
    io.image_loaded(&mut f, &u).apply(&mut u);
    assert_eq!(io.shown().mask(), 0, "nothing shown after an image load");
    assert!(!io.save_waiting(), "the pending Save is dropped");
    assert_eq!(u.get(Setting::RefDisplay), 0, "the menu re-synced");
    assert_eq!(f.writes_to(REF_SHOW), shows + 1, "ref_show written once");
    assert_eq!(f.writes().last(), Some(&(REF_SHOW, 0)), "ref_show = 0");
    // another image: the state is cleared, no REF register is written
    let mut io = saved(&mut d, &mut f, &mut u, 1);
    let mut foreign = fpga_model::RegFile::default();
    io.image_loaded(&mut foreign, &u).apply(&mut u);
    assert_eq!(io.shown().mask(), 0);
    assert!(foreign.writes().is_empty(), "a foreign image has no REF registers");
}

/// The fields of the REF? query data as one line (a test dump of the files data, not the console
/// line: the mapping onto console::reply::refs is tested in fw console_cmd file_lines).
fn ref_fields(q: RefQuery) -> std::string::String {
    let mut s = std::format!("mask {:x}", q.mask);
    for (n, slot) in q.read_slots().iter().enumerate() {
        match slot {
            Ok((i, crc)) => {
                s += &std::format!(
                    " R{} CH{} range {} tb {} probe {} crc {:08x}",
                    n + 1,
                    i.source + 1,
                    i.range,
                    i.tb.index(),
                    i.probe,
                    crc
                );
            }
            Err(Stale::Empty) => s += &std::format!(" R{} -", n + 1),
            Err(Stale::OtherFormat) => s += &std::format!(" R{} format", n + 1),
            Err(Stale::Lost) => s += &std::format!(" R{} lost", n + 1),
        }
    }
    if let Some(e) = q.err {
        s += &std::format!(" ERR {e}");
    }
    s
}

#[test]
fn ref_query_lists_empty_and_saved_slots_and_names_a_busy_or_missing_drive() {
    let (mut d, mut f, mut u) = (ram(), ref_fpga(), UserSettings::new());
    let mut io = ref_io(&mut d);
    assert_eq!(ref_fields(io.query(&mut d)), "mask 0 R1 - R2 - R3 - R4 -", "four empty slots");
    let mut io = saved(&mut d, &mut f, &mut u, 2);
    let info = io.shown().info(2).unwrap();
    let q = ref_fields(io.query(&mut d));
    let want = std::format!(
        "mask 4 R1 - R2 - R3 CH{} range {} tb {} probe {} crc ",
        info.source + 1,
        info.range,
        info.tb.index(),
        info.probe
    );
    let (head, crc) = q.split_at(want.len().min(q.len()));
    assert_eq!(head, want, "the saved slot lists its source, range, tb, probe");
    let (crc, tail) = crc.split_once(' ').unwrap();
    assert!(
        crc.len() == 8 && crc.bytes().all(|c| c.is_ascii_hexdigit()) && tail == "R4 -",
        "{q:?}"
    );
    // the lend refused at the third slot: the slots read so far, then ERR
    d.grants = Some(2);
    assert_eq!(ref_fields(io.query(&mut d)), "mask 4 R1 - R2 - ERR drive busy");
    d.grants = None;
    d.refuse = true;
    assert_eq!(ref_fields(io.query(&mut d)), "mask 4 ERR drive busy");
    d.refuse = false;
    d.present = false;
    assert_eq!(ref_fields(io.query(&mut d)), "mask 4 ERR No drive");
}

/// The REF? query data (empty, one saved slot with its CRC, refused mid-way, refused, no drive),
/// the fields of the console lines (the fw file_lines tests pin the lines of the same fields).
#[test]
fn ref_query_reply_lines_recorded() {
    let (mut d, mut f, mut u) = (ram(), ref_fpga(), UserSettings::new());
    let mut io = ref_io(&mut d);
    assert_eq!(ref_fields(io.query(&mut d)), "mask 0 R1 - R2 - R3 - R4 -");
    let mut io = saved(&mut d, &mut f, &mut u, 2);
    assert_eq!(
        ref_fields(io.query(&mut d)),
        "mask 4 R1 - R2 - R3 CH1 range 10 tb 15 probe 1 crc ab5144bb R4 -"
    );
    d.grants = Some(3);
    assert_eq!(
        ref_fields(io.query(&mut d)),
        "mask 4 R1 - R2 - R3 CH1 range 10 tb 15 probe 1 crc ab5144bb ERR drive busy"
    );
    d.grants = None;
    d.refuse = true;
    assert_eq!(ref_fields(io.query(&mut d)), "mask 4 ERR drive busy");
    d.refuse = false;
    d.present = false;
    assert_eq!(ref_fields(io.query(&mut d)), "mask 4 ERR No drive");
}

/// What a store that cannot open shows (D2 causes): Display On names `text` for R2 and shows
/// nothing, Save ends with `text`, `REF?` ends with ERR `text`; the Ram disk is neither written nor
/// changed by any of it.
fn assert_no_store_names(d: &mut Ram, writes_before_open: u32, text: &str, cause: Missing) {
    let image = d.d.clone();
    let mut f = ref_fpga();
    let mut u = UserSettings::new();
    let mut io = ref_io(d);
    u.set(Setting::RefSlot, 1);
    key(&mut io, RefKey::Display(true), &mut u, d, &mut f);
    let (slot, why) = io.shown().missing().expect("Display On named a cause");
    assert_eq!((slot, why, why.text()), (1, cause, text), "the info line reads R2: {text}");
    assert_eq!(
        (io.shown().mask(), u.get(Setting::RefDisplay)),
        (0, 0),
        "nothing shown, Display back to Off"
    );
    assert_eq!(f.writes_to(REF_SHOW), 0);
    let setup = Setup::default();
    assert!(io.request_save(&u, 0, readout()));
    let end =
        io.poll_save(&run_of(&setup), Some(&setup), &u, 10, d, &mut f).expect("the save ended");
    assert_eq!((end.note.text(), end.menu.is_none()), (text, true), "the Save item box");
    assert_eq!(ref_fields(io.query(d)), std::format!("mask 0 ERR {text}"));
    assert_eq!(d.writes, writes_before_open, "open, Display On, Save and REF? wrote nothing");
    assert!(d.d == image, "the volume is byte for byte as found");
}

fn system_dir(d: &mut Ram) -> (fat::Volume, [u8; fat::SECTOR]) {
    let v = fat::Volume::mount(d).unwrap();
    let mut buf = [0u8; fat::SECTOR];
    if v.lookup(d, "SYSTEM").unwrap().is_none() {
        v.mkdir(d, &mut buf, "", "SYSTEM").unwrap();
    }
    (v, buf)
}

#[test]
fn ref_bad_nref_file_of_another_size_is_named_and_left_alone() {
    let mut d = ram();
    let (v, mut buf) = system_dir(&mut d);
    v.create(&mut d, &mut buf, "SYSTEM", "NREF.BIN", 3).unwrap();
    let n = d.writes;
    assert_no_store_names(&mut d, n, "Bad NREF.BIN", Missing::BadFile);
}

#[test]
fn ref_bad_nref_directory_is_named_and_left_alone() {
    let mut d = ram();
    let (v, mut buf) = system_dir(&mut d);
    v.mkdir(&mut d, &mut buf, "SYSTEM", "NREF.BIN").unwrap();
    let n = d.writes;
    assert_no_store_names(&mut d, n, "Bad NREF.BIN", Missing::BadFile);
}

#[test]
fn ref_blank_volume_reads_drive_error() {
    let mut d = ram();
    d.d.fill(0);
    assert_no_store_names(&mut d, 0, "Drive error", Missing::DriveError);
}

#[test]
fn ref_full_drive_reads_drive_full_and_a_second_open_writes_nothing() {
    let mut d = ram();
    super::save::fill_up(&mut d);
    assert!(file(&mut d, "SYSTEM/NREF.BIN").is_none());
    let n = d.writes;
    let mut io = RefIo::new();
    let mut buf = [0u8; fat::SECTOR];
    io.open(&mut d, &mut buf);
    assert_eq!(d.writes, n, "a full drive: the create fails before it writes a sector");
    io.open(&mut d, &mut buf);
    assert_eq!(d.writes, n, "the boot retry writes nothing either");
    let w = d.writes;
    assert_no_store_names(&mut d, w, "Drive full", Missing::DriveFull);
}

#[test]
fn ref_no_flash_reads_no_drive() {
    let mut d = ram();
    d.present = false;
    assert_no_store_names(&mut d, 0, "No drive", Missing::NoDrive);
}

/// Rewrites cluster `slot` of the saved NREF.BIN through `edit` (a host or a bit flip changing the
/// stored bytes).
fn edit_slot(d: &mut Ram, slot: u32, edit: impl FnOnce(&mut [u8; fat::SECTOR])) {
    let v = fat::Volume::mount(d).unwrap();
    let e = v.lookup(d, "SYSTEM/NREF.BIN").unwrap().unwrap();
    let mut b = [0u8; fat::SECTOR];
    v.read(d, &e, slot * fat::SECTOR as u32, &mut b).unwrap();
    edit(&mut b);
    v.write_block(d, "SYSTEM", &e, slot, &b).unwrap();
}

/// Display On of the Target slot `slot` on a fresh RefIo: what the info line names, and that
/// nothing is shown.
fn display_on_names(
    d: &mut Ram,
    slot: u8,
    cause: Missing,
    text: &str,
) -> (RefIo, UserSettings, RefBus) {
    let (mut f, mut u) = (ref_fpga(), UserSettings::new());
    let mut io = ref_io(d);
    u.set(Setting::RefSlot, slot);
    let before = (d.writes, d.d.clone());
    key(&mut io, RefKey::Display(true), &mut u, d, &mut f);
    let (n, why) = io.shown().missing().expect("Display On named a cause");
    assert_eq!((n, why, why.text()), (slot, cause, text), "R{}: {text}", slot + 1);
    assert_eq!((io.shown().mask(), u.get(Setting::RefDisplay)), (0, 0));
    assert_eq!(d.writes, before.0, "Display On writes nothing");
    assert!(d.d == before.1, "the file is as found");
    (io, u, f)
}

#[test]
fn ref_lost_slot_is_named_and_a_save_into_it_shows_it_again() {
    let (mut d, mut f, mut u) = (ram(), ref_fpga(), UserSettings::new());
    drop(saved(&mut d, &mut f, &mut u, 0));
    edit_slot(&mut d, 0, |b| b[100] ^= 1); // one word byte flipped, the CRC does not match
    let (mut io, mut u, mut f) = display_on_names(&mut d, 0, Missing::Lost, "Waveform lost");
    assert_eq!(ref_fields(io.query(&mut d)), "mask 0 R1 lost R2 - R3 - R4 -");
    let setup = Setup::default();
    assert!(io.request_save(&u, 0, readout()));
    let end = io
        .poll_save(&run_of(&setup), Some(&setup), &u, 10, &mut d, &mut f)
        .expect("the save ended");
    assert_eq!(end.note, RefSaved::Shown);
    end.menu.expect("the saved slot is shown").apply(&mut u);
    assert_eq!((io.shown().mask(), u.get(Setting::RefDisplay), io.shown().missing()), (1, 1, None));
}

#[test]
fn ref_other_version_slot_reads_other_format_and_is_not_rewritten() {
    let (mut d, mut f, mut u) = (ram(), ref_fpga(), UserSettings::new());
    drop(saved(&mut d, &mut f, &mut u, 0));
    edit_slot(&mut d, 0, |b| {
        let v = u16::from_le_bytes([b[4], b[5]]) + 1;
        b[4..6].copy_from_slice(&v.to_le_bytes());
        let crc = crc32::crc32(0, &b[..scope_core::refwave::RECORD_LEN - 4]);
        // a valid CRC of the new version
        b[scope_core::refwave::RECORD_LEN - 4..scope_core::refwave::RECORD_LEN]
            .copy_from_slice(&crc.to_le_bytes());
    });
    let (mut io, _, _) = display_on_names(&mut d, 0, Missing::OtherFormat, "Other format");
    let before = (d.writes, d.d.clone());
    assert_eq!(ref_fields(io.query(&mut d)), "mask 0 R1 format R2 - R3 - R4 -");
    assert!(d.writes == before.0 && d.d == before.1, "the query rewrote nothing");
}

#[test]
fn ref_zeroed_and_erased_clusters_read_no_waveform_saved() {
    let (mut d, mut f, mut u) = (ram(), ref_fpga(), UserSettings::new());
    drop(saved(&mut d, &mut f, &mut u, 0));
    edit_slot(&mut d, 0, |b| b.fill(0x00));
    display_on_names(&mut d, 0, Missing::Empty, "No waveform saved");
    edit_slot(&mut d, 0, |b| b.fill(0xFF));
    let (mut io, ..) = display_on_names(&mut d, 0, Missing::Empty, "No waveform saved");
    assert_eq!(ref_fields(io.query(&mut d)), "mask 0 R1 - R2 - R3 - R4 -");
}

/// The shown_write tests (of ref_shown::RefShown with the bus functions): the shown state's FPGA
/// writes.
mod shown_write {
    use crate::refs::shown_write as write;
    use fpga_model::RegFile;
    use scope_core::ref_shown::{Band, Missing, RefShown};
    use scope_core::refwave::Info;
    use scope_core::timebase::Tb;

    const INFO: Info = Info { source: 0, range: 9, tb: Tb::Us500, probe: 1 };

    /// An image load clears the mask with one ref_show = 0 write (none on a foreign image).
    #[test]
    fn image_load_clears_the_mask_once() {
        let mut bus = RegFile::default();
        let mut r = RefShown::new();
        write::show(&mut r, &mut bus, 0, INFO.into(), [0x8080u16; 300]);
        write::show(&mut r, &mut bus, 3, INFO.into(), [0x8080u16; 300]);
        r.not_shown(2, Missing::Empty);
        assert_eq!(r.mask(), 0b1001);
        let mut bus = RegFile::default();
        write::image_loaded(&mut r, Some(&mut bus));
        assert_eq!(bus.writes(), [(fpgamap::regs::addr::REF_SHOW, 0)]);
        assert_eq!(r, RefShown::new());
        write::show(&mut r, &mut bus, 1, INFO.into(), [0u16; 0]);
        write::image_loaded(&mut r, None::<&mut RegFile>);
        assert_eq!(r, RefShown::new());
    }

    /// Show / hide / not_shown on the mask and the info line state.
    #[test]
    fn show_hide_missing() {
        let mut bus = RegFile::default();
        let mut r = RefShown::new();
        write::show(&mut r, &mut bus, 2, INFO.into(), [0x8080u16; 300]);
        assert_eq!((r.mask(), r.info(2), r.info(1)), (0b0100, Some(INFO), None));
        r.not_shown(1, Missing::Empty);
        assert_eq!((r.mask(), r.missing()), (0b0100, Some((1, Missing::Empty))));
        let before = bus.writes().len();
        write::hide(&mut r, &mut bus, 2);
        assert_eq!(
            &bus.writes()[before..],
            [(fpgamap::regs::addr::REF_SHOW, 0)],
            "Display Off = one ref_show write"
        );
        assert_eq!((r.mask(), r.info(2), r.missing()), (0, None, None));
    }

    /// The Mask band is one upload to R4 (no file access here), the user's mask / info stay,
    /// another slot's show keeps the band's bit, R4 not shown before: ref_show loses bit 3 at the
    /// end; shown before: the caller reloads.
    #[test]
    fn mask_band_in_r4_keeps_the_users_state() {
        let words = || (0..300u16).map(|c| 0x8000 + c);
        let mut bus = RegFile::default();
        let mut r = RefShown::new();
        write::band_show(&mut r, &mut bus, words());
        assert_eq!(r.band(), Band::On);
        assert_eq!(r.mask(), 0, "the user's mask is untouched");
        let w = bus.writes();
        assert_eq!(w[0], (fpgamap::regs::addr::REF_SHOW, 0));
        assert_eq!(
            w[w.len() - 1],
            (fpgamap::regs::addr::REF_SHOW, 0b1000),
            "R4 shown for the band"
        );
        // R1 shown meanwhile: the FPGA mask keeps bit 3
        write::show(&mut r, &mut bus, 0, INFO.into(), words());
        assert_eq!(r.mask(), 0b0001);
        assert_eq!(bus.writes().last().copied(), Some((fpgamap::regs::addr::REF_SHOW, 0b1001)));
        let before = bus.writes().len();
        assert!(write::band_end(&mut r, &mut bus), "R4 was not shown: done");
        assert_eq!(&bus.writes()[before..], [(fpgamap::regs::addr::REF_SHOW, 0b0001)]);
        assert_eq!(r.band(), Band::None);
        // R4 shown before: the end asks for a reload, mask / info of R4 kept
        let mut r = RefShown::new();
        write::show(&mut r, &mut bus, 3, INFO.into(), words());
        write::band_show(&mut r, &mut bus, words());
        assert_eq!((r.mask(), r.info(3)), (0b1000, Some(INFO)));
        assert!(!write::band_end(&mut r, &mut bus), "R4 shown before: reload");
        assert_eq!(bus.writes().last().copied(), Some((fpgamap::regs::addr::REF_SHOW, 0)));
        // the reload waits: a write of another slot leaves R4 hidden, a new band can be drawn
        assert_eq!((r.band(), r.mask()), (Band::Reload, 0b1000));
        write::show(&mut r, &mut bus, 0, INFO.into(), words());
        assert_eq!(bus.writes().last().copied(), Some((fpgamap::regs::addr::REF_SHOW, 0b0001)));
        assert!(!write::band_end(&mut r, &mut bus) && !r.band().settled());
        write::hide(&mut r, &mut bus, 3);
        assert_eq!((r.band(), r.mask()), (Band::None, 0b0001), "Display Off ends the reload");
        // the user's R4 replaces the band: the end does nothing more
        let mut r = RefShown::new();
        write::band_show(&mut r, &mut bus, words());
        write::show(&mut r, &mut bus, 3, INFO.into(), words());
        assert_eq!(r.band(), Band::Replaced);
        assert!(write::band_end(&mut r, &mut bus));
        assert_eq!(r.mask(), 0b1000);
    }
}
