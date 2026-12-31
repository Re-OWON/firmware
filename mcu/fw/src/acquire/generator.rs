//! The generator and calibration side of the acquisition owner (`Acquire`): the internal-flash
//! calibration master record with the generator zero trim (GENZ), the generator on / off / retune
//! writes behind the image gate, and the self-cal correction applied on top of the master
//! (`StartPort::cal` of `Fw`, per the start's 20 MHz limit state).
use super::{Acquire, Fw, scope_check};
use app::command::GenError;
use fpgamap::gen;
use scope_core::fe::{Cal, MASTER_ADDR, MASTER_LEN};
use scope_core::selfcal::Correction;
use settings::calib::LEN as CALIB_LEN;

/// The calibration master record, parsed (None if it does not parse), generator trim not applied.
fn master_record() -> Option<Cal> {
    Cal::parse_master(master_bytes(), fpgamap::adc_side::GAIN_CELL)
}

/// The calibration master record's bytes in the internal flash.
#[inline(always)]
fn master_bytes() -> &'static [u8; MASTER_LEN] {
    // SAFETY: the calibration master record lies inside the internal flash (read only, never
    // written by this app).
    #[cfg(not(test))]
    return unsafe { &*(MASTER_ADDR as *const [u8; MASTER_LEN]) };
    #[cfg(test)]
    return MASTER.with(core::cell::Cell::get);
}

/// The gain cells of the calibration master record for the ranges of `setup`.
pub fn gain_cells(setup: &scope_core::setup::Setup) -> [u16; 2] {
    scope_core::fe::gain_cells(master_bytes(), [setup.ch[0].range, setup.ch[1].range])
}

/// Host test double (console_cmd/host_harness.rs): the master part of the made-up record
/// testdata/record.rs.
#[cfg(test)]
pub(crate) const MADE_UP_MASTER: &[u8; MASTER_LEN] = crate::test_drive::record::TABLE
    .split_at(scope_core::fe::MASTER_SHIFT)
    .1
    .first_chunk()
    .unwrap();
/// A missing or damaged record reads as zeros.
#[cfg(test)]
pub(crate) const NO_MASTER: &[u8; MASTER_LEN] = &[0; MASTER_LEN];
#[cfg(test)]
// the record `master_bytes` gives, one per test thread
std::thread_local!(pub(crate) static MASTER: core::cell::Cell<&'static [u8; MASTER_LEN]> =
    const { core::cell::Cell::new(MADE_UP_MASTER) });

/// The whole identity and calibration area of the internal flash, for its copy on the drive
/// (`files::calib`).
pub fn calibration() -> &'static [u8; CALIB_LEN] {
    const _: () =
        assert!(MASTER_ADDR as usize + CALIB_LEN == 0x0808_0000, "the area ends with the flash");
    // SAFETY: the area lies inside the internal flash (read only, never written by this app).
    #[cfg(not(test))]
    return unsafe { &*(MASTER_ADDR as *const [u8; CALIB_LEN]) };
    #[cfg(test)]
    return &HOST_AREA;
}

/// The tag and the name of the top model on the board of this build.
#[cfg(test)]
pub(crate) const HOST_MODEL: (&str, &str) = match option_env!("HDS_BOARD") {
    Some(board) => match board.as_bytes() {
        b"hds2102_ls" => ("HDS2102SE_LS", "HDS310S"),
        b"hds2202_ls" => ("HDS2202SE_LS", "HDS3202S"),
        _ => ("HDS272SE_1", "HDS307S"),
    },
    None => ("HDS272SE_1", "HDS307S"),
};

/// Host test double: the made-up master record with zeros behind it, on a scope of `HOST_MODEL`
/// with a display of type 1.
#[cfg(test)]
const HOST_AREA: [u8; CALIB_LEN] = {
    let (mut a, mut i) = ([0; CALIB_LEN], 0);
    while i < MASTER_LEN {
        a[i] = crate::test_drive::record::TABLE[scope_core::fe::MASTER_SHIFT + i];
        i += 1;
    }
    i = 0;
    while i < HOST_MODEL.0.len() {
        a[0x3C + i] = HOST_MODEL.0.as_bytes()[i];
        i += 1;
    }
    a[0x7C] = 1;
    a
};

