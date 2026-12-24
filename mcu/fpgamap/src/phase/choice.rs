//! Capture phase choice of a fresh FPGA configuration (boot, RELOAD; ex fw acquire.rs `establish` / `calibrate` /
//! `check` / `traced`): the stored phase of the loaded configuration's key after a `check_logged`, else a
//! scan (`calibrate_logged`), with the poll budgets, the watchdog kicks inside the waits and the trace / scan log the
//! console reports (PHASE?, PHASE LOG?). Generic over the `Bus` and a watchdog kick callback; the time base and the
//! scan log ring are the caller's (`ScanHost`: the fw's DWT + static ring). The configuration key (scope_core::phase::PhaseKey)
//! and the stored phase stay with the caller: it hands in the lookup result (`Stored`) and stores a clean
//! scan (`Choice::take_scanned`). Host tests: tests/phase_choice.rs (bus model `Eye`).
use super::{
    Check, CheckBudget, Record, Scan, ScanCtx, ScanWindow, Trace, calibrate_logged, check_logged,
    scan_offsets, scan_setup,
};
use super::{FALLBACK, PERIOD};
use crate::Bus;
use crate::fe::Cal;
use crate::readout::Claim;
use crate::start::Setup;

/// What a choice needs besides the bus and the claim: the calibration, the user setup (the scan setup derives from it),
/// the watchdog kick (every SCAN_KICK_POLLS waits) and the host's time base and scan log.
pub struct ScanEnv<'a> {
    pub cal: &'a Cal,
    pub setup: &'a Setup,
    pub kick: &'a mut dyn FnMut(),
    pub host: &'a dyn ScanHost,
}

/// No phase chosen for the loaded configuration yet (`Choice::state` None).
pub const UNSET: u8 = 0xFF;
/// How the phase of the loaded configuration was chosen (console PHASE?).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    None,
    Scan,
    Fallback,
    Set,
    /// FALLBACK because a lane never flipped at GND during the scan (Scan::Unsettled).
    Unsettled,
    /// The stored phase (settings), after its check (check_logged).
    Stored,
}

/// The stored phase at the last choice (console PHASE?).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyUse {
    None,
    Mismatch,
    Match,
}

/// Phase scan bounds in 10 us polls (`ScanHost::poll`): 0.8 s per record, 10 s per scan. One record may take
/// SCAN_RECORD_POLLS (0.8 s > the FPGA forced record after 0.537 s without a trigger edge, autoset::AUTO_TIMEOUT_MS: the
/// first record after the scan setup came later than 0.3 s on the device), the whole scan SCAN_BUDGET_POLLS.
pub const SCAN_RECORD_POLLS: u32 = 80_000;
pub const SCAN_BUDGET_POLLS: u32 = 1_000_000;
/// Watchdog reload period inside the scan waits: 1 s of polls, far below the ~19 s FWDGT, so the
/// length of a check + Glitch rescan (~14.8 s worst, record read-outs outside the polls not
/// counted) does not race the FWDGT; the budgets still bound every scan, so a hung FPGA ends the
/// scan, not the kicks.
pub const SCAN_KICK_POLLS: u32 = 100_000;
/// Check of a stored phase, one budget per stage (CheckBudget). Until one 1.5 s budget covered all: on a cold
/// power-on the centring took 3-4 trim steps (48 / 60 records) and the budget ran out at the first judged phase (PHASE?
/// `settle 20 budget void 46 ms 1581`), so the stored phase stayed unchecked.
/// Centring: CENTRE_RECORDS_MAX (96) records. Cold records cost up to ~2_200 polls each (150_000 polls spent by
/// >= 69 / >= 81 records; warm ~720 polls, PHASE LOG? 8.4 ms apart), the first after the scan setup up to ~54_000
/// > (forced record, autoset::AUTO_TIMEOUT_MS): 96 x 2_200 = 211_200 -> 2.2 s.
pub const CHECK_CENTRE_BUDGET_POLLS: u32 = 250_000;
/// Settle + 3 judged phases: 26..47 records when settled (~0.7 s cold); 1.5 s. Out of budget = Unproven = the stored
/// phase is kept, so a RELOAD does not block for the post-RELOAD settle tail.
/// Worst case (boot): check 4.0 s + Glitch rescan SCAN_BUDGET_POLLS 10 s = 14.0 s of polls (+ ~5 % record read-out
/// outside the polls, 1581 ms for 1.5 s) ~14.8 s; the waits reload the watchdog (SCAN_KICK_POLLS), the UI waits that long.
pub const CHECK_VERDICT_BUDGET_POLLS: u32 = 150_000;

