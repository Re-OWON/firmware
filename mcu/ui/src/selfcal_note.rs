//! What the menu and the note line say about a Self-cal run.
use crate::menu::{Act, Menu};
use crate::note::Note;
use scope_core::selfcal::Fail;

/// A Self-cal run as the user and the console are told of it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SelfCalNote {
    Running,
    /// The new correction is in force and stored.
    Done,
    /// The new correction is in force until power-off: there is no store.
    Unsaved,
    Failed(Fail),
    /// The scope has no factory calibration record to start from.
    NoCalibration,
    /// An acquisition of the run did not start.
    NoAcquisition,
    Cancelled,
}

impl SelfCalNote {
    /// The word of the console SCAL line; host scripts read it.
    pub const fn tag(self) -> &'static str {
        match self {
            SelfCalNote::Running => "Running",
            SelfCalNote::Done => "Done",
            SelfCalNote::Unsaved => "Unsaved",
            SelfCalNote::Failed(Fail::Signal) => "Fail sig",
            SelfCalNote::Failed(Fail::Clipped) => "Fail clip",
            SelfCalNote::Failed(Fail::Range) => "Fail rng",
            SelfCalNote::Failed(Fail::NoConverge) => "Fail conv",
            SelfCalNote::Failed(Fail::NoData | Fail::NoMaster | Fail::NoAcq) => "No data",
            SelfCalNote::NoCalibration => "No cal",
            SelfCalNote::NoAcquisition => "No acq",
            SelfCalNote::Cancelled => "Cancel",
        }
    }
}

/// The `note=` field of the console SCAL line: the item box while it holds a Self-cal note, else
/// the tag of the note line, "-" with neither.
pub fn console_tag(menu: &Menu, line: &Note) -> &'static str {
    let tag = line.tag();
    menu.note(Act::SelfCal).unwrap_or(if tag.is_empty() { "-" } else { tag })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::note::{Message, SettingsFallback};

    /// The start of a run as the firmware shows it.
    fn start(menu: &mut Menu) {
        menu.set_selfcal_running();
    }

    /// The end of a run as the firmware shows it: item box free, result on the note line.
    fn end(menu: &mut Menu, line: &mut Note, end: SelfCalNote) -> bool {
        menu.clear_note(Act::SelfCal);
        line.show(0, Message::SelfCal(end))
    }

    /// Host scripts read these words: they stay as they are, byte for byte.
    #[test]
    fn console_tag_of_every_state() {
        let ends = [
            (SelfCalNote::Done, "Done", Some("Self-cal done")),
            (
                SelfCalNote::Failed(Fail::Signal),
                "Fail sig",
                Some("Inputs not idle - disconnect them"),
            ),
            (
                SelfCalNote::Failed(Fail::Clipped),
                "Fail clip",
                Some("Inputs not idle - disconnect them"),
            ),
            (SelfCalNote::Failed(Fail::Range), "Fail rng", Some("Offset out of range")),
            (SelfCalNote::Failed(Fail::NoConverge), "Fail conv", Some("Self-cal did not converge")),
            (SelfCalNote::Failed(Fail::NoData), "No data", Some("No acquisition - retry")),
            (SelfCalNote::NoCalibration, "No cal", Some("No factory calibration record")),
            (SelfCalNote::NoAcquisition, "No acq", Some("No acquisition - retry")),
            (SelfCalNote::Cancelled, "Cancel", Some("Self-cal cancelled")),
            (SelfCalNote::Unsaved, "Unsaved", Some("Done - not saved, lost at power-off")),
        ];
        for (state, tag, words) in ends {
            let (mut menu, mut line) = (Menu::new(), Note::new());
            assert_eq!(console_tag(&menu, &line), "-", "before any run");
            start(&mut menu);
            assert_eq!(console_tag(&menu, &line), "Running");
            assert_eq!(menu.note(Act::SelfCal), Some("Running"), "the item box shows the word");
            assert_eq!(end(&mut menu, &mut line, state), words.is_some());
            assert_eq!((console_tag(&menu, &line), line.text()), (tag, words));
            assert_eq!(menu.note(Act::SelfCal), None);
            line.clear();
            assert_eq!(console_tag(&menu, &line), "-", "a key clears the note line");
        }
    }

    /// The item box has one note for all items: a later one of another item ends "Running".
    #[test]
    fn console_tag_with_notes_of_others() {
        let (mut menu, mut line) = (Menu::new(), Note::new());
        start(&mut menu);
        line.show(0, Message::Settings(SettingsFallback::Damaged));
        assert_eq!(console_tag(&menu, &line), "Running", "the item box comes first");
        menu.clear_note(Act::Hold);
        assert_eq!(console_tag(&menu, &line), "Running", "only its own item clears it");
        menu.set_note(Act::Hold, "Mask off");
        assert_eq!(console_tag(&menu, &line), "Lost", "the tag of any note line is read");
        menu.set_note(Act::SaveFile, "Running");
        assert_eq!(console_tag(&menu, &line), "Lost", "the word of another item does not count");
    }
}
