//! `--scope`: the scope screen from `SETUP?` replies, raw records and `SET` operands.
use crate::render;
use crate::scope_reply::{AboutNote, ScopeState, Ui3, scope_state};
use crate::screens::write_png;
use fpgamap::focus::Focus;
use std::{fs, path::Path};
use ui::main_screen::TEXT_SLOTS;
use ui::{HEIGHT, Image, WIDTH, code_rgb565};

/// The console `FOCUS?` reply (console reply/keys.rs focus; names of fw pass/keys.rs focus_query).
pub(crate) fn focus_of_reply(reply: &str) -> Result<Focus, String> {
    Ok(match reply.trim_end().strip_prefix("FOCUS ") {
        Some("CH1") => Focus::Channel(0),
        Some("CH2") => Focus::Channel(1),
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
pub(crate) fn scope_run(a: &[String]) -> i32 {
    let (sets, rest): (Vec<&String>, Vec<&String>) =
        a[1..].iter().partition(|r| r.starts_with("SET "));
    let (focus, setup): (Vec<&String>, Vec<&String>) =
        rest.into_iter().partition(|r| r.starts_with("FOCUS "));
    let sets = match sets.iter().map(|r| set_of_operand(r)).collect::<Result<Vec<_>, String>>() {
        Ok(v) => v,
        Err(e) => {
            println!("SCOPE error {e}");
            return 1;
        }
    };
    let focus = match focus.last().map(|f| focus_of_reply(f)) {
        Some(Err(e)) => {
            println!("SCOPE error {e}");
            return 1;
        }
        Some(Ok(f)) => Some(f),
        None => None,
    };
    let replies: Vec<&str> = setup.iter().map(|r| r.as_str()).collect();
    let state = match scope_state(&replies) {
        Ok(v) => v,
        Err(e) => {
            println!("SCOPE error {e}");
            return 1;
        }
    };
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
/// call; `ui::fixture::Fixture` holds the fw's power-up values for the rest). Mask file as
/// documented at the option; prints `SCOPE keyed=<n> masked=<n> running=<bool>
/// held=<-|menu,list,seg,about,image,selfcal,note,confirm>` (held: the fw state this closed render
/// does not draw).
fn scope_render(
    prefix: &str,
    mut state: ScopeState,
    focus: Option<fpgamap::focus::Focus>,
    sets: &[(ui::menu::Setting, u8)],
) -> i32 {
    // A `ui` flag of the `SETUP2?` reply that is up has its detail in the `SETUP3?` reply (the fw
    // prints it only then, every caller reads it only then): a reply with a flag up and no SETUP3
    // is no readout of the unit
    if !state.held.is_empty() && state.ui3.is_none() {
        println!(
            "SCOPE error the SETUP2? ui flags {} are up but the reply has no SETUP3 (the SETUP3? \
                reply of the held states)",
            state.held.join(",")
        );
        return 1;
    }
    // The `SET <name> <n>` operands = menu settings the SETUP? reply does not carry, read back by
    // the caller another way
    for (setting, v) in sets {
        state.user.set(*setting, *v);
    }
    let mut replay = replay_held(&mut state);
    let f = draw_scope(&state, &mut replay, focus);
    write_png(&f, Path::new(&format!("{prefix}.png")), 1).unwrap();
    let boxes = mask_boxes(&state, &replay.menu);
    let (keyed, masked) = write_masked_565(prefix, &f, &boxes);
    // The Segments readout is masked while the Segments choice is set (SEG_ROWS), else it is a held
    // state of its own
    if state.user.seg_choice() != 0 {
        state.held.retain(|h| *h != "seg");
    }
    let held = if state.held.is_empty() { "-".to_string() } else { state.held.join(",") };
    println!("SCOPE keyed={keyed} masked={masked} running={} held={held}", state.running);
    0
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

/// The menu of the `SETUP3?` detail: `Menu::from_path_code` replays the keys that open the path,
/// then the armed confirm prompt ("Again?") and the item-box note of the last act.
fn replay_menu(
    d: &Ui3,
    user: &ui::menu::UserSettings,
    fft: Option<fpgamap::fft::Fft>,
    held: &mut Vec<&'static str>,
) -> ui::menu::Menu {
    let mut menu = ui::menu::Menu::new();
    let fft_opts = ui::screen::fft_items(fft);
    if held.contains(&"menu") || held.contains(&"list") {
        match ui::menu::Menu::from_path_code(d.path, user, fft_opts, held.contains(&"list")) {
            Some(m) if m.is_open() => {
                menu = m;
                held.retain(|h| *h != "menu" && *h != "list");
            }
            _ => {}
        }
    }
    menu.set_inputs(menu.inputs().with_segments(d.seg).with_on_ms(d.on_ms).with_upgrade(d.upgrade));
    held.retain(|h| *h != "seg"); // `draw` takes the readout from `Menu::segments`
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
        if menu.armed() != Some(slot) {
            held.push("confirm");
        }
    }
    // the item-box note of any act (the Upgrade box "ERR", the Hold box "Normal", the Save box
    // results, the Self-cal "Running") is `Menu::note_shown` of the fw;
    // `Box::leak`: the menu holds `&'static str` (a host tool run, a few bytes)
    let running = ui::selfcal_note::SelfCalNote::Running.tag();
    if d.item_note.as_ref().is_some_and(|(a, t)| *a == ui::menu::Act::SelfCal && t == running) {
        menu.set_selfcal_running();
        held.retain(|h| *h != "selfcal");
    } else if let Some((act, text)) = &d.item_note {
        menu.set_note(*act, Box::leak(text.clone().into_boxed_str()));
        held.retain(|h| *h != "selfcal");
    } else if held.contains(&"selfcal") {
        menu.set_selfcal_running();
        held.retain(|h| *h != "selfcal");
    }
    menu
}

/// The About panel, the FPGA image panel and the note line of the `SETUP3?` detail.
fn replay_panels(d: &Ui3, held: &mut Vec<&'static str>) -> Panels {
    let mut p = no_panels();
    if held.contains(&"about") {
        if let Some((serial, fw, id, v3, ms)) = &d.about {
            p.about = Some((serial.clone(), fw.clone(), *id, *v3, *ms));
            held.retain(|h| *h != "about");
        }
    }
    if held.contains(&"image") {
        p.image = d.image;
        held.retain(|h| p.image.is_none() || *h != "image");
    }
    if held.contains(&"note") {
        if let Some((error, text)) = &d.note {
            // the wire carries only "error" (fw console keys.rs NOTE? field): a hint reads as
            // info, the same white ink
            p.note = ui::note::Note::showing(
                text,
                if *error { ui::note::Tone::Error } else { ui::note::Tone::Info },
            );
            held.retain(|h| *h != "note");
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
    focus: Option<fpgamap::focus::Focus>,
) -> Box<Image> {
    use ui::screen::{Overlay, Page, draw};
    if let Some(f) = focus {
        replay.menu.set_focus(f);
    }
    let menu = &replay.menu;
    let about_view =
        replay.panels.about.as_ref().map(|(serial, fw, id, v3, ms)| ui::about::About {
            model: "HDS307S",
            serial,
            firmware: fw,
            image_id: *id,
            v3: *v3,
            on_ms: *ms,
        });
    let overlay = match (&about_view, replay.panels.image) {
        (Some(a), _) => Overlay::About(*a),
        (None, Some(n)) => Overlay::Image(n),
        _ => Overlay::None,
    };
    let fx =
        ui::fixture::Fixture { shown: state.setup, cursors: state.cursors, ..Default::default() };
    let mut s = fx.screen(Page::Scope, menu, &state.user, overlay);
    s.note = &replay.panels.note;
    // as the fw's screen view (pass/screen.rs)
    s.cursor_focus = menu.focus(&state.user) == fpgamap::focus::Focus::Cursor;
    s.running = state.running;
    s.decode.idle = state.idle;
    s.fft_cfg = state.fft;
    s.refs = state.refs;
    s.mask = state.mask.then(|| state.mask_counts.unwrap_or((0, 0)));
    s.fft_peak = state.fft_peak;
    s.fft_lanes = state.fft_lanes;
    // the counter as the fw hands it to the screen (pass/screen.rs: only the trigger source's
    // measurement, only while an acquisition runs)
    let (counter_ch, counter_hz) = state.counter;
    s.counter_freq =
        counter_hz.filter(|_| counter_ch == state.setup.trig_source as usize & 1 && state.running);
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
    if fpgamap::decode_menu::is_on(user.decode()) {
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
        boxes.push((
            right.0,
            right.1,
            ui::measure_view::COUNTER_ROWS.0,
            ui::measure_view::COUNTER_ROWS.1,
        ));
    }
    // The FFT label's peak text (`pk`) and the CH1+CH2 label's lane peaks (`ln1` `ln2`, whose
    // presence also names the title's channels) are drawn from the reply and compared: they follow
    // the last finished FFT run, not every frame.
    // the AC trigger marker (its row follows the channel mean, which changes every frame)
    if user.get(ui::menu::Setting::TriggerCoupling) == 1 {
        // the level marker: pointer + tab 311..=319
        let (c0, c1) = ui::main_screen::LEVEL_MARKER_COLS;
        boxes.push((c0, c1, ui::cursor::ROW_MIN, ui::cursor::ROW_MAX));
    }
    // The look's trigger-state box (the whole pill incl. its rim): Trig / Wait / Stop is live state
    // SETUP? does not read back (Wait rim 148 px)
    boxes.push(ui::main_screen::STATE_PILL);
    if user.seg_choice() != 0 {
        boxes.push((right.0, right.1, ui::measure_view::SEG_ROWS.0, ui::measure_view::SEG_ROWS.1));
    }
    boxes
}

/// Writes `<prefix>.565` (little-endian RGB565 words, the colour key and every pixel in a masked
/// box or the status text slot as 0); returns the counts of keyed and masked pixels.
fn write_masked_565(prefix: &str, f: &Image, boxes: &[Rect]) -> (u32, u32) {
    let in_slot = |x: usize, y: usize| {
        let (xi, yi) = (x as i32, y as i32);
        boxes.iter().any(|&(x0, x1, y0, y1)| (x0..=x1).contains(&xi) && (y0..=y1).contains(&yi))
            || TEXT_SLOTS
                .iter()
                .filter(|(n, _)| *n == "status")
                .any(|(_, a)| (a.x0..=a.x1).contains(&xi) && (a.y0..=a.y1).contains(&yi))
    };
    let mut raw = Vec::with_capacity(WIDTH * HEIGHT * 2);
    let (mut keyed, mut masked) = (0, 0);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let w = match code_rgb565(f.get(x, y)) {
                None => {
                    keyed += 1;
                    0
                }
                Some(_) if in_slot(x, y) => {
                    masked += 1;
                    0
                }
                Some(w) => w,
            };
            raw.extend_from_slice(&w.to_le_bytes());
        }
    }
    fs::write(format!("{prefix}.565"), raw).unwrap();
    (keyed, masked)
}

#[cfg(test)]
mod tests;
