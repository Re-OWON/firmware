//! `--scope`: the scope screen from `SETUP?` replies, raw records and `SET` operands.
use crate::render;
use crate::scope_reply::{AboutNote, Held, ScopeState, Ui3, scope_state};
use crate::screens::{put_png, write_565};
use scope_core::focus::Focus;
use std::path::Path;
use ui::Image;
use ui::main_screen::TEXT_SLOTS;

/// The console `FOCUS?` reply (console reply/keys.rs focus; names of fw pass/keys.rs focus_query).
pub(crate) fn focus_of_reply(reply: &str) -> Result<Focus, String> {
    Ok(match reply.trim_end().strip_prefix("FOCUS ") {
        Some("CH1") => Focus::Channel(scope_core::channel::ChannelId::Ch1),
        Some("CH2") => Focus::Channel(scope_core::channel::ChannelId::Ch2),
        Some("HOR") => Focus::Horizontal,
        Some("TRIG") => Focus::Trigger,
        Some("CURSOR") => Focus::Cursor,
        Some("FFT") => Focus::Fft,
        _ => return Err(format!("FOCUS reply {reply:?}: FOCUS CH1|CH2|HOR|TRIG|CURSOR|FFT")),
    })
}

/// `SET <name> <n>` operand of `--scope`: a menu setting the `SETUP?` reply does not carry (the
/// trigger Mode and the Time option of the Trigger menu: the unit answers the
/// Mode to `:TRIGger:TYPE?`, the Time option only by the cell text). Only the names a unit script
/// reads back another way are accepted.
fn set_of_operand(op: &str) -> Result<(ui::menu::Setting, u8), String> {
    let w: Vec<&str> = op.split_whitespace().collect();
    let setting = match w.get(1).copied() {
        Some("TriggerType") => ui::menu::Setting::TriggerType,
        Some("TriggerTime") => ui::menu::Setting::TriggerTime,
        other => {
            return Err(format!(
                "SET operand: unknown setting {other:?} (TriggerType, TriggerTime)"
            ));
        }
    };
    let v: u8 = w
        .get(2)
        .and_then(|v| v.parse().ok())
        .filter(|_| w.len() == 3)
        .ok_or_else(|| format!("SET operand: bad value in {op:?}"))?;
    Ok((setting, v))
}

/// `--scope` operands: the reply operands (text or `%` records) go to `scope_state`, `FOCUS` and
/// `SET` operands apart.
pub(crate) fn scope_run(a: &[String]) -> Result<(), String> {
    let (sets, rest): (Vec<&String>, Vec<&String>) =
        a[1..].iter().partition(|r| r.starts_with("SET "));
    let (focus, setup): (Vec<&String>, Vec<&String>) =
        rest.into_iter().partition(|r| r.starts_with("FOCUS "));
    let scope_err = |e: String| format!("SCOPE error {e}");
    let sets = sets
        .iter()
        .map(|r| set_of_operand(r))
        .collect::<Result<Vec<_>, String>>()
        .map_err(scope_err)?;
    let focus = focus.last().map(|f| focus_of_reply(f)).transpose().map_err(scope_err)?;
    let replies: Vec<&str> = setup.iter().map(|r| r.as_str()).collect();
    let state = scope_state(&replies).map_err(scope_err)?;
    scope_render(&a[0], state, focus, &sets)
}

/// A box of the picture (x0, x1, y0, y1) whose pixels the `.565` file masks.
type Rect = (i32, i32, i32, i32);

/// The held states the closed scope page does not draw by itself, replayed from the `SETUP3?`
/// detail: the menu with its confirm prompt and item-box note, and the panels over the page.
struct Replay {
    menu: ui::menu::Menu,
    panels: Panels,
}

/// The About / image panels and the note line of the replay: the fw's inputs of `ui::screen::draw`.
struct Panels {
    about: Option<AboutNote>,
    image: Option<ui::fpga_image::ImageNote>,
    note: ui::note::Note,
}