pub use scope_core::phase::Stored;

/// The caller's time base and scan log (fw: the DWT cycle counter, the debugger-read static ring).
pub trait ScanHost {
    /// One poll wait (fw: 10 us by the DWT; a slow-flash asm::delay took ~30 us), so the poll counts are time.
    fn poll(&self);
    /// A time stamp for `ms_since` (fw: DWT cycles, wrapping).
    fn stamp(&self) -> u32;
    /// ms since the stamp `t0` (fw: no DWT wrap inside one scan, <= ~15 s of 35.8 s).
    fn ms_since(&self, t0: u32) -> u32;
    /// Scan log record `n` (0 = the first of this scan): `log_entry`, ms since the scan start.
    fn log(&self, n: u32, entry: u32, ms: u32);
}

/// Scan log entry: phase | glitches > 0 << 6 | lane a negative << 7 | lane b negative << 18 (11 bits each).
pub fn log_entry(p: u8, r: &Record) -> u32 {
    u32::from(p & 0x3F)
        | u32::from(r.glitches > 0) << 6
        | u32::from(r.negative[0] & 0x7FF) << 7
        | u32::from(r.negative[1] & 0x7FF) << 18
}

/// (phase, glitches > 0, negative lane a, lane b) of a `log_entry`.
pub fn log_fields(e: u32) -> (u8, bool, u16, u16) {
    ((e & 0x3F) as u8, e & 0x40 != 0, (e >> 7 & 0x7FF) as u16, (e >> 18 & 0x7FF) as u16)
}

/// The capture phase of the loaded configuration: chosen, how, the stored-phase use and check, and the last scan's
/// trace + duration + log count (to size SETTLE_RECORDS / ATTEMPTS from unit evidence). Packed fields keep the fw's
/// AcqState under its 4096 B gate.
pub struct Choice {
    /// UNSET until the first establish after a configuration (boot, RELOAD).
    phase: u8,
    /// How the phase was chosen.
    how: How,
    /// The stored phase at the last choice.
    key_use: KeyUse,
    /// The last check's result: 0 none, 1 clean, 2 glitch, 3 unproven.
    check: u8,
    /// The next establish scans even with a stored phase (Self-cal, PHASE SCAN); one-shot.
    force_scan: bool,
    /// A clean scan's phase not yet taken by the caller (take_scanned).
    scanned: Option<u8>,
    /// Trace: attempts << 24 | void phase (0xFF none) << 16 | no_ready << 15 | budget_out << 14 | settle records.
    trace: u32,
    scan_ms: u32,
    /// The last scan's centring (Trace::trim_milli per lane; centre_steps | centre_budget_out << 8).
    trim: [i32; 2],
    centre_steps: u32,
    /// Records the last scan logged (ScanHost::log).
    log_count: u32,
}

impl Default for Choice {
    fn default() -> Self {
        Choice::new()
    }
}

impl Choice {
    pub const fn new() -> Self {
        Choice {
            phase: UNSET,
            how: How::None,
            key_use: KeyUse::None,
            check: 0,
            force_scan: false,
            scanned: None,
            trace: 0,
            scan_ms: 0,
            trim: [0; 2],
            centre_steps: 0,
            log_count: 0,
        }
    }

    /// (phase, how) of the loaded configuration; None before the first choice.
    pub fn state(&self) -> Option<(u8, How)> {
        (self.phase != UNSET).then_some((self.phase, self.how))
    }

    /// The stored phase at the last choice.
    pub fn key_use(&self) -> KeyUse {
        self.key_use
    }

