//! Capture phase choice of a fresh FPGA configuration (boot, RELOAD; ex fw acquire.rs `establish` /
//! `calibrate` / `check` / `traced`): the stored phase of the loaded configuration's key after a
//! `check_logged`, else a scan (`calibrate`), with the poll budgets, the watchdog kicks inside the
//! waits and the trace / scan log the console reports (PHASE?, PHASE LOG?). Generic over the `Bus`
//! and a watchdog kick callback; the time base and the scan log ring are the caller's (`ScanHost`:
//! the fw's DWT + static ring). The configuration key (scope_core::phase::PhaseKey) and the stored
//! phase stay with the caller: it hands in the lookup result (`Stored`) and stores a clean scan
//! (`Choice::take_scanned`). Host tests: tests/phase_choice.rs (bus model `Eye`).
use super::{
    Check, CheckBudget, Record, Scan, ScanCtx, ScanWindow, Trace, calibrate, check_logged,
    scan_offsets, scan_setup,
};
use super::{FALLBACK, PERIOD};
use crate::Bus;
use scope_core::fe::Cal;
use scope_core::readout::Claim;
use scope_core::setup::Setup;

/// What a choice needs besides the bus and the claim: the calibration, the user setup (the scan
/// setup derives from it), the host's watchdog kick (every SCAN_KICK_POLLS waits), time base and
/// scan log.
pub struct ScanEnv<'a> {
    pub cal: &'a Cal,
    pub setup: &'a Setup,
    pub host: &'a dyn ScanHost,
}

/// How the phase of the loaded configuration was chosen (console PHASE?).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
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

/// Phase scan bounds in 10 us polls (`ScanHost::poll`): 0.8 s per record, 10 s per scan. One record
/// may take SCAN_RECORD_POLLS (0.8 s > the FPGA forced record after 0.537 s without a trigger edge,
/// autoset::AUTO_TIMEOUT_MS: the first record after the scan setup came later than 0.3 s on the
/// device), the whole scan SCAN_BUDGET_POLLS.
pub const SCAN_RECORD_POLLS: u32 = 80_000;
pub const SCAN_BUDGET_POLLS: u32 = 1_000_000;
/// Watchdog reload period inside the scan waits: 1 s of polls, far below the ~19 s FWDGT, so the
/// length of a check + Glitch rescan (~14.8 s worst, record read-outs outside the polls not
/// counted) does not race the FWDGT; the budgets still bound every scan, so a hung FPGA ends the
/// scan, not the kicks.
pub const SCAN_KICK_POLLS: u32 = 100_000;
/// Check of a stored phase, one budget per stage (CheckBudget). Until one 1.5 s budget covered all:
/// on a cold power-on the centring took 3-4 trim steps (48 / 60 records) and the budget ran out at
/// the first judged phase (PHASE? `settle 20 budget void 46 ms 1581`), so the stored phase stayed
/// unchecked. Centring: CENTRE_RECORDS_MAX (96) records. Cold records cost up to ~2_200 polls each
/// (150_000 polls spent by >= 69 / >= 81 records; warm ~720 polls, PHASE LOG? 8.4 ms apart), the
/// first after the scan setup up to ~54_000 (forced record, autoset::AUTO_TIMEOUT_MS): 96 x 2_200 =
/// 211_200 -> 2.2 s.
pub const CHECK_CENTRE_BUDGET_POLLS: u32 = 250_000;
/// Settle + 3 judged phases: 26..47 records when settled (~0.7 s cold); 1.5 s. Out of budget =
/// Unproven = the stored phase is kept, so a RELOAD does not block for the post-RELOAD settle tail.
/// Worst case (boot): check 4.0 s + Glitch rescan SCAN_BUDGET_POLLS 10 s = 14.0 s of polls (+ ~5 %
/// record read-out outside the polls, 1581 ms for 1.5 s) ~14.8 s; the waits reload the watchdog
/// (SCAN_KICK_POLLS), the UI waits that long.
pub const CHECK_VERDICT_BUDGET_POLLS: u32 = 150_000;

use scope_core::phase::Stored;