/// `--scope`: the scope page of the `SETUP?` state through `ui::screen::draw` (the fw's draw_screen
/// call; `ui::fixture::Fixture` holds the fw's power-up values for the rest). The `.565` file masks
/// the boxes of `mask_boxes`; prints `SCOPE keyed=<n> masked=<n> running=<bool>
/// held=<-|menu,list,seg,about,image,selfcal,note,confirm>` (held: the fw state this closed render
/// does not draw).
fn scope_render(
    prefix: &str,
    mut state: ScopeState,
    focus: Option<scope_core::focus::Focus>,
    sets: &[(ui::menu::Setting, u8)],
) -> Result<(), String> {
    // A `ui` flag of the `SETUP2?` reply that is up has its detail in the `SETUP3?` reply (the fw
    // prints it only then, every caller reads it only then): a reply with a flag up and no SETUP3
    // is no readout of the unit
    if !state.held.is_empty() && state.ui3.is_none() {
        return Err(format!(
            "SCOPE error the SETUP2? ui flags {} are up but the reply has no SETUP3 (the SETUP3? \
                reply of the held states)",
            state.held
        ));
    }
    // The `SET <name> <n>` operands = menu settings the SETUP? reply does not carry, read back by
    // the caller another way
    for (setting, v) in sets {
        state.user.set(*setting, *v);
    }
    let mut replay = replay_held(&mut state);
    let f = draw_scope(&state, &mut replay, focus);
    let png = format!("{prefix}.png");
    put_png(&f, Path::new(&png))?;
    let boxes = mask_boxes(&state, &replay.menu);
    let (keyed, masked) = write_masked_565(prefix, &f, &boxes)?;
    println!("SCOPE keyed={keyed} masked={masked} running={} held={}", state.running, state.held);
    Ok(())
}

/// The held states drawn from the `SETUP3?` detail through the ui crate's own draw code; a state
/// whose detail the SETUP3 reply itself lacks (its field is `-`) stays in `state.held`.
fn replay_held(state: &mut ScopeState) -> Replay {
    let Some(d) = &state.ui3 else {
        return Replay { menu: ui::menu::Menu::new(), panels: no_panels() };
    };
    let menu = replay_menu(d, &state.user, state.fft, &mut state.held);
    Replay { menu, panels: replay_panels(d, &mut state.held) }
}

/// No panel, no note.
fn no_panels() -> Panels {
    Panels { about: None, image: None, note: ui::note::Note::new() }
}

/// The menu of the `SETUP3?` detail: `Menu::from_path_code` replays the keys that open the path
/// (an open list stays in `held`: the highlighted entry is not in the reply), then the armed
/// confirm prompt ("Again?") and the item-box note of the last act.
fn replay_menu(
    d: &Ui3,
    user: &ui::menu::UserSettings,
    fft: Option<scope_core::fft::Fft>,
    held: &mut Held,
) -> ui::menu::Menu {
    let mut menu = ui::menu::Menu::new();
    let fft_opts = ui::screen::fft_items(fft);
    if held.menu || held.list {
        match ui::menu::Menu::from_path_code(d.path, user, fft_opts, held.list) {
            Some(m) if m.is_open() => {
                menu = m;
                // the open list is drawn with its highlight on entry 0: SETUP3 carries no highlight
                // (`Menu::path_code`), so a list stays in `held` (its detail is missing)
                held.menu = false;
            }
            _ => {}
        }
    }
    menu.set_inputs(menu.inputs().with_segments(d.seg).with_on_ms(d.on_ms));
    held.seg = false; // `draw` takes the readout from `Menu::segments`
    // The armed confirm prompt ("Again?") is the state the keys leave: the press of the armed
    // slot on the replayed path (an unarmable slot, e.g. a menu the path does not open, is
    // `confirm` in `held`); the item-box note is set after it (the press clears none, the fw sets
    // it later)
    if let Some(slot) = d.armed {
        let key = [ui::menu::Key::F1, ui::menu::Key::F2, ui::menu::Key::F3, ui::menu::Key::F4]
            .get(slot as usize)
            .copied();
        if let Some(k) = key.filter(|_| menu.is_open()) {
            menu.key(&mut user.clone(), fft_opts, k, 1000);
        }
        if menu.confirm_slot() != Some(slot) {
            held.confirm = true;
        }
    }
    // the item-box note of any act (the Hold box "Normal", the Save box results, the
    // Self-cal "Running") is `Menu::note_shown` of the fw
    let running = ui::selfcal_note::SelfCalNote::Running.tag();
    if d.item_note.as_ref().is_some_and(|(a, t)| *a == ui::menu::Act::SelfCal && t == running) {
        menu.set_selfcal_running();
    } else if let Some((act, text)) = &d.item_note {
        menu.set_note(*act, crate::leak(text));
    } else if held.selfcal {
        menu.set_selfcal_running();
    }
    held.selfcal = false;
    menu
}

