//! The generator and calibration side of the acquisition owner (`Acquire`): the internal-flash calibration master
//! record with the generator zero trim (GENZ), the generator on / off / retune writes behind the image gate, and the
//! self-cal correction applied on top of the master (`StartPort::cal` of `Fw`, per the start's 20 MHz limit state).
use super::{Acquire, Fw, scope_check};
use app::command::GenError;
use fpgamap::fe::{Cal, MASTER_ADDR, MASTER_LEN};
use fpgamap::gen;
use fpgamap::selfcal::Correction;
use settings::calib::LEN as CALIB_LEN;

/// The calibration master record, parsed (None if it does not parse), generator trim not applied.
fn master_record() -> Option<Cal> {
    Cal::parse_master(master_bytes())
}

/// The calibration master record's bytes in the internal flash.
#[inline(always)]
fn master_bytes() -> &'static [u8] {
    // Safety: the calibration master record lies inside the internal flash (read only, never written by this app).
    #[cfg(not(test))]
    return unsafe { core::slice::from_raw_parts(MASTER_ADDR as *const u8, MASTER_LEN) };
    // FWHOST host test double (console_cmd/host_harness.rs): the master part of the made-up record testdata/record.rs.
    #[cfg(test)]
    return &crate::test_drive::record::TABLE
        [fpgamap::fe::MASTER_SHIFT..fpgamap::fe::MASTER_SHIFT + MASTER_LEN];
}

/// The whole identity and calibration area of the internal flash, for its copy on the drive (`files::calib`).
pub fn calibration() -> &'static [u8; CALIB_LEN] {
    const _: () =
        assert!(MASTER_ADDR as usize + CALIB_LEN == 0x0808_0000, "the area ends with the flash");
    // Safety: the area lies inside the internal flash (read only, never written by this app).
    #[cfg(not(test))]
    return unsafe { &*(MASTER_ADDR as *const [u8; CALIB_LEN]) };
    #[cfg(test)]
    return &HOST_AREA;
}

/// FWHOST: the made-up master record with zeros behind it.
#[cfg(test)]
const HOST_AREA: [u8; CALIB_LEN] = {
    let (mut a, mut i) = ([0; CALIB_LEN], 0);
    while i < MASTER_LEN {
        a[i] = crate::test_drive::record::TABLE[fpgamap::fe::MASTER_SHIFT + i];
        i += 1;
    }
    a
};

/// Generator calibration from the internal-flash master record with the GENZ trim `trim`.
fn gen_cal(trim: i32) -> Option<gen::GenCal> {
    gen::GenCal::parse_master(master_bytes()).map(|c| c.trimmed(trim))
}

/// The identity of this unit's calibration master (`settings::master_crc` of its offset DAC tables) that the
/// settings file binds the self-cal correction to; 0 when the record does not parse (no correction applies then anyway).
pub fn master_settings_crc() -> u32 {
    master_record().map_or(0, |c| settings::master_crc(&c))
}

impl Fw {
    /// The calibration master record (None if it does not parse).
    pub(super) fn master(&self) -> Option<Cal> {
        let trim = self.gen_trim;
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
        self.fw.gen_trim = i32::from(counts);
    }

