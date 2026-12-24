//! The generator's shape kinds and settings fields with their labels. The values and their limits
//! are `gen_settings::GenSettings`.

/// The shape kind (the Type of an Arb is `gen_settings::type_name`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Sine,
    Square,
    Ramp,
    Pulse,
    Arb,
    /// A steady level set by the Offset (the table is constant, `Shape::Dc`). A saved form holds
    /// the `Kind::ALL` index: a new kind goes to the end.
    Dc,
}

impl Kind {
    /// Position in `ALL` (the declaration order; the saved form holds it).
    pub fn index(self) -> u8 {
        self as u8
    }

    /// The kind at `ALL` position `i`.
    pub fn from_index(i: u8) -> Option<Kind> {
        Kind::ALL.get(usize::from(i)).copied()
    }

    pub const ALL: [Kind; 6] =
        [Kind::Sine, Kind::Square, Kind::Ramp, Kind::Pulse, Kind::Arb, Kind::Dc];
    pub fn name(self) -> &'static str {
        match self {
            Kind::Sine => "Sine",
            Kind::Square => "Square",
            Kind::Ramp => "Ramp",
            Kind::Pulse => "Pulse",
            Kind::Arb => "Arb",
            Kind::Dc => "DC",
        }
    }
}

/// One generator parameter (what a screen row edits, what SCPI addresses).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Freq,
    Period,
    Ampl,
    High,
    Offset,
    Low,
    Symmetry,
    Width,
    Duty,
    Rise,
    Fall,
    Type,
    Ohm,
    HighZ,
}
/// Number of `Field`s.
pub const FIELDS: usize = Field::HighZ as usize + 1;

impl Field {
    pub fn label(self) -> &'static str {
        match self {
            Field::Freq => "Frequency",
            Field::Period => "Period",
            Field::Ampl => "Amplitude",
            Field::High => "High level",
            Field::Offset => "Offset",
            Field::Low => "Low level",
            Field::Symmetry => "Symmetry",
            Field::Width => "Pulse width",
            Field::Duty => "Duty cycle",
            Field::Rise => "Rise time",
            Field::Fall => "Fall time",
            Field::Type => "Type",
            Field::Ohm | Field::HighZ => "Load",
        }
    }
    /// The F2 label: what F2 switches to (None: F2 does nothing on this row).
    pub fn alternate(self) -> Option<&'static str> {
        Some(match self {
            Field::Freq => "Period",
            Field::Period => "Frequency",
            Field::Ampl => "High",
            Field::High => "Amplitude",
            Field::Offset => "Low",
            Field::Low => "Offset",
            Field::Width => "Duty",
            Field::Duty => "Width",
            Field::Rise => "Fall",
            Field::Fall => "Rise",
            Field::Type => "Next",
            Field::Ohm => "High Z",
            Field::HighZ => "Ohm",
            Field::Symmetry => return None,
        })
    }
}
