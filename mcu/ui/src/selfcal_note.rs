//! What the menu and the note line say about a Self-cal run.
use crate::menu::{Act, Menu};
use crate::note::Note;

/// The `note=` field of the console SCAL line: the item box while it holds a Self-cal note, else
/// the tag of the note line, "-" with neither.
pub fn console_tag(menu: &Menu, line: &Note) -> &'static str {
    let tag = line.tag();
    menu.note(Act::SelfCal).unwrap_or(if tag.is_empty() { "-" } else { tag })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::note::SettingsFallback;

    /// The start of a run as the firmware shows it.
    fn start(menu: &mut Menu) {
        menu.set_note(Act::SelfCal, "Running");
    }

    /// The end of a run as the firmware shows it: the item box is freed, the note line has the result.
    fn end(menu: &mut Menu, line: &mut Note, tag: &'static str) -> bool {
        menu.clear_note(Act::SelfCal);
        line.selfcal_result(0, tag)
    }

    /// Host scripts read these words: they stay as they are, byte for byte.
    #[test]
    fn console_tag_of_every_state() {
        let ends = [
            ("Done", "Done", Some("Done")),
            ("Fail sig", "Fail sig", Some("Inputs not idle - disconnect them")),
            ("Fail clip", "Fail clip", Some("Inputs not idle - disconnect them")),
            ("Fail rng", "Fail rng", Some("Offset out of range")),
            ("Fail conv", "Fail conv", Some("Did not converge")),
            ("No data", "No data", Some("No acquisition - retry")),
            ("No cal", "No cal", Some("No acquisition - retry")),
            ("No acq", "No acq", Some("No acquisition - retry")),
            ("Cancel", "Cancel", Some("Cancelled")),
            // a result that no store keeps has no words on the note line
            ("Unsaved", "-", None),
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
        line.settings_fallback(0, SettingsFallback::Damaged);
        assert_eq!(console_tag(&menu, &line), "Running", "the item box comes first");
        menu.clear_note(Act::Hold);
        assert_eq!(console_tag(&menu, &line), "Running", "only its own item clears it");
        menu.set_note(Act::Hold, "Mask off");
        assert_eq!(console_tag(&menu, &line), "Lost", "the tag of any note line is read");
        menu.set_note(Act::SaveFile, "Running");
        assert_eq!(console_tag(&menu, &line), "Lost", "the word of another item does not count");
    }
}