    /// Set the generator zero trim and apply it at once: gen off -> the trimmed gen-off band ref, gen on -> the live setting
    /// retuned (same table, settings only). Returns the band ref written (None: no master record / not this map's image).
    pub fn set_gen_trim(&mut self, fpga: &mut impl fpgamap::Bus, counts: i16) -> Option<u16> {
        self.fw.gen_trim = i32::from(counts);
        match self.fw.gen_live {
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
    pub fn gen_cal(&self) -> Option<gen::GenCal> {
        gen_cal(self.fw.gen_trim)
    }

    /// Generator on with `g` (table upload + settings), or off (`None`: the gen-off band values
    /// incl. the GENZ trim). Err = not this map's image or no usable master record.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn set_gen(
        &mut self,
        fpga: &mut impl fpgamap::Bus,
        g: Option<&gen::Gen>,
    ) -> Result<Option<gen::GenRegs>, GenError> {
        self.fw.modrun.dirty(); // the pass syncs the modulation rows to the new output state
        let mut bus = fpga;
        scope_check(&mut bus)?;
        // A file slot is never rendered here (`gen::apply` builds built-in tables only): the pass loads the file
        // (`arb_link`); the live setting and the output stay until the load ends. The registers are the settings' own.
        if let Some(g) = g.filter(|g| g.shape.file_slot().is_some()) {
            let regs = gen::regs(&self.gen_cal().ok_or(GenError::NoCalibration)?, g);
            self.fw.arb.request(g.shape.file_slot().unwrap_or(1));
            return Ok(Some(regs));
        }
        self.fw.arb.rendered(); // a running load or render ends (the pass aborts it)
        self.fw.gen_live = g.copied();
        match g {
            // A built-in table is fed over the next passes (`arb_requests`: `ArbLoad::render_start`,
            // `render_poll` slices, then `arb_finish` = the end of `gen::apply`), not written in one blocking call
            Some(g) => {
                let regs = gen::regs(&self.gen_cal().ok_or(GenError::NoCalibration)?, g);
                self.fw.arb.render();
                Ok(Some(regs))
            }
            None => {
                gen::stop(&mut bus); // the output stops even without a master record
                gen::off(&mut bus, &self.master().ok_or(GenError::NoCalibration)?.gen_off);
                Ok(None)
            }
        }
    }

    /// A running generator to a setting with the same table (gen::same_table): settings only, no gap.
    pub fn retune_gen(
        &mut self,
        fpga: &mut impl fpgamap::Bus,
        g: &gen::Gen,
    ) -> Result<gen::GenRegs, GenError> {
        self.fw.modrun.dirty(); // a modulation edit arrives as a retune (app gen_write)
        let mut bus = fpga;
        scope_check(&mut bus)?;
        // a retune is the same table (`same_table`): the live shape stays (the console's Bits pattern plays under a
        // screen state holding a sine; a built-in table render in progress feeds the live shape)
        self.fw.gen_live = Some(match self.fw.gen_live {
            Some(live) => gen::Gen { shape: live.shape, ..*g },
            None => *g,
        });
        let cal = self.gen_cal().ok_or(GenError::NoCalibration)?;
        Ok(gen::retune(&mut bus, &cal, g, &mut self.fw.modrun.applied))
    }

    /// An arbitrary-wave file load is ready (files::arb `ArbPass::Ready`): point 0, the settings of `g` and the
    /// output on (the caller switches it off again when it was off before the selection) (`ArbLoad::finish`); `g` becomes the live setting. Err = not this map's image / no master record (0):
    /// the caller aborts the job and takes the selection back (pass files `arb_revert`). `on` = false: point 0 and the
    /// settings only, the output registers stay off.
    pub fn arb_finish(
        &mut self,
        fpga: &mut impl fpgamap::Bus,
        job: &mut files::arb::ArbLoad,
        g: &gen::Gen,
        on: bool,
    ) -> Result<gen::GenRegs, GenError> {
        self.fw.modrun.dirty();
        let mut bus = fpga;
        scope_check(&mut bus)?;
        let cal = self.gen_cal().ok_or(GenError::NoCalibration)?;
        let r = job
            .finish(&mut bus, &cal, g, on, &mut self.fw.modrun.applied)
            .ok_or(GenError::NoCalibration)?;
        self.fw.gen_live = Some(*g);
        Ok(r)
    }

    /// The modulation's step of a main-loop pass: one flag test unless a sync is due or a
    /// Sweep / AM / FM runs.
    #[inline]
    pub(crate) fn modulation_pass(
        &mut self,
        fpga: &mut impl fpgamap::Bus,
        m: &gen::GenMod,
        ms: u32,
    ) {
        let fw = &mut self.fw;
        let trim = fw.gen_trim;
        fw.modrun.pass(fpga, fw.gen_live.as_ref(), || gen_cal(trim), fw.arb.running(), m, ms);
    }

    /// A manual burst trigger; false = nothing started (Burst + manual not running, output off).
    pub(crate) fn modulation_trigger(
        &mut self,
        fpga: &mut impl fpgamap::Bus,
        m: &gen::GenMod,
        ms: u32,
    ) -> bool {
        let fw = &mut self.fw;
        fw.modrun.trigger(fpga, fw.gen_live.as_ref(), fw.arb.running(), m, ms)
    }

    /// The live generator setting (the table a running render feeds).
    pub fn gen_live(&self) -> Option<gen::Gen> {
        self.fw.gen_live
    }

    /// The link to the main-loop pass (the file slot a write asked for, the running-load mirror).
    pub fn arb_link(&mut self) -> &mut files::arb::Link {
        &mut self.fw.arb
    }

    /// A file load runs (generator edits that only write settings wait; a built-in table render does not).
    pub fn arb_loading(&self) -> bool {
        self.fw.arb.running()
    }

    pub fn set_correction(&mut self, c: &Correction) {
        self.fw.correction = *c;
    }

    /// The correction in force (the stored one, the running Self-cal's step, or a console `SCAL SET` override).
    pub fn correction(&self) -> Correction {
        self.fw.correction
    }
}
