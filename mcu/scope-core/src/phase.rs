//! The capture phase as it is stored, its key and the verdict on it, defined once: fpgamap's scan
//! makes the record, settings stores it and answers the verdict, the fw hands one to the other.

/// The FPGA configuration a capture phase was scanned on: the rows `regs::IMAGE_ID`,
/// `regs::BUILD` and `regs::IMAGE_KIND`. One image id covers every build of a register map, so the
/// id alone would reuse a phase across two different builds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PhaseKey {
    pub image: u16,
    pub build: u16,
    pub kind: u16,
}

/// A capture phase (0 to period - 1) with the configuration it was scanned on: what a clean scan
/// gives and the settings store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CapPhase {
    pub key: PhaseKey,
    pub phase: u8,
}

/// The stored phase for the loaded configuration's key (settings::stored_phase_for).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stored {
    /// No stored phase (never scanned clean, or a format-1 block keyed on the id alone): scan.
    NoneStored,
    /// A phase of another key (image id, build or kind differ): scanned, the stored phase is not
    /// used.
    Mismatch,
    /// The phase stored for this key: checked, not scanned.
    Match(u8),
}
