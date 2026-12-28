//! Entry gate of the capture-phase scan paths.
//! Console `PHASE SCAN` / `RELOAD` and the Self-cal Done restart each rescan the capture phase (or
//! reload the FPGA) inside the main-loop pass and restart the acquisition. That must not run under
//! a read-out that waits for the record (SCPI CHn? screen wait, CSV save), under a running flash
//! screenshot (it owns the 0x60-0x64 read-back; a scan clears its hold, and RELOAD reloads the FPGA
//! under it), or over a held record (the scan restart would lose it). The take loop is NOT an
//! input: a scan preempts a running take run (fw: `take_run.abort`), because the loop is on by
//! default and the scan would be unreachable. Pure logic (host tests in loop_gate_tests.rs).

// A phase a scan can find is one that the settings record loads.
const _: () = assert!(settings::PHASE_PERIOD == fpgamap::phase::PERIOD);

/// Which scan path asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScanEntry {
    /// Console `PHASE SCAN`.
    PhaseScan,
    /// Console `RELOAD [A|B]` (FPGA reload, then the phase of the new configuration).
    Reload,
    /// Self-cal Done: the forced rescan of its restart.
    SelfCalDone,
}

/// What is going on at the entry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScanBusy {
    /// An SCPI `CHn?` screen wait is open (fpgamap screen_wait::ScreenWait, open while its record
    /// is taken).
    pub screen_wait: bool,
    /// A CSV file save is running (fw csv_io::CsvIo::active).
    pub csv: bool,
    /// A flash screenshot save is running (fw shot_io::ShotIo::active).
    pub shot: bool,
    /// A held record: RUN/STOP stopped, or a finished Single (fw acquire::is_stopped /
    /// acquire::held).
    pub held: bool,
}

/// Why an entry does not scan now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Busy {
    /// A read-out waits for the record or runs (screen wait, CSV save).
    Readout,
    /// A flash screenshot save runs.
    Screenshot,
    /// A held record that the scan restart would lose.
    Held,
}

/// The gate: None = run the scan / reload, Some = the first reason not to, in the order read-out,
/// screenshot, held. Only PHASE SCAN refuses over a held record: RELOAD reloads the FPGA, which
/// discards it anyway, and a Self-cal Done goes over it. A refused Self-cal Done stores its
/// correction and its restart keeps the stored phase.
pub const fn scan_gate(entry: ScanEntry, busy: ScanBusy) -> Option<Busy> {
    if busy.screen_wait || busy.csv {
        Some(Busy::Readout)
    } else if busy.shot {
        Some(Busy::Screenshot)
    } else if busy.held && matches!(entry, ScanEntry::PhaseScan) {
        Some(Busy::Held)
    } else {
        None
    }
}
