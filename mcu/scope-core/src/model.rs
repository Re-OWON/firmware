//! Which model this scope is: its tag from the identity area of the internal flash
//! (`fe::MASTER_ADDR`) and the tables of the models, one per board. Read only.

use core::num::NonZeroU8;

/// The tag's field in the identity area: ASCII, then zeros up to the next field.
const TAG_FIELD: core::ops::Range<usize> = 0x3C..0x50;

/// Shown for a tag field that holds no text.
const NO_TAG: &str = "-";

/// The signal generator of a model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Generator {
    /// The top frequency the maker names for the model. The hardware plays every frequency of
    /// `gen::Shape::max_uhz`; above this one the scope is out of its specification.
    pub spec_mhz: NonZeroU8,
}

/// The highest range of the capacitance meter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapTop {
    Mf2,
    Mf20,
}

/// What a model has and how it is called.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Profile {
    /// The tag of its identity area.
    tag: &'static str,
    /// The name on the case.
    pub name: &'static str,
    /// None = the model has no generator.
    pub generator: Option<Generator>,
    pub cap_top: CapTop,
}

const GEN_25: Option<Generator> = generator(25);
const GEN_30: Option<Generator> = generator(30);
/// The generator of the top model: every frequency the hardware plays is in its specification.
pub const TOP_GENERATOR: Option<Generator> = GEN_30;

const fn generator(spec_mhz: u8) -> Option<Generator> {
    match NonZeroU8::new(spec_mhz) {
        Some(spec_mhz) => Some(Generator { spec_mhz }),
        None => None,
    }
}

const fn row(
    (tag, name): (&'static str, &'static str),
    generator: Option<Generator>,
    cap_top: CapTop,
) -> Profile {
    Profile { tag, name, generator, cap_top }
}

/// The models on the board of the HDS307S. An image runs on its own board only, so the firmware
/// names the table of its board and holds no other.
pub const HDS307S_BOARD: &[Profile] = &[
    row(("HDS242_1", "HDS242"), None, CapTop::Mf2),
    row(("HDS242S_1", "HDS242S"), GEN_25, CapTop::Mf2),
    row(("HDS272_1", "HDS272"), None, CapTop::Mf2),
    row(("HDS272S_1", "HDS272S"), GEN_25, CapTop::Mf2),
    row(("HDS272SE_1", "HDS307S"), GEN_30, CapTop::Mf20),
];
/// The models on the board `regs::board::HDS2102_LS`.
pub const HDS2102_LS_BOARD: &[Profile] = &[
    row(("HDS2102_LS", "HDS2102"), None, CapTop::Mf2),
    row(("HDS2102S_LS", "HDS2102S"), GEN_25, CapTop::Mf2),
    row(("HDS2102SE_LS", "HDS310S"), GEN_30, CapTop::Mf20),
];
/// The models on the board `regs::board::HDS2202_LS`.
pub const HDS2202_LS_BOARD: &[Profile] = &[
    row(("HDS2202_LS", "HDS2202"), None, CapTop::Mf2),
    row(("HDS2202S_LS", "HDS2202S"), GEN_25, CapTop::Mf2),
    row(("HDS2202SE_LS", "HDS3202S"), GEN_30, CapTop::Mf20),
];

/// A tag that is not in the table: nothing is offered that the scope may not have.
static UNKNOWN: Profile = row(("", "unknown model"), None, CapTop::Mf2);

/// The model of this scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Model {
    /// The tag as the identity area holds it, also one that is not in the table.
    pub tag: &'static str,
    pub profile: &'static Profile,
}

impl Model {
    /// The model of the identity area `area` (its first `N` bytes) among those of a board.
    pub fn of<const N: usize>(area: &'static [u8; N], board: &'static [Profile]) -> Model {
        const { assert!(N >= TAG_FIELD.end, "the area holds the whole field") };
        Model::with(tag_in(&area[TAG_FIELD]), board.iter())
    }