/// The About panel, the FPGA image panel and the note line of the `SETUP3?` detail.
fn replay_panels(d: &Ui3, held: &mut Held) -> Panels {
    let mut p = no_panels();
    if held.about {
        if let Some((serial, fw, id, v3, ms)) = &d.about {
            p.about = Some((serial.clone(), fw.clone(), *id, *v3, *ms));
            held.about = false;
        }
    }
    if held.image {
        p.image = d.image;
        held.image = p.image.is_none();
    }
    if held.note {
        if let Some((error, text)) = &d.note {
            // the wire carries only "error" (fw console keys.rs NOTE? field): a hint reads as
            // info, the same white ink
            p.note = ui::note::Note::showing(
                text,
                if *error { ui::note::Tone::Error } else { ui::note::Tone::Info },
            );
            held.note = false;
        }
    }
    p
}

/// The picture of the scope page of `state` with the replayed held states and the read-back key
/// focus (set after the menu replay: the keys that open a path move the focus, the readout is the
/// unit's).
fn draw_scope(
    state: &ScopeState,
    replay: &mut Replay,
    focus: Option<scope_core::focus::Focus>,
) -> Box<Image> {
    use ui::screen::{Overlay, Page, draw};
    if let Some(f) = focus {
        replay.menu.set_focus(f);
    }
    let menu = &replay.menu;
    let about_view =
        replay.panels.about.as_ref().map(|(serial, fw, id, v3, ms)| ui::about::About {
            model: "HDS307S",
            tag: "HDS272SE_1",
            serial,
            firmware: fw,
            image_id: *id,
            v3: *v3,
            on_ms: *ms,
            display: scope_core::display_id::DisplayKind::Type1, // `SETUP3?` does not name the kind
        });
    let overlay = match (&about_view, replay.panels.image) {
        (Some(a), _) => Overlay::About(*a),
        (None, Some(n)) => Overlay::Image(n),
        _ => Overlay::None,
    };
    let mut fx =
        ui::fixture::Fixture { shown: state.setup, cursors: state.cursors, ..Default::default() };
    let fft = ui::screen::FftShown {
        cfg: state.fft,
        peak: state.fft_peak,
        lanes: state.fft_lanes,
        ..Default::default()
    };
    let probe = scope_core::channel::ChannelId::each(|c| state.user.probe(c));
    fx.fft.update(&state.setup, probe, &fft);
    let mut s = fx.screen(Page::Scope, menu, &state.user, overlay);
    s.note = &replay.panels.note;
    // as the fw's screen view (pass/screen.rs)
    s.cursor_focus = menu.focus(&state.user) == scope_core::focus::Focus::Cursor;
    s.running = state.running;
    s.decode.idle = state.idle;
    s.refs = state.refs;
    s.mask = state.mask.then(|| state.mask_counts.unwrap_or_default());
    // the counter as the fw hands it to the screen (pass/screen.rs: only the trigger source's
    // measurement, only while an acquisition runs)
    let (counter_ch, counter_hz) = state.counter;
    s.counter_freq =
        counter_hz.filter(|_| counter_ch == state.setup.trig_source.index() && state.running);
    render(|b| draw(b, &s, false))
}