/// Generator calibration from the internal-flash master record with the GENZ trim `trim`.
fn gen_cal(trim: i16) -> Option<scope_core::gen::GenCal> {
    scope_core::gen::GenCal::parse_master(master_bytes()).map(|c| c.trimmed(i32::from(trim)))
}

/// The identity of this unit's calibration master (`settings::master_crc` of its offset DAC tables)
/// that the settings file binds the self-cal correction to; 0 when the record does not parse (no
/// correction applies then anyway).
pub fn master_settings_crc() -> u32 {
    master_record().map_or(0, |c| settings::master_crc(&c))
}

/// The signal generator's state in the acquisition owner (`Fw::generator`).
pub(crate) struct Generator {
    /// Zero trim in band-ref counts, on the gen-off value and the gen-on offset line (console GENZ;
    /// stored in the settings file, set at boot by `load_gen_trim` before the first generator
    /// write).
    trim: i16,
    /// The running setting (None = off), so a trim change reaches the live output.
    live: Option<scope_core::gen::Gen>,
    /// The file slot a write asked for and the load mirror (the main-loop pass loads it).
    arb: files::arb::Link,
    /// The modulation run (the slope table of Sweep / AM / FM, armed / dirty flags).
    pub(crate) modrun: gen::ModRun,
}

impl Generator {
    pub(super) fn new() -> Self {
        Generator {
            trim: 0,
            live: None,
            arb: files::arb::Link::new(),
            modrun: gen::ModRun::default(),
        }
    }
}

impl Fw {
    /// The calibration master record (None if it does not parse).
    pub(super) fn master(&self) -> Option<Cal> {
        let trim = i32::from(self.generator.trim);
        master_record().map(|mut c| {
            c.gen_off = c.gen_off.trimmed(trim);
            c
        })
    }
}

impl Acquire {
    /// The calibration master record (None if it does not parse).
    pub fn master(&self) -> Option<Cal> {
        self.fw.master()
    }

    /// Boot: the stored trim, nothing written (gen_all_off writes the gen-off value next).
    pub fn load_gen_trim(&mut self, counts: i16) {
        self.fw.generator.trim = counts;
    }

    /// Set the generator zero trim and apply it at once: gen off -> the trimmed gen-off band ref,
    /// gen on -> the live setting retuned (same table, settings only). Returns the band ref written
    /// (None: no master record / not this map's image).
    pub fn set_gen_trim(&mut self, fpga: &mut impl fpgamap::Bus, counts: i16) -> Option<u16> {
        self.fw.generator.trim = counts;
        match self.fw.generator.live {
            Some(g) => self.retune_gen(fpga, &g).ok().map(|r| r.band_ref),
            None => {
                scope_check(&mut *fpga).ok()?;
                let r = self.master()?.gen_off.band_ref;
                gen::set_band_ref(fpga, r);
                Some(r)
            }
        }
    }

    /// Generator calibration from the internal-flash master record.
    pub fn gen_cal(&self) -> Option<scope_core::gen::GenCal> {
        gen_cal(self.fw.generator.trim)
    }

    /// Whether the generator can be switched on. Err = not this map's image or no usable master
    /// record.
    pub fn gen_ready(&self, fpga: &mut impl fpgamap::Bus) -> Result<(), GenError> {
        let mut bus = fpga;
        scope_check(&mut bus)?;
        self.gen_cal().map(|_| ()).ok_or(GenError::NoCalibration)
    }