    /// The model with the tag `tag` on any board: for tools and tests, which run without one.
    pub fn of_tag(tag: &'static str) -> Model {
        let boards = [HDS307S_BOARD, HDS2102_LS_BOARD, HDS2202_LS_BOARD];
        Model::with(tag, boards.into_iter().flatten())
    }

    fn with(tag: &'static str, mut rows: impl Iterator<Item = &'static Profile>) -> Model {
        Model { tag, profile: rows.find(|p| p.tag == tag).unwrap_or(&UNKNOWN) }
    }
}

/// The text of the tag field. Letters, digits, '_' and '-' only: the tag goes into SCPI and JSON
/// replies.
fn tag_in(field: &[u8]) -> &str {
    core::ffi::CStr::from_bytes_until_nul(field)
        .ok()
        .and_then(|text| text.to_str().ok())
        .filter(|t| {
            !t.is_empty() && t.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        })
        .unwrap_or(NO_TAG)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(tag: &[u8], board: &'static [Profile]) -> Model {
        let mut area = [0; 0x100];
        area[0x3C..][..tag.len()].copy_from_slice(tag);
        area[0x50..0x57].copy_from_slice(b"HDS307S"); // the next field
        Model::of(std::boxed::Box::leak(std::boxed::Box::new(area)), board)
    }

    const BOARDS: [&[Profile]; 3] = [HDS307S_BOARD, HDS2102_LS_BOARD, HDS2202_LS_BOARD];

    /// A wrong row gives a scope the name of another model, a generator it does not have or the
    /// out-of-specification warning at the wrong frequency. A tag of another board is unknown.
    #[test]
    fn each_tag_gives_its_own_model_on_its_own_board_only() {
        for (home, tag, name, spec_mhz, cap_top) in [
            (0, "HDS242_1", "HDS242", None, CapTop::Mf2),
            (0, "HDS242S_1", "HDS242S", Some(25), CapTop::Mf2),
            (0, "HDS272_1", "HDS272", None, CapTop::Mf2),
            (0, "HDS272S_1", "HDS272S", Some(25), CapTop::Mf2),
            (0, "HDS272SE_1", "HDS307S", Some(30), CapTop::Mf20),
            (1, "HDS2102_LS", "HDS2102", None, CapTop::Mf2),
            (1, "HDS2102S_LS", "HDS2102S", Some(25), CapTop::Mf2),
            (1, "HDS2102SE_LS", "HDS310S", Some(30), CapTop::Mf20),
            (2, "HDS2202_LS", "HDS2202", None, CapTop::Mf2),
            (2, "HDS2202S_LS", "HDS2202S", Some(25), CapTop::Mf2),
            (2, "HDS2202SE_LS", "HDS3202S", Some(30), CapTop::Mf20),
        ] {
            for (i, board) in BOARDS.into_iter().enumerate() {
                let m = model(tag.as_bytes(), board);
                let p = m.profile;
                let got = (p.name, p.generator.map(|g| g.spec_mhz.get()), p.cap_top);
                let unknown = ("unknown model", None, CapTop::Mf2);
                let want = if i == home { (name, spec_mhz, cap_top) } else { unknown };
                assert_eq!((m.tag, got), (tag, want), "on board {i}");
            }
        }
    }

    /// A damaged record, or one of a board without an image, must not offer a generator.
    #[test]
    fn a_tag_outside_the_table_is_an_unknown_model_without_a_generator() {
        for (field, tag) in [
            (&b"HDS2102S_1"[..], "HDS2102S_1"),
            (b"HDS272S", "HDS272S"),
            (b"", "-"),
            (&[0xFF; 20], "-"),
            (b"HDS,\"1", "-"),
        ] {
            for board in BOARDS {
                let m = model(field, board);
                assert_eq!((m.tag, m.profile.name), (tag, "unknown model"));
                assert_eq!(m.profile.generator, None);
            }
        }
    }
}
