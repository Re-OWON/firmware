//! The note line: show / clear / expire, the file-save result and the Shot-key File no. advance.
use crate::pass::state::{AcqState, UiState};
use ui::screen::Page;

/// Change the note slot (the band redraws by ui::screen::dirty); a key press clears it (moved to the app with the key route).
pub(crate) use app::key_route::{note_key_clears, note_show};

/// The time of a timed note passed: the band redraws by ui::screen::dirty.
pub(crate) fn note_expire(note: &mut ui::note::Note, ms: u32) {
    note.expire(ms);
}

/// A finished file save on the note line (routed by `Note::file_result`): only a result it has no text for
/// (NoData, ...) stays in the Save item box. Saving onto an existing image file
/// replaces it silently (shot_io `open_len`); Exists (CSV: another file under the name) is a red note.
#[inline(never)]
pub(crate) fn file_result_note(ui: &mut UiState, ms: u32, result: files::FileResult, name: &str) {
    let mut routed = false;
    note_show(&mut ui.note, |n| routed = n.file_result(ms, result, name));
    if !routed {
        ui.menu.set_note(ui::menu::Act::SaveFile, result.word());
    }
}

/// `FileState::shot_from_key`: the running screenshot came from the Shot key (set at the start, taken at its end).
#[inline(never)]
pub(crate) fn shot_mark(slot: &mut bool, from_key: bool) {
    *slot = from_key;
}

/// A Shot-key image save that ended Saved advances File no. (8 wraps to 1); the settings saver
/// writes it with the next debounced record.
#[inline(never)]
pub(crate) fn shot_advance(
    slot: &mut bool,
    app: &mut app::command::App,
    result: files::FileResult,
) {
    if core::mem::take(slot) && result == files::FileResult::Saved {
        app.advance_file_number();
    }
}

/// The note line the page now up shows, as `NOTE?` and the `SETUP3?` note field read it back.
pub(crate) struct ShownNote<'a> {
    /// `ui::note::Note::tag` of the shared note line; "" for a page's own note (it has none).
    pub(crate) tag: &'a str,
    pub(crate) text: &'a str,
    /// Drawn in the error tone (red): the shared line's `Tone::Error`, every page note (DMM / GEN draw theirs red).
    pub(crate) error: bool,
}

/// THE reader of the note the current page draws: the one place that knows the three holders. A test screen draws the
/// shared note line only (`ui.note`, drawn last on every page). On the DMM page the session note (`ui.dmm_ui.note`: log
/// start / stop, hold, REL, `ui::fresh_look::dmm_page`) wins when set; on the GEN page the output-pill note
/// (`gen_ui().note`, drawn only while the output is off, `ui::gen_screen::view_rows`) wins when shown; otherwise
/// the shared line answers. None = no note drawn.
#[inline(never)]
pub(crate) fn shown_note<'a>(ui: &'a UiState, acq: &'a AcqState) -> Option<ShownNote<'a>> {
    let page_note = match ui::screen::page(ui.redraw.test_screen().map(usize::from), acq.app.mode())
    {
        Page::Dmm => ui.dmm_ui.note().map_or("", ui::dmm_screen::note_text),
        Page::Gen if !acq.app.gen_settings().on => acq.app.gen_ui().note(),
        Page::Gen | Page::Scope | Page::Test(_) => "",
    };
    if !page_note.is_empty() {
        return Some(ShownNote { tag: "", text: page_note, error: true });
    }
    ui.note.text().map(|text| ShownNote {
        tag: ui.note.tag(),
        text,
        error: ui.note.tone() == ui::note::Tone::Error,
    })
}