/// The caller's time base and scan log (fw: the DWT cycle counter, the debugger-read static ring).
pub trait ScanHost {
    /// One poll wait (fw: 10 us by the DWT; a slow-flash asm::delay took ~30 us), so the poll
    /// counts are time.
    fn poll(&self);
    /// Watchdog kick, every SCAN_KICK_POLLS polls of a scan.
    fn kick(&self);
    /// A time stamp for `ms_since` (fw: DWT cycles, wrapping).
    fn stamp(&self) -> u32;
    /// ms since the stamp `t0` (fw: no DWT wrap inside one scan, <= ~15 s of 35.8 s).
    fn ms_since(&self, t0: u32) -> u32;
    /// Scan log record `n` (0 = the first of this scan): `log_entry`, ms since the scan start.
    fn log(&self, n: u32, entry: u32, ms: u32);
}

/// Scan log entry: phase | glitches > 0 << 6 | lane a negative << 7 | lane b negative << 18 (11
/// bits each).
pub fn log_entry(p: u8, r: &Record) -> u32 {
    u32::from(p & 0x3F)
        | u32::from(r.glitches() > 0) << 6
        | u32::from(r.negative[0] & 0x7FF) << 7
        | u32::from(r.negative[1] & 0x7FF) << 18
}

/// One record of the scan log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LogRecord {
    pub phase: u8,
    /// The record had glitches.
    pub glitch: bool,
    /// Negative samples of lanes a / b.
    pub negative: [u16; 2],
}

/// The record of a `log_entry`.
pub fn log_fields(e: u32) -> LogRecord {
    LogRecord {
        phase: (e & 0x3F) as u8,
        glitch: e & 0x40 != 0,
        negative: [(e >> 7 & 0x7FF) as u16, (e >> 18 & 0x7FF) as u16],
    }
}

/// The capture phase of the loaded configuration: chosen, how, the stored-phase use and check, and
/// the last scan's trace, duration and log count.
pub struct Choice {
    /// The phase and how it was chosen; None until the first establish after a configuration (boot,
    /// RELOAD).
    chosen: Option<(u8, How)>,
    /// The stored phase at the last choice.
    key_use: KeyUse,
    /// The last stored-phase check of this configuration.
    checked: Option<Check>,
    /// The rule of the next establish; one-shot.
    next: NextChoice,
    /// A clean scan's phase not yet taken by the caller (take_scanned).
    scanned: Option<u8>,
    /// The last scan or check; None before one ran.
    last_scan: Option<LastScan>,
    /// Records the last scan logged (ScanHost::log).
    log_count: u32,
}

/// When the next establish scans.
#[derive(Clone, Copy, PartialEq, Eq)]
enum NextChoice {
    /// Without a stored phase of the key, or when its check glitches.
    ScanIfNeeded,
    /// As ScanIfNeeded, but it hands back once before that scan (`Choice::pause_before_scan`).
    PauseBeforeScan,
    /// Even with a stored phase: Self-cal, PHASE SCAN, after the pause.
    Scan,
    /// As Scan, but it hands back once before it.
    PauseBeforeForcedScan,
}

/// What `Choice::traced` runs on the scan setup.
enum Job {
    Scan,
    /// The check of this stored phase.
    Check(u8),
}

/// The result of a `Job`, of its own kind.
enum Verdict {
    Scan(Scan),
    Check(Check),
}

/// How the last scan or check went and how long it took.
struct LastScan {
    trace: Trace,
    duration_ms: u32,
}

impl Default for Choice {
    fn default() -> Self {
        Choice::new()
    }
}

impl Choice {
    pub const fn new() -> Self {
        Choice {
            chosen: None,
            key_use: KeyUse::None,
            checked: None,
            next: NextChoice::ScanIfNeeded,
            scanned: None,
            last_scan: None,
            log_count: 0,
        }
    }

    /// (phase, how) of the loaded configuration; None before the first choice.
    pub fn state(&self) -> Option<(u8, How)> {
        self.chosen
    }

    /// The stored phase at the last choice.
    pub fn key_use(&self) -> KeyUse {
        self.key_use
    }