    /// Generator on with `g` (table upload + settings), or off (`None`: the gen-off band values
    /// incl. the GENZ trim). Err = not this map's image or no usable master record.
    pub fn set_gen(
        &mut self,
        fpga: &mut impl fpgamap::Bus,
        g: Option<&scope_core::gen::Gen>,
    ) -> Result<(), GenError> {
        // the pass syncs the modulation rows to the new output state
        self.fw.generator.modrun.dirty();
        let mut bus = fpga;
        scope_check(&mut bus)?;
        // the calibration first: without it nothing changes (the live setting stays the output's)
        if g.is_some() && self.gen_cal().is_none() {
            return Err(GenError::NoCalibration);
        }
        // A file slot is never rendered here (`gen::Upload::render` builds built-in tables only):
        // the pass loads the file (`arb_link`); the live setting and the output stay until the load
        // ends
        if let Some(slot) = g.and_then(|g| g.shape.file_slot()) {
            self.fw.generator.arb.request(slot);
            return Ok(());
        }
        self.fw.generator.arb.output_off(); // a running load or render ends (the pass aborts it)
        self.fw.generator.live = g.copied();
        if g.is_some() {
            // A built-in table is fed over the next passes (`arb_requests`:
            // `ArbLoad::render_start`, `render_poll` slices, then `arb_finish`: point 0, the
            // settings, the output on), not written in one blocking call
            self.fw.generator.arb.render();
            return Ok(());
        }
        let Some(master) = self.master() else {
            gen::stop(&mut bus); // the output stops even without a master record
            return Err(GenError::NoCalibration);
        };
        gen::off(&mut bus, &master.gen_off);
        Ok(())
    }

    /// A running generator to a setting with the same table (scope_core::gen::same_table): settings
    /// only, no gap.
    pub fn retune_gen(
        &mut self,
        fpga: &mut impl fpgamap::Bus,
        g: &scope_core::gen::Gen,
    ) -> Result<scope_core::gen::GenRegs, GenError> {
        self.fw.generator.modrun.dirty(); // a modulation edit arrives as a retune (app gen_write)
        let mut bus = fpga;
        scope_check(&mut bus)?;
        // the calibration first: without it the live setting stays the output's
        let cal = self.gen_cal().ok_or(GenError::NoCalibration)?;
        // a retune is the same table (`same_table`): the live shape stays (a built-in table
        // render in progress feeds it)
        let live = match self.fw.generator.live {
            Some(live) => scope_core::gen::Gen { shape: live.shape, ..*g },
            None => *g,
        };
        self.fw.generator.live = Some(live);
        Ok(gen::retune(&mut bus, &cal, &live, &mut self.fw.generator.modrun.applied))
    }

    /// An arbitrary-wave file load is ready (files::arb `ArbPass::Ready`): point 0, the settings of
    /// `g` and the output on (the caller switches it off again when it was off before the
    /// selection) (`ArbLoad::finish`); `g` becomes the live setting. Err = not this map's image /
    /// no master record: the caller aborts the job and takes the selection back (pass files
    /// `arb_revert`). `on` = false: point 0 and the settings only, the output registers stay off.
    pub fn arb_finish(
        &mut self,
        fpga: &mut impl fpgamap::Bus,
        job: &mut files::arb::ArbLoad,
        g: &scope_core::gen::Gen,
        on: bool,
    ) -> Result<scope_core::gen::GenRegs, GenError> {
        self.fw.generator.modrun.dirty();
        let mut bus = fpga;
        scope_check(&mut bus)?;
        let cal = self.gen_cal().ok_or(GenError::NoCalibration)?;
        let r = job
            .finish(&mut bus, &cal, g, on, &mut self.fw.generator.modrun.applied)
            .ok_or(GenError::NoCalibration)?;
        self.fw.generator.live = Some(*g);
        Ok(r)
    }

    /// The modulation's step of a main-loop pass: a test of its state unless a sync is due or the
    /// slope table of Sweep / AM / FM is being written.
    #[inline]
    pub(crate) fn modulation_pass(
        &mut self,
        fpga: &mut impl fpgamap::Bus,
        m: &scope_core::gen_mod::GenMod,
    ) {
        let Generator { trim, live, arb, modrun } = &mut self.fw.generator;
        modrun.pass(fpga, live.as_ref(), || gen_cal(*trim), arb.feed(), m);
    }