    /// The last stored-phase check: "clean", "glitch", "unproven" (None before the first check of this configuration).
    pub fn check_result(&self) -> Option<&'static str> {
        match self.check {
            1 => Some("clean"),
            2 => Some("glitch"),
            3 => Some("unproven"),
            _ => None,
        }
    }

    /// (attempts, settle records, no READY, budget out, void phase, scan ms) of the last scan; None before one ran.
    pub fn trace(&self) -> Option<(u8, u32, bool, bool, Option<u8>, u32)> {
        let t = self.trace;
        let void = (t >> 16) as u8;
        (t != 0).then(|| {
            (
                (t >> 24) as u8,
                t & 0x3FFF,
                t & 0x8000 != 0,
                t & 0x4000 != 0,
                (void != 0xFF).then_some(void),
                self.scan_ms,
            )
        })
    }

    /// (trim milli-codes lane a, lane b, centring steps, the centring's own budget ran out) of the last scan.
    pub fn trim(&self) -> (i32, i32, u8, bool) {
        let steps = self.centre_steps;
        (self.trim[0], self.trim[1], steps as u8, steps & 0x100 != 0)
    }

    /// Records the last scan logged (all handed to ScanHost::log in order).
    pub fn log_count(&self) -> u32 {
        self.log_count
    }

    /// A new configuration is loaded (RELOAD): the next establish chooses again.
    pub fn forget(&mut self) {
        self.phase = UNSET;
        self.how = How::None;
    }

    /// The next establish scans (forget + one-shot force): a clean result replaces the stored phase.
    pub fn rescan(&mut self) {
        self.forget();
        self.force_scan = true;
    }

    /// A start refused before the choice spends a forced scan: no pending scan for a later start.
    pub fn drop_forced_scan(&mut self) {
        self.force_scan = false;
    }

    /// Console PHASE n: apply `p` now and keep it until the next configuration.
    pub fn set<B: Bus>(&mut self, bus: &mut B, p: u8) {
        let p = p % PERIOD;
        super::apply(bus, p);
        self.phase = p;
        self.how = How::Set;
    }

    /// A clean scan's phase not yet stored by the caller (once: cleared here).
    pub fn take_scanned(&mut self) -> Option<u8> {
        self.scanned.take()
    }

    /// The phase of the loaded configuration: the chosen one, or `establish` when none is (UNSET).
    pub fn chosen<B: Bus>(
        &mut self,
        bus: &mut B,
        claim: &mut Claim,
        env: &mut ScanEnv,
        stored: impl FnOnce(&mut B) -> Stored,
    ) -> u8 {
        match self.phase {
            UNSET => {
                let s = stored(bus);
                self.establish(bus, claim, env, s)
            }
            p => p,
        }
    }

    /// Phase of a fresh configuration: the stored phase of its key after a check (Clean / Unproven keep it), else a
    /// scan (`calibrate`). The scan setup is written; the caller writes the user setup and applies the phase afterwards.
    #[inline(never)]
    pub fn establish<B: Bus>(
        &mut self,
        bus: &mut B,
        claim: &mut Claim,
        env: &mut ScanEnv,
        stored: Stored,
    ) -> u8 {
        let force = core::mem::take(&mut self.force_scan);
        self.check = 0;
        // Only a stored phase of this key is used (a mismatch scans, nothing kept)
        let (key_use, keep) = match stored {
            Stored::Match(p) => (KeyUse::Match, Some(p)),
            Stored::Mismatch => (KeyUse::Mismatch, None),
            Stored::NoneStored => (KeyUse::None, None),
        };
        self.key_use = key_use;
        // a forced scan (Self-cal Done, PHASE SCAN) that finds no clean run keeps the stored phase too
        let Some(p) = keep.filter(|_| !force) else {
            return self.calibrate(bus, claim, env, keep);
        };
        match self.check(bus, claim, env, p) {
            Check::Glitch => {
                self.check = 2;
                self.calibrate(bus, claim, env, Some(p))
            }
            c => {
                self.check = if c == Check::Clean { 1 } else { 3 };
                self.phase = p;
                self.how = How::Stored;
                p
            }
        }
    }

    /// Scan every phase with the scan setup (calibrate_logged) and keep the centre of the clean run (FALLBACK if no
    /// phase is clean or the lanes never flip at GND). ~1 s after a settled offset (settle + 2 records per phase); up to
    /// ~5.5 s settle after an offset step / RELOAD; at most SCAN_BUDGET_POLLS (~10 s) in all. A clean result waits in
    /// take_scanned. `keep` = the stored phase of this key (a Glitch check's rescan or a forced scan): kept when the
    /// scan finds no clean run (a large input crossing GND glitches every phase) or does not settle, else FALLBACK.
    fn calibrate<B: Bus>(
        &mut self,
        bus: &mut B,
        claim: &mut Claim,
        env: &mut ScanEnv,
        keep: Option<u8>,
    ) -> u8 {
        let scan = self.traced(bus, env, |bus, wait, cx| {
            calibrate_logged(bus, claim, SCAN_BUDGET_POLLS, wait, cx)
        });
        let (p, how) = match (scan, keep) {
            (Scan::Centre(p), _) => {
                self.scanned = Some(p);
                (p, How::Scan)
            }
            (_, Some(p)) => (p, How::Stored),
            (Scan::NoClean, None) => (FALLBACK, How::Fallback),
            (Scan::Unsettled, None) => (FALLBACK, How::Unsettled),
        };
        self.phase = p;
        self.how = how;
        p
    }

    /// Check stored phase `p` with the scan setup (check_logged, CHECK_*_BUDGET_POLLS).
    fn check<B: Bus>(&mut self, bus: &mut B, claim: &mut Claim, env: &mut ScanEnv, p: u8) -> Check {
        self.traced(bus, env, |bus, wait, cx| {
            let budget = CheckBudget {
                centre: CHECK_CENTRE_BUDGET_POLLS,
                verdict: CHECK_VERDICT_BUDGET_POLLS,
            };
            check_logged(bus, claim, budget, wait, cx, p)
        })
    }

    /// `run` (the scan or the check of a stored phase) on the scan setup (written first), with the waits (one
    /// ScanHost::poll each, `kick` every SCAN_KICK_POLLS) and the trace / log / duration for PHASE? and PHASE LOG?.
    #[inline]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn traced<B: Bus, R>(
        &mut self,
        bus: &mut B,
        env: &mut ScanEnv,
        run: impl FnOnce(&mut B, &mut dyn FnMut(), ScanCtx) -> R,
    ) -> R {
        // `run` goes through a dyn call that stores its result: one traced instance per bus, not per result type.
        let mut run = Some(run);
        let mut result = None;
        self.traced_dyn(bus, env, &mut |bus, wait, cx| {
            result = Some((run.take().unwrap())(bus, wait, cx));
        });
        result.unwrap()
    }

    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    #[expect(
        clippy::type_complexity,
        reason = "the tuple / closure type is the shape of one table row or callback, read once at this place; an alias used once only adds an indirection"
    )]
    fn traced_dyn<B: Bus>(
        &mut self,
        bus: &mut B,
        env: &mut ScanEnv,
        run: &mut dyn FnMut(&mut B, &mut dyn FnMut(), ScanCtx),
    ) {
        let (cal, setup, host) = (env.cal, env.setup, env.host);
        let kick = &mut *env.kick;
        let scan = scan_setup(setup);
        write_scan_setup(bus, cal, &scan);
        let mut polls = 0u32;
        let mut wait = || {
            host.poll();
            polls = polls.wrapping_add(1);
            if polls.is_multiple_of(SCAN_KICK_POLLS) {
                kick();
            }
        };
        let mut trace = Trace::default();
        let t0 = host.stamp();
        self.log_count = 0;
        let mut n = 0u32;
        let mut log = |p: u8, r: &Record| {
            host.log(n, log_entry(p, r), host.ms_since(t0));
            n += 1;
        };
        let ofs = scan_offsets(cal, &scan);
        run(
            bus,
            &mut wait,
            ScanCtx {
                window: ScanWindow::of(&scan),
                polls: SCAN_RECORD_POLLS,
                trace: &mut trace,
                log: &mut log,
                ofs: Some(&ofs),
            },
        );
        self.log_count = n;
        self.scan_ms = host.ms_since(t0);
        self.trim = trace.trim_milli;
        self.centre_steps = u32::from(trace.centre_steps) | u32::from(trace.centre_budget_out) << 8;
        self.trace = u32::from(trace.attempts) << 24
            | u32::from(trace.void_phase.unwrap_or(0xFF)) << 16
            | u32::from(trace.no_ready) << 15
            | u32::from(trace.budget_out) << 14
            | trace.settle_records.min(0x3FFF);
    }
}

/// The scan setup's register writes (start::start) in their own frame: inlined, start's frame pushed traced past the
/// stack guard's 1 KB (fw stack_guard.rs: no frame > 1 KB).
#[inline(never)]
fn write_scan_setup<B: Bus>(bus: &mut B, cal: &Cal, scan: &Setup) {
    crate::start::start(bus, cal, scan);
}
