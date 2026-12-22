//! The capture-phase store key and its verdict, defined once: settings stores the key with the phase and
//! answers the verdict, fpgamap's phase choice reads it, the fw hands one to the other.

/// The FPGA configuration a capture phase was scanned on: image id (0xBE), build (0x06) and image kind (0x05). One
/// image id covers every build of a register map, so the id alone would reuse a phase across two different builds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PhaseKey {
    pub image: u16,
    pub build: u16,
    pub kind: u16,
}

/// The stored phase for the loaded configuration's key (settings::stored_phase_for).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stored {
    /// No stored phase (never scanned clean, or a format-1 block keyed on the id alone): scan.
    NoneStored,
    /// A phase of another key (image id, build or kind differ): scanned, the stored phase is not used.
    Mismatch,
    /// The phase stored for this key: checked, not scanned.
    Match(u8),
}