    /// A manual burst trigger; false = nothing started (Burst + manual not running, output off, or
    /// a table being written: a file load or a built-in render).
    pub(crate) fn modulation_trigger(
        &mut self,
        fpga: &mut impl fpgamap::Bus,
        m: &scope_core::gen_mod::GenMod,
    ) -> bool {
        let Generator { live, arb, modrun, .. } = &mut self.fw.generator;
        modrun.trigger(fpga, live.as_ref(), arb.feed(), m)
    }

    /// The live generator setting (the table a running render feeds).
    pub fn gen_live(&self) -> Option<scope_core::gen::Gen> {
        self.fw.generator.live
    }

    /// The link to the main-loop pass (the file slot a write asked for, the mirror of the running
    /// table upload).
    pub fn arb_link(&mut self) -> &mut files::arb::Link {
        &mut self.fw.generator.arb
    }

    /// A file load runs (generator edits that only write settings wait; a built-in table render
    /// does not).
    pub fn arb_loading(&self) -> bool {
        self.fw.generator.arb.running()
    }

    pub fn set_correction(&mut self, c: &Correction) {
        self.fw.correction = *c;
    }

    /// The correction in force (the stored one, the running Self-cal's step, or a console
    /// `SCAL SET` override).
    pub fn correction(&self) -> Correction {
        self.fw.correction
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console_cmd::host_harness::fpga;
    use scope_core::gen_settings::{Field, GenSettings, Kind};

    /// A missing calibration record refuses the write; the live setting stays the output's.
    #[test]
    fn missing_calibration_leaves_the_live_setting() {
        let mut ac = Acquire::new(
            crate::clock::host::clock(),
            Box::leak(Box::new(scope_core::readout::ReadOut::new())),
        );
        let mut bus = fpga();
        let mut s = GenSettings::new();
        let first = s.gen();
        assert!(ac.set_gen(&mut bus, Some(&first)).is_ok());
        assert_eq!(ac.fw.generator.live, Some(first));
        MASTER.with(|m| m.set(NO_MASTER));
        s.set(Field::Freq, 2_000_000_000);
        let second = s.gen();
        assert_eq!(ac.set_gen(&mut bus, Some(&second)).err(), Some(GenError::NoCalibration));
        assert_eq!(ac.fw.generator.live, Some(first), "set_gen");
        assert_eq!(ac.retune_gen(&mut bus, &second).err(), Some(GenError::NoCalibration));
        assert_eq!(ac.fw.generator.live, Some(first), "retune_gen");
    }

    /// Passes that write any built-in table: a read of the host clock takes 1 us, and every sample
    /// reads it once.
    const TABLE_PASSES: u32 = scope_core::gen::TABLE_LEN as u32 / gen::RENDER_SLICE_US + 2;

    std::thread_local! {
        // static-lifetime: `Source` holds plain fns; the time of the simulated clock
        static NOW_NS: core::cell::Cell<u64> = const { core::cell::Cell::new(0) };
        // static-lifetime: as above; the time one read of that clock takes, so of one sample
        static SAMPLE_NS: core::cell::Cell<u64> = const { core::cell::Cell::new(0) };
    }

    /// The output is on within 85 passes (0.5 s at 5.9 ms) of On for every built-in shape: a user
    /// who switches the generator on does not wait a second for the signal.
    /// The sample times are the longest of their kind, counted from the machine code.
    /// HYPOTHESIS: slow flash costs 1.9 us for each block of 32 bytes that is not one of the last
    /// six read, so a sample takes up to 94 us (curves), 43 us (stairs) or 28 us; proof: On to
    /// output, timed.
    #[test]
    fn the_output_is_on_a_few_passes_after_on_for_every_built_in_shape() {
        use crate::console_cmd::host_harness::{Harness, drive_with};
        use scope_core::gen::{Arb, Gen, Shape};
        let mut h = Harness::boot(drive_with(&[]));
        crate::clock::host::follow(crate::clock::host::Source {
            now_ns: || NOW_NS.get(),
            advance_ns: |ns| {
                NOW_NS.set(NOW_NS.get() + if ns == 1000 { SAMPLE_NS.get() } else { ns });
            },
        });
        let mut shapes = std::vec![
            Shape::Sine,
            Shape::Square { duty: 500 },
            Shape::Ramp { symmetry: 500 },
            Shape::Pulse { duty: 500, rise_ns: 40, fall_ns: 100 },
        ];
        shapes.extend(Arb::ALL.map(Shape::Arb));
        shapes.extend((0..5).map(Shape::Bits));
        for shape in shapes {
            let curve = matches!(shape, Shape::Sine | Shape::Arb(_));
            let stairs = matches!(shape, Shape::Arb(Arb::StairDn | Arb::StairUd | Arb::StairUp));
            SAMPLE_NS.set(match (curve, stairs) {
                (_, true) => 43_000,
                (true, false) => 94_000,
                (false, false) => 28_000,
            });
            h.s.hw.fpga.ungated().0.clear_log();
            let g = Gen { shape, ..Gen::default() };
            assert!(h.s.acq.acquire.set_gen(&mut h.s.hw.fpga, Some(&g)).is_ok());
            let mut passes = 0;
            while last_write(&mut h, fpgamap::regs::addr::GEN_ON) != Some(1) {
                h.passes(1);
                passes += 1;
                assert!(passes <= 85, "{shape:?}: no output after {passes} passes");
            }
            std::println!("{shape:?}: {passes} passes");
        }
    }

    const ARB1: &[u8] = include_bytes!("../../../testdata/arb_staircase.csv");

    /// A good ARB1.CSV on the drive and ARB1 requested from the generator (the passes load it).
    fn arb1_requested() -> crate::console_cmd::host_harness::Harness {
        use crate::console_cmd::host_harness::{Harness, drive_with};
        let h = Harness::boot(drive_with(&[("ARB1.CSV", ARB1)]));
        let mut s = GenSettings::new();
        s.kind = Kind::Arb;
        s.set(Field::Type, 16); // ARB1
        let (app, mut ports) = h.s.acq.app_view(&mut h.s.hw.fpga);
        assert_eq!(app.apply(app::command::Command::Gen(s), &mut ports), Ok(true));
        h
    }

    /// The main loop feeds the waveform table and the slope table of AM one after the other, also
    /// when a new waveform comes while the slope table is half written: behind each restart command
    /// only one of the two is written, and both end whole.
    #[test]
    fn the_waveform_and_the_slope_table_are_written_one_after_the_other() {
        use crate::console_cmd::host_harness::{Harness, drive_with};
        use fpgamap::regs::addr::{CMD_GEN_RESTART, GEN_DATA, GEN_MODE, GEN_SLOPE};
        let mut h = Harness::boot(drive_with(&[]));
        let mut s = GenSettings::new();
        s.on = true;
        s.set_mod_mode(scope_core::gen_mod::ModMode::Am);
        h.s.hw.fpga.ungated().0.clear_log();
        for (kind, passes) in [(Kind::Sine, TABLE_PASSES), (Kind::Square, TABLE_PASSES + 60)] {
            s.kind = kind;
            let (app, mut ports) = h.s.acq.app_view(&mut h.s.hw.fpga);
            assert_eq!(app.apply(app::command::Command::Gen(s), &mut ports), Ok(true));
            h.passes(passes);
        }
        let writes = h.s.hw.fpga.ungated().0.writes();
        let count = |w: &[(u8, u16)], reg| w.iter().filter(|x| x.0 == reg).count();
        let tables: Vec<_> = writes
            .split(|w| w.0 == CMD_GEN_RESTART)
            .skip(1)
            .map(|w| (count(w, GEN_DATA), count(w, GEN_SLOPE)))
            .collect();
        // a table of points ends with point 0 once more
        let whole = scope_core::gen::POINTS + 1;
        let [(w1, 0), (0, cut), (w2, 0), (0, slopes)] = tables[..] else {
            panic!("{tables:?}");
        };
        assert_eq!((w1, w2), (whole, whole));
        assert!(0 < cut && cut < slopes && slopes % 4 == 0 && slopes >= 64 * 4, "{tables:?}");
        let mode = writes.iter().rfind(|w| w.0 == GEN_MODE).map(|w| w.1);
        assert_eq!(mode, Some(scope_core::gen_mod::GEN_MODE_RAMP));
    }

    /// A file load whose last step the generator refuses (no calibration record) shows "No gen cal"
    /// on the GEN screen, not the file's "bad file".
    #[test]
    fn file_load_refused_for_the_calibration_shows_no_gen_cal() {
        let mut h = arb1_requested();
        MASTER.with(|m| m.set(NO_MASTER));
        h.passes(200);
        assert_eq!(h.s.acq.app.gen_ui().note(), "No gen cal", "{:?}", h.s.ui.note.text());
        assert_ne!(h.s.ui.note.text(), Some("ARB1.CSV: bad file"));
    }

    /// An existing file on an image that is not this map's: "Not clean image", not "No file".
    #[test]
    fn file_request_on_another_image_shows_not_clean_image() {
        use fpgamap::regs::IMAGE_ID;
        let mut h = arb1_requested();
        h.s.hw.fpga.ungated().0.rows.answer(IMAGE_ID.addr(), 0x53C3);
        h.passes(200);
        assert_eq!(h.s.acq.app.gen_ui().note(), "Not clean image", "{:?}", h.s.ui.note.text());
        assert_ne!(h.s.ui.note.text(), Some("ARB1.CSV: no file"));
    }

    /// An image that is not this map's: the revert of the file selection writes nothing to the
    /// generator rows.
    #[test]
    fn file_revert_on_another_image_writes_no_generator_row() {
        use fpgamap::regs::{
            IMAGE_ID,
            addr::{GEN_GAIN, GEN_PHASE_LO},
        };
        let mut h = arb1_requested();
        h.s.hw.fpga.ungated().0.rows.answer(IMAGE_ID.addr(), 0x53C3);
        h.s.hw.fpga.ungated().0.clear_log();
        h.passes(200);
        assert_eq!(h.s.acq.app.gen_ui().note(), "Not clean image");
        assert_eq!((last_write(&mut h, GEN_GAIN), last_write(&mut h, GEN_PHASE_LO)), (None, None));
    }

    /// A request that goes stale (two Type changes before one pass) and finds an image that is not
    /// this map's: the revert does not replay the settings (`arb_revert` with `RevertWrite::Replay`
    /// calls `set_gen`, which reads the image ID once more), so the pass reads the image ID as
    /// often as without the second change.
    #[test]
    fn stale_file_request_on_another_image_does_not_replay() {
        use fpgamap::regs::IMAGE_ID;
        let id_reads = |second_change: bool| {
            let mut h = arb1_requested();
            if second_change {
                let mut s = GenSettings::new();
                s.kind = Kind::Arb;
                s.set(Field::Type, 17); // ARB2 before the pass took ARB1: the request is stale
                let (app, mut ports) = h.s.acq.app_view(&mut h.s.hw.fpga);
                assert_eq!(app.apply(app::command::Command::Gen(s), &mut ports), Ok(true));
            }
            h.s.hw.fpga.ungated().0.rows.answer(IMAGE_ID.addr(), 0x53C3);
            h.s.hw.fpga.ungated().0.clear_log();
            h.passes(1);
            assert_eq!(h.s.acq.app.gen_ui().note(), "Not clean image", "{:?}", h.s.ui.note.text());
            h.s.hw.fpga.ungated().0.reads_of(IMAGE_ID.addr())
        };
        assert_eq!(id_reads(true), id_reads(false), "image ID reads of the pass");
    }

    /// The last word the pass wrote to `addr` since the log was cleared.
    fn last_write(h: &mut crate::console_cmd::host_harness::Harness, addr: u8) -> Option<u16> {
        h.s.hw.fpga.ungated().0.writes().iter().rfind(|w| w.0 == addr).map(|w| w.1)
    }

    /// Sine 20 MHz runs, then one write selects a missing file (the Type goes back, nothing was
    /// replayed because the table never changed) with `edit` applied to the same message: the
    /// settings the screen shows are the ones the generator plays, in the live setting and in the
    /// last frequency and gain words, and the table is not uploaded again.
    fn file_revert_plays_the_shown_settings(
        first: impl Fn(&mut GenSettings),
        edit: impl Fn(&mut GenSettings),
        new_table: bool,
    ) -> scope_core::gen::Gen {
        use fpgamap::regs::addr::{
            CMD_GEN_RESTART, GEN_GAIN, GEN_PHASE_HI, GEN_PHASE_LO, GEN_PHASE_MID,
        };
        let mut h = crate::console_cmd::host_harness::Harness::boot(
            crate::console_cmd::host_harness::drive_with(&[]),
        );
        let mut s = GenSettings::new();
        s.on = true;
        s.set(Field::Freq, 20_000_000_000_000);
        first(&mut s);
        let (app, mut ports) = h.s.acq.app_view(&mut h.s.hw.fpga);
        assert_eq!(app.apply(app::command::Command::Gen(s), &mut ports), Ok(true));
        h.passes(TABLE_PASSES + 60);
        h.s.hw.fpga.ungated().0.clear_log();
        s.set_kind(Kind::Arb);
        s.set(Field::Type, 16); // ARB1: no such file
        edit(&mut s);
        let (app, mut ports) = h.s.acq.app_view(&mut h.s.hw.fpga);
        assert_eq!(app.apply(app::command::Command::Gen(s), &mut ports), Ok(true));
        h.passes(if new_table { TABLE_PASSES + 60 } else { 20 });
        let shown = h.s.acq.app.gen_settings().gen();
        assert_eq!(h.s.acq.acquire.gen_live(), Some(shown), "live setting");
        let cal = h.s.acq.acquire.gen_cal().unwrap();
        let r = scope_core::gen::regs(&cal, &shown);
        let phase = [GEN_PHASE_LO, GEN_PHASE_MID, GEN_PHASE_HI]
            .map(|a| u64::from(last_write(&mut h, a).unwrap()));
        assert_eq!(phase[0] | phase[1] << 16 | phase[2] << 32, r.phase, "frequency word");
        assert_eq!(last_write(&mut h, GEN_GAIN), Some(r.gain), "gain word");
        let uploaded = last_write(&mut h, CMD_GEN_RESTART).is_some();
        assert_eq!(uploaded, new_table, "table upload");
        shown
    }

    #[test]
    fn file_revert_brings_the_frequency_back() {
        let shown = file_revert_plays_the_shown_settings(|_| {}, |_| {}, false);
        assert_eq!(shown.f_uhz, 20_000_000_000_000, "the 5 MHz cut of the file limit is undone");
    }

    #[test]
    fn file_revert_plays_the_amplitude_of_the_same_message() {
        let shown = file_revert_plays_the_shown_settings(
            |_| {},
            |s| {
                s.set(Field::Ampl, 2000);
            },
            false,
        );
        assert_eq!(shown.ampl_mv, 2000);
    }

    #[test]
    fn file_revert_with_the_modulation_off_in_the_same_message_leaves_the_start_gain() {
        use scope_core::gen_mod::ModMode;
        let shown = file_revert_plays_the_shown_settings(
            |s| s.set_mod_mode(ModMode::Am),
            |s| s.set_mod_mode(ModMode::Off),
            false,
        );
        assert_eq!(shown.shape, scope_core::gen::Shape::Sine);
    }

    #[test]
    fn file_revert_with_another_table_in_the_same_message_uploads_it() {
        let shown = file_revert_plays_the_shown_settings(
            |s| s.set_kind(Kind::Pulse),
            |s| {
                s.set(Field::Duty, 300);
            },
            true,
        );
        assert!(
            matches!(shown.shape, scope_core::gen::Shape::Pulse { duty: 300, .. }),
            "{shown:?}"
        );
    }
}