/// The boxes of the picture holding values the reply does not carry or that change every frame:
/// the decode bus row right of the label panel (the held record's entries), the measure panel
/// (values) and Trend labels, the counter / Mask / segment readouts (top right).
fn mask_boxes(state: &ScopeState, menu: &ui::menu::Menu) -> Vec<Rect> {
    let user = &state.user;
    let key = ui::draw::KEY_AREA;
    let (left, right) = (ui::measure_view::panel_cols(user.show()), (150, key.x1));
    let mut boxes: Vec<Rect> = Vec::new();
    if user.decode().on {
        boxes.push((
            ui::decode_view::panel_end(user.decode(), state.idle) + 1,
            ui::cursor::COL_MAX,
            ui::decode_view::ROW_TOP,
            ui::decode_view::ROW_BOTTOM,
        ));
    }
    if user.show() != 0 {
        let (r0, r1) = ui::measure_view::rows_lines(
            ui::screen::meas_bottom(menu),
            ui::measure_view::STATS_LINES,
        );
        boxes.push((left.0, left.1, r0, r1));
    }
    if user.trend() {
        boxes.push((
            right.0,
            right.1,
            ui::measure_view::TREND_ROWS.0,
            ui::measure_view::TREND_ROWS.1,
        ));
    }
    // The counter frequency and the Mask readout "Mask failed/tested" (counter row) are drawn from
    // the reply (`cf`, `mres`) and masked only while an acquisition runs: the counter's mHz digits
    // re-measure and the Mask counts grow with every frame, so the SETUP2? read and the FRAME?
    // picture of a running unit differ in them; a stopped unit holds both (the fw then prints the
    // counter '-'), so they compare exactly.
    if state.running && (user.get(ui::menu::Setting::Counter) == 1 || state.mask) {
        boxes.push((right.0, right.1, ui::readouts::COUNTER_ROWS.0, ui::readouts::COUNTER_ROWS.1));
    }
    // The FFT label's peak text (`pk`) and the CH1+CH2 label's lane peaks (`ln1` `ln2`, whose
    // presence also names the title's channels) are drawn from the reply and compared: they follow
    // the last finished FFT run, not every frame.
    // the AC trigger marker (its row follows the channel mean, which changes every frame)
    if user.get(ui::menu::Setting::TriggerCoupling) == 1 {
        // the level marker: pointer + tab 311..=319
        let (c0, c1) = ui::rects::LEVEL_MARKER_COLS;
        boxes.push((c0, c1, ui::cursor::ROW_MIN, ui::cursor::ROW_MAX));
    }
    // The look's trigger-state box (the whole pill incl. its rim): Trig / Wait / Stop is live state
    // SETUP? does not read back (Wait rim 148 px)
    let pill = ui::main_screen::STATE_PILL;
    boxes.push((pill.x0, pill.x1, pill.y0, pill.y1));
    if user.seg_choice() != 0 {
        boxes.push((right.0, right.1, ui::readouts::SEG_ROWS.0, ui::readouts::SEG_ROWS.1));
    }
    boxes
}

/// Writes `<prefix>.565` with the boxes and the status text slot masked (see `write_565`); returns
/// the counts of keyed and masked pixels.
fn write_masked_565(prefix: &str, f: &Image, boxes: &[Rect]) -> Result<(u32, u32), String> {
    let in_slot = |x: usize, y: usize| {
        let (xi, yi) = (x as i32, y as i32);
        boxes.iter().any(|&(x0, x1, y0, y1)| (x0..=x1).contains(&xi) && (y0..=y1).contains(&yi))
            || TEXT_SLOTS
                .iter()
                .filter(|(n, _)| *n == "status")
                .any(|(_, a)| (a.x0..=a.x1).contains(&xi) && (a.y0..=a.y1).contains(&yi))
    };
    write_565(prefix, f, in_slot)
}

#[cfg(test)]
mod tests;