    /// The last stored-phase check (None before the first check of this configuration).
    pub fn check_result(&self) -> Option<Check> {
        self.checked
    }

    /// The last scan or check and how long it took (ms); None before one ran.
    pub fn trace(&self) -> Option<(Trace, u32)> {
        self.last_scan.as_ref().map(|l| (l.trace, l.duration_ms))
    }

    /// Records the last scan logged (all handed to ScanHost::log in order).
    pub fn log_count(&self) -> u32 {
        self.log_count
    }

    /// The host gave the log's memory to another use: the last scan has no records left.
    pub fn forget_log(&mut self) {
        self.log_count = 0;
    }

    /// A new configuration is loaded (RELOAD): the next establish chooses again.
    pub fn forget(&mut self) {
        self.chosen = None;
        self.checked = None;
    }

    /// The next establish scans (forget + one-shot force): a clean result replaces the stored
    /// phase.
    pub fn rescan(&mut self) {
        self.forget();
        self.next = NextChoice::Scan;
    }

    /// The next establish hands back (None, nothing chosen) before a scan; the one after it scans.
    /// The caller tells the user in between. A forced scan (`rescan`) stays forced.
    pub fn pause_before_scan(&mut self) {
        self.next = match self.next {
            NextChoice::ScanIfNeeded | NextChoice::PauseBeforeScan => NextChoice::PauseBeforeScan,
            NextChoice::Scan | NextChoice::PauseBeforeForcedScan => {
                NextChoice::PauseBeforeForcedScan
            }
        };
    }

    /// A start refused before the choice spends a forced scan and the pause: neither is left for a
    /// later start.
    pub fn drop_forced_scan(&mut self) {
        self.next = NextChoice::ScanIfNeeded;
    }

    /// Console PHASE n: apply `p` now and keep it until the next configuration.
    pub fn set<B: Bus>(&mut self, bus: &mut B, p: u8) {
        let p = p % PERIOD;
        super::apply(bus, p);
        self.chosen = Some((p, How::Set));
    }

    /// A clean scan's phase not yet stored by the caller (once: cleared here).
    pub fn take_scanned(&mut self) -> Option<u8> {
        self.scanned.take()
    }

    /// The phase of the loaded configuration: the chosen one, or `establish` when none is. None =
    /// paused before the scan (`pause_before_scan`).
    pub fn chosen<B: Bus>(
        &mut self,
        bus: &mut B,
        claim: &mut Claim,
        env: &mut ScanEnv,
        stored: impl FnOnce(&mut B) -> Stored,
    ) -> Option<u8> {
        match self.chosen {
            Some((p, _)) => Some(p),
            None => {
                let s = stored(bus);
                self.establish(bus, claim, env, s)
            }
        }
    }

    /// Phase of a fresh configuration: the stored phase of its key after a check (Clean / Unproven
    /// keep it), else a scan (`calibrate`). The scan setup is written; the caller writes the user
    /// setup and applies the phase afterwards.
    #[inline(never)]
    pub fn establish<B: Bus>(
        &mut self,
        bus: &mut B,
        claim: &mut Claim,
        env: &mut ScanEnv,
        stored: Stored,
    ) -> Option<u8> {
        let rule = core::mem::replace(&mut self.next, NextChoice::ScanIfNeeded);
        // Only a stored phase of this key is used (a mismatch scans, nothing kept)
        let (key_use, keep) = match stored {
            Stored::Match(p) => (KeyUse::Match, Some(p % PERIOD)),
            Stored::Mismatch => (KeyUse::Mismatch, None),
            Stored::NoneStored => (KeyUse::None, None),
        };
        self.key_use = key_use;
        // a forced scan (Self-cal Done, PHASE SCAN) that finds no clean run keeps the stored phase
        // too
        let forced = matches!(rule, NextChoice::Scan | NextChoice::PauseBeforeForcedScan);
        if let Some(p) = keep.filter(|_| !forced) {
            let check = self.check(bus, claim, env, p);
            self.checked = Some(check);
            if check != Check::Glitch {
                self.chosen = Some((p, How::Stored));
                return Some(p);
            }
        }
        if matches!(rule, NextChoice::PauseBeforeScan | NextChoice::PauseBeforeForcedScan) {
            self.next = NextChoice::Scan; // the check is done: the next establish scans at once
            return None;
        }
        Some(self.calibrate(bus, claim, env, keep))
    }

