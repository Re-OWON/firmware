//! Which model this scope is: its tag from the identity area of the internal flash
//! (`fe::MASTER_ADDR`) and the table of the models on this board. Read only.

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

/// The models on this board.
static PROFILES: [Profile; 5] = [
    row(("HDS242_1", "HDS242"), None, CapTop::Mf2),
    row(("HDS242S_1", "HDS242S"), GEN_25, CapTop::Mf2),
    row(("HDS272_1", "HDS272"), None, CapTop::Mf2),
    row(("HDS272S_1", "HDS272S"), GEN_25, CapTop::Mf2),
    row(("HDS272SE_1", "HDS307S"), GEN_30, CapTop::Mf20),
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
    /// The model of the identity area `area` (its first `N` bytes).
    pub fn of<const N: usize>(area: &'static [u8; N]) -> Model {
        const { assert!(N >= TAG_FIELD.end, "the area holds the whole field") };
        Model::of_tag(tag_in(&area[TAG_FIELD]))
    }

    /// The model with the tag `tag`.
    pub fn of_tag(tag: &'static str) -> Model {
        Model { tag, profile: PROFILES.iter().find(|p| p.tag == tag).unwrap_or(&UNKNOWN) }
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

    fn model(tag: &[u8]) -> Model {
        let mut area = [0; 0x100];
        area[0x3C..][..tag.len()].copy_from_slice(tag);
        area[0x50..0x57].copy_from_slice(b"HDS307S"); // the next field
        Model::of(std::boxed::Box::leak(std::boxed::Box::new(area)))
    }

    /// A wrong row gives a scope the name of another model, a generator it does not have or the
    /// out-of-specification warning at the wrong frequency.
    #[test]
    fn each_tag_gives_its_own_model() {
        for (tag, name, spec_mhz, cap_top) in [
            ("HDS242_1", "HDS242", None, CapTop::Mf2),
            ("HDS242S_1", "HDS242S", Some(25), CapTop::Mf2),
            ("HDS272_1", "HDS272", None, CapTop::Mf2),
            ("HDS272S_1", "HDS272S", Some(25), CapTop::Mf2),
            ("HDS272SE_1", "HDS307S", Some(30), CapTop::Mf20),
        ] {
            let m = model(tag.as_bytes());
            let p = m.profile;
            assert_eq!((m.tag, p.name), (tag, name));
            assert_eq!(p.generator.map(|g| g.spec_mhz.get()), spec_mhz, "{tag}");
            assert_eq!(p.cap_top, cap_top, "{tag}");
        }
    }

    /// The record of a scope with another board, or a damaged one, must not offer a generator.
    #[test]
    fn a_tag_outside_the_table_is_an_unknown_model_without_a_generator() {
        for (field, tag) in [
            (&b"HDS2102S_LS"[..], "HDS2102S_LS"),
            (b"HDS272S", "HDS272S"),
            (b"", "-"),
            (&[0xFF; 20], "-"),
            (b"HDS,\"1", "-"),
        ] {
            let m = model(field);
            assert_eq!((m.tag, m.profile.name), (tag, "unknown model"));
            assert_eq!(m.profile.generator, None);
        }
    }
}
