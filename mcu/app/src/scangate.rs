//! Entry gate of the capture-phase scan paths (row, review process/reviews/2026-12-11-capphase-n3-fable.md).
//! Console `PHASE SCAN`, console `RELOAD` and the Self-cal Done restart each rescan the capture phase (or reload the FPGA)
//! inside the main-loop pass and restart the acquisition. That must not run under a read-out that waits for the record
//! (SCPI CHn? screen wait, CSV file save), under a running flash screenshot (it owns the 0xA0-0xA5 read-back; a scan
//! clears its hold, and RELOAD reloads the FPGA under it), or over a held record (the scan restart would lose it).
//! The shadow loop is NOT an input: a scan preempts a running shadow run (fw: `shadow.abort`), because the loop is on by
//! default and the scan would otherwise be unreachable. Pure logic (host tests in loop_gate_tests.rs).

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
    /// An SCPI `CHn?` screen wait is open (fpgamap start::ScreenWait, open while its record is taken).
    pub screen_wait: bool,
    /// A CSV file save is running (fw csv_io::CsvIo::active).
    pub csv: bool,
    /// A flash screenshot save is running (fw shot_io::ShotIo::active).
    pub shot: bool,
    /// A held record: RUN/STOP stopped, or a finished Single (fw acquire::is_stopped / acquire::held).
    pub held: bool,
}

/// The decision of `scan_gate`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScanGate {
    /// Run the scan / switch.
    Go,
    /// Do nothing and answer with this line (console entries only; no `\r\n`).
    Refuse(&'static str),
    /// Self-cal Done only: no rescan; the correction is stored and the restart keeps the stored phase.
    Skip,
}

/// The gate. Order of the reasons: read-out (screen wait, CSV) before screenshot before held.
/// PHASE SCAN refuses all four. RELOAD reloads the FPGA, which discards a held record anyway ("RELOAD under STOP ends
/// running"), so it refuses the first three only. A Self-cal Done skips its rescan under the first three and goes
/// over a held record.
pub const fn scan_gate(entry: ScanEntry, busy: ScanBusy) -> ScanGate {
    let readout = busy.screen_wait || busy.csv;
    match entry {
        ScanEntry::PhaseScan => {
            if readout {
                ScanGate::Refuse("ERR PHASE SCAN read-out busy")
            } else if busy.shot {
                ScanGate::Refuse("ERR PHASE SCAN busy")
            } else if busy.held {
                ScanGate::Refuse("ERR PHASE SCAN held")
            } else {
                ScanGate::Go
            }
        }
        ScanEntry::Reload => {
            if readout {
                ScanGate::Refuse("ERR RELOAD read-out busy")
            } else if busy.shot {
                ScanGate::Refuse("ERR RELOAD busy")
            } else {
                ScanGate::Go
            }
        }
        ScanEntry::SelfCalDone => {
            if readout || busy.shot {
                ScanGate::Skip
            } else {
                ScanGate::Go
            }
        }
    }
}