    /// Scan every phase with the scan setup (calibrate) and keep the centre of the clean run
    /// (FALLBACK if no phase or every phase is clean or the lanes never flip at GND). ~1 s after a
    /// settled offset (settle + 2 records per phase); up to ~5.5 s settle after an offset step /
    /// RELOAD; at most SCAN_BUDGET_POLLS (~10 s) in all. A clean result waits in take_scanned.
    /// `keep` = the stored phase of this key (a Glitch check's rescan or a forced scan): kept when
    /// the scan finds no clean run (a large input crossing GND glitches every phase), no bad phase
    /// or does not settle, else FALLBACK.
    fn calibrate<B: Bus>(
        &mut self,
        bus: &mut B,
        claim: &mut Claim,
        env: &mut ScanEnv,
        keep: Option<u8>,
    ) -> u8 {
        let Verdict::Scan(scan) = self.traced(bus, claim, env, Job::Scan) else {
            unreachable!("a scan job gives a scan verdict")
        };
        let (p, how) = match (scan, keep) {
            (Scan::Centre(p), _) => {
                self.scanned = Some(p);
                (p, How::Scan)
            }
            (_, Some(p)) => (p, How::Stored),
            (Scan::NoClean | Scan::AllClean, None) => (FALLBACK, How::Fallback),
            (Scan::Unsettled, None) => (FALLBACK, How::Unsettled),
        };
        self.chosen = Some((p, how));
        p
    }

    /// Check stored phase `p` with the scan setup (check_logged, CHECK_*_BUDGET_POLLS).
    fn check<B: Bus>(&mut self, bus: &mut B, claim: &mut Claim, env: &mut ScanEnv, p: u8) -> Check {
        let Verdict::Check(check) = self.traced(bus, claim, env, Job::Check(p)) else {
            unreachable!("a check job gives a check verdict")
        };
        check
    }

    /// `job` (the scan or the check of a stored phase) on the scan setup (written first), with the
    /// waits (one ScanHost::poll each, `kick` every SCAN_KICK_POLLS) and the trace / log / duration
    /// for PHASE? and PHASE LOG?.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn traced<B: Bus>(
        &mut self,
        bus: &mut B,
        claim: &mut Claim,
        env: &mut ScanEnv,
        job: Job,
    ) -> Verdict {
        let (cal, setup, host) = (env.cal, env.setup, env.host);
        let scan = scan_setup(setup);
        write_scan_setup(bus, cal, &scan);
        let mut polls = 0u32;
        let mut wait = || {
            host.poll();
            polls = polls.wrapping_add(1);
            if polls.is_multiple_of(SCAN_KICK_POLLS) {
                host.kick();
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
        let cx = ScanCtx {
            window: ScanWindow::of(&scan),
            polls: SCAN_RECORD_POLLS,
            trace: &mut trace,
            log: &mut log,
            ofs: Some(&ofs),
        };
        let verdict = match job {
            Job::Scan => Verdict::Scan(calibrate(bus, claim, SCAN_BUDGET_POLLS, &mut wait, cx)),
            Job::Check(p) => {
                let budget = CheckBudget {
                    centre: CHECK_CENTRE_BUDGET_POLLS,
                    verdict: CHECK_VERDICT_BUDGET_POLLS,
                };
                Verdict::Check(check_logged(bus, claim, budget, &mut wait, cx, p))
            }
        };
        self.log_count = n;
        self.last_scan = Some(LastScan { trace, duration_ms: host.ms_since(t0) });
        verdict
    }
}

/// The scan setup's register writes (start::start) in their own frame: inlined, start's frame
/// pushed traced past the stack guard's 1 KB (fw stack_guard.rs: no frame > 1 KB).
#[inline(never)]
fn write_scan_setup<B: Bus>(bus: &mut B, cal: &Cal, scan: &Setup) {
    crate::start::start(bus, cal, scan);
}
