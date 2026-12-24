//! The bar view (`MenuView`) and the drawing of the bar, the Type list and the confirm panels.
use super::*;

// The bar: tray B + the menu tab.
#[path = "../fresh_look/menu_bar.rs"]
pub(crate) mod bar;

/// First row the open menu owns (the menu tab above the status cells and the tray); the
/// screen's menu rows, the measure readout's bottom and the panels' clearance read it.
pub const BAR_TOP: i32 = bar::TOP;
/// Text budget of one bar item in pixels of the T2 S face inside a tray cell.
pub const ITEM_TEXT_PX: i32 = bar::ITEM_TEXT_PX;
/// The peek window (first shown entry, shown entries, column top row) for `n` entries with `current`
/// shown (the slot-fit test reads the product's rule).
#[cfg(test)]
pub(crate) use bar::peek_window;
/// The tab's page dot x and box end (the tab test reads the product's geometry).
#[cfg(test)]
pub(crate) use bar::{TAB_TEXT, TAB_X0, tab_box_x1, tab_dot_x};

/// One item box of the bar as drawn: what `draw` puts in the box, resolved from the item and the settings.
#[derive(Clone, Copy)]
enum SlotView {
    /// No box.
    Empty,
    /// Title on the upper line, the value highlighted on the lower one.
    Highlighted { title: &'static str, value: &'static str },
    /// Title on the upper line, a plain centred text on the lower one (">" of a submenu, an action's label).
    Plain { title: &'static str, value: &'static str },
    /// The title alone, centred between the two lines.
    TitleOnly { title: &'static str },
    /// A submenu or the Measure Type list: the title + the "open" mark (a chevron).
    Sub { title: &'static str },
    /// A radio box: the title, on the light-grey fill when selected.
    Radio { title: &'static str, selected: bool },
    /// The page label ("1/2") centred between the two lines.
    Page { label: &'static str },
    /// A Field with a computed value (the Segment item's "k/N").
    HighlightedText { title: &'static str, value: crate::text::Text24 },
    /// Title + the "turned on" time text.
    Clock { title: &'static str, value: crate::text::Text24 },
}

/// The armed key's confirm panel: the armed slot and the action it would run.
#[derive(Clone, Copy)]
struct PanelView {
    slot: u8,
    act: Act,
}

/// The Type list popup: the list's slot, the highlighted type and the checked-types mask.
#[derive(Clone, Copy)]
struct ListView {
    slot: u8,
    at: u8,
    measures: u16,
}

/// The peek list: the Choice / Field slot, its entries (the item's options; FileNumber: the file names)
/// and the shown one.
#[derive(Clone, Copy)]
pub(crate) struct PeekView {
    slot: u8,
    current: u8,
    entries: &'static [&'static str],
}

/// The open menu's name and page position (the fresh tab: name, channel colour, one dot per reachable page).
#[derive(Clone, Copy)]
pub(crate) struct TabView {
    name: &'static str,
    /// Some(c) = the CH1 / CH2 menu (the tab text in that channel's colour).
    ch: Option<u8>,
    /// Reachable pages and the 0-based position of the shown one among them (`page_pos`, as the "p/n" page label).
    pages: u8,
    at: u8,
}

/// What the menu bar shows: built by `view` from the menu, the settings and the FFT options, read by `draw`.
/// `slots` is `None` while the menu is closed (the main screen owns the rows then).
#[derive(Clone, Copy)]
pub struct MenuView {
    slots: Option<[SlotView; 4]>,
    tab: TabView,
    panel: Option<PanelView>,
    list: Option<ListView>,
    peek: Option<PeekView>,
}

/// The menu bar's view of the menu `m` with the settings `u` and the FFT menu options `fft`.
pub fn view(m: &Menu, u: &UserSettings, fft: fpgamap::fft::MenuOptions) -> MenuView {
    let Some((def, page)) = m.current() else {
        return MenuView {
            slots: None,
            tab: TabView { name: "", ch: None, pages: 0, at: 0 },
            panel: None,
            list: None,
            peek: None,
        };
    };
    let ch = if core::ptr::eq(def, &raw const CH1) {
        Some(0)
    } else if core::ptr::eq(def, &raw const CH2) {
        Some(1)
    } else {
        None
    };
    let (pages, at) = page_pos(def, page, u);
    let tab = TabView { name: def.name, ch, pages, at };
    let items = shown_page_for(def, page, u);
    let mut slots = [SlotView::Empty; 4];
    let mut peek = None;
    for (slot, &item) in items.iter().enumerate() {
        let armed = m.armed() == Some(slot as u8);
        slots[slot] = match item {
            Item::Empty => SlotView::Empty,
            Item::Choice { title, setting, options } => {
                let v = u.get(setting) as usize;
                let entries: &'static [&'static str] = if setting == Setting::FileNumber {
                    // The number shows the file name, WAVE<n> / IMAGE<n> by Type.
                    // The GEN Save overlay saves images only
                    let kind = if core::ptr::eq(def, &raw const SAVE_GEN) {
                        1
                    } else {
                        u.get(Setting::FileKind) as usize
                    };
                    &FILE_NAMES[kind.min(2)]
                } else {
                    options
                };
                let v = v.min(entries.len() - 1);
                if matches!(m.armed, Some(Armed::Peek(s, _)) if usize::from(s) == slot) {
                    peek = Some(PeekView { slot: slot as u8, current: v as u8, entries });
                }
                SlotView::Highlighted { title, value: entries[v] }
            }
            Item::Field { title, item: Field::Segment, .. } => {
                let seg = m.segments();
                if seg.held && seg.finished > 1 {
                    SlotView::HighlightedText {
                        title,
                        value: crate::measure_view::seg_of(seg.k, seg.finished),
                    }
                } else {
                    SlotView::Highlighted { title, value: "-" }
                }
            }
            Item::Field { title, item, options } => {
                let v = match item {
                    Field::Fft(i) => i.get(fft),
                    Field::Decode(i) => i.get(u.decode()),
                    Field::Show => u.show(),
                    Field::Math => u.math(),
                    Field::MathCutoff => u.math_cutoff(),
                    Field::Invert(c) => u.invert(c as usize),
                    Field::Hold => u.hold(),
                    Field::OnFail => u8::from(u.on_fail_stop()),
                    Field::Segments => m.seg_option(u),
                    Field::Segment => 0, // drawn by the arm above
                    Field::Trend => u8::from(u.trend()),
                    Field::Bode(i) => u.bode(i as usize),
                    Field::DecodeList => u8::from(u.decode_list()),
                };
                // The peek list of a Field (Menu::field_peek arms it only with two or more options): its
                // options, the shown one current (a note replaces the slot's value text only, not the list)
                if options.len() >= 2
                    && matches!(m.armed, Some(Armed::Peek(s, _)) if usize::from(s) == slot)
                {
                    peek = Some(PeekView {
                        slot: slot as u8,
                        current: (v as usize).min(options.len() - 1) as u8,
                        entries: options,
                    });
                }
                let lane1 = matches!(
                    item,
                    Field::Math | Field::Trend | Field::Fft(fpgamap::fft::MenuItem::OnOff)
                );
                let hold_note = m.note(Act::Hold).filter(|_| matches!(item, Field::Hold));
                let value = m
                    .note(Act::Lane1)
                    .filter(|_| lane1)
                    .or(hold_note)
                    .unwrap_or(options[(v as usize).min(options.len() - 1)]);
                SlotView::Highlighted { title, value }
            }
            Item::Checklist { title, .. } => match m.note(Act::MeasureTypes) {
                Some(note) => SlotView::Highlighted { title, value: note },
                None => SlotView::Sub { title },
            },
            Item::Radio { title, setting, value } => {
                SlotView::Radio { title, selected: u.get(setting) == value }
            }
            Item::Action { title, label, act, .. } => {
                // Upgrade box precedence: the confirm prompt, then a note (arm result), then the flag state; Idle
                // shows nothing (the plain centred title).
                let state = match (act, m.upgrade) {
                    (Act::Upgrade, UpgradeState::Armed) => Some("Armed"),
                    (Act::Upgrade, UpgradeState::Error) => Some("ERR"),
                    _ => None,
                };
                let value = if armed { Some("Again?") } else { m.note(act).or(state) };
                match value {
                    Some(value) => SlotView::Highlighted { title, value },
                    None if label.is_empty() => SlotView::TitleOnly { title },
                    None => SlotView::Plain { title, value: label },
                }
            }
            Item::Sub { title, .. } => SlotView::Sub { title },
            Item::Next => SlotView::Page { label: page_label(def, page, u) },
            Item::Info { title, info: Info::TurnedOn } => {
                let mut t = crate::text::Text24::new();
                let _ = crate::about::turned_on(&mut t, m.on_ms);
                SlotView::Clock { title, value: t }
            }
        };
    }
    let panel = m.armed().and_then(|slot| match items[slot as usize] {
        Item::Action { act, .. } => Some(PanelView { slot, act }),
        _ => None,
    });
    let list = if m.list_open {
        items.iter().position(|i| matches!(i, Item::Checklist { .. })).map(|slot| ListView {
            slot: slot as u8,
            at: (u.get(Setting::MeasureType) as usize).min(MEASURE_LIST.len() - 1) as u8,
            measures: u.measures(),
        })
    } else {
        None
    };
    MenuView { slots: Some(slots), tab, panel, list, peek }
}

impl MenuView {
    /// Host tests: the peek list shown (slot, current entry, entries).
    #[cfg(test)]
    pub(crate) fn peek_shown(&self) -> Option<(u8, u8, &'static [&'static str])> {
        self.peek.map(|p| (p.slot, p.current, p.entries))
    }
}

/// Draw the open menu (nothing when closed: the main screen owns these rows then): the look's bar
/// (`bar::draw`), the armed key's confirm panel, the look's Type list (`bar::list`) and peek list.
pub fn draw(f: &mut Frame, v: &MenuView) {
    let Some(slots) = &v.slots else { return };
    bar::draw(f, slots, &v.tab);
    if let Some(p) = &v.panel {
        panel_draw(f, p);
    }
    if let Some(l) = &v.list {
        bar::list(f, l);
    }
    if let Some(p) = &v.peek {
        bar::peek(f, p);
    }
}

/// The confirm / info panel in the trace area centre: cols 40..279, rows 80..140.
pub const PANEL_AREA: Area = Area { x0: 40, x1: 279, y0: 80, y1: 140 };
/// Text baselines inside the panel (FONT_6X12 / FACE_S cells, `draw::text`): title, up to three lines, the key line.
const PANEL_TITLE_Y: i32 = 90;
pub(crate) const PANEL_LINE_Y: [i32; 3] = [102, 113, 124];
pub(crate) const PANEL_KEY_Y: i32 = 135;
pub(crate) const PANEL_TEXT_X: i32 = PANEL_AREA.x0 + 8;

/// PANEL fill, white frame, the title (shared with the About panel).
// Cold (a prompt is up / the page is open): own section, kept out of the fast-flash hot patterns (fw memory.x T4).
#[inline(never)]
pub(crate) fn panel_frame(f: &mut Frame, title: &str) {
    let p = PANEL_AREA;
    rect(f, p, palette::PANEL);
    crate::draw::outline(f, p, Code::WHITE);
    text(f, title, PANEL_TEXT_X, PANEL_TITLE_Y, palette::GREEN);
}

/// A string literal whose bytes live in the slow flash region (the plain literals go to the hot `.rodata_fast`, fw
/// memory.x: they would eat the fast-flash margin; the panel texts are only read while a prompt is up).
macro_rules! slow_str {
    ($s:literal) => {{
        static B: [u8; $s.len()] = {
            let mut a = [0u8; $s.len()];
            let mut i = 0;
            while i < a.len() {
                a[i] = $s.as_bytes()[i];
                i += 1;
            }
            a
        };
        match core::str::from_utf8(&B) {
            Ok(s) => s,
            Err(_) => "",
        }
    }};
}
pub(crate) use slow_str;

/// The armed key of the open page asks: title, consequence lines and "Fn: confirm   Return: cancel".
// Cold (a prompt is up): own section, kept out of the fast-flash hot patterns (fw memory.x T4).
#[inline(never)]
fn panel_draw(f: &mut Frame, p: &PanelView) {
    let (slot, act) = (p.slot, p.act);
    let text_of = panel_text(act);
    let mut parts = text_of.split('\n');
    panel_frame(f, parts.next().unwrap_or(""));
    for (line, y) in parts.zip(PANEL_LINE_Y) {
        text(f, line, PANEL_TEXT_X, y, Code::WHITE);
    }
    // "F<n>: confirm   Return: cancel", the armed key named
    let key = [b'F', b'1' + (slot & 3)];
    let key = core::str::from_utf8(&key).unwrap_or("");
    text(f, key, PANEL_TEXT_X, PANEL_KEY_Y, crate::look::TEXT_DIM);
    text(
        f,
        slow_str!(": confirm   Return: cancel"),
        PANEL_TEXT_X + crate::draw::text_width(key),
        PANEL_KEY_Y,
        crate::look::TEXT_DIM,
    );
}

/// The text of the confirm panel of `act`: the title and up to three lines, '\n' between (one slow-flash literal and one
/// UTF-8 check per panel). "" = the act has no panel.
#[inline(always)]
pub(crate) fn panel_text(act: Act) -> &'static str {
    match act {
        Act::DefaultSetting => {
            slow_str!("Default setting\nAll settings to power-up values.\nS1-S8 are kept.")
        }
        Act::FactorySetting => {
            slow_str!("Factory setting\nAll settings to power-up values.\nS1-S8 are erased.")
        }
        Act::SelfCal => slow_str!(
            "Self-cal\nDisconnect all probes and wires from\nCH1 and CH2. The generator output\nswitches off."
        ),
        Act::Upgrade => {
            slow_str!("Upgrade\nUpdates from REOWON.UPP on the drive\nat the next restart.")
        }
        Act::Restore => slow_str!(
            "Restore TABLE.BIN\nWrites the original firmware's settings\nfile with this scope's calibration.\nThis firmware does not use the file."
        ),
        Act::Unsafe => slow_str!(
            "Unsafe drive\nRestarts as a USB drive for check disk\nor format on a PC. TABLE.BIN is not\nprotected there. Power key: off."
        ),
        _ => "",
    }
}

/// The Self-cal run panel ("Self-cal running - any key cancels"): up while the item box holds the
/// "Running" note (the fw sets it at the run's start; its end and cancel paths clear it, `selfcal_note`).
// Cold (a Self-cal runs): own section, kept out of the fast-flash hot patterns (fw memory.x T4).
#[inline(never)]
pub fn selfcal_panel(f: &mut Frame, running: bool) {
    if !running {
        return;
    }
    panel_frame(f, slow_str!("Self-cal"));
    text(
        f,
        slow_str!("Self-cal running - any key cancels"),
        PANEL_TEXT_X,
        PANEL_LINE_Y[0],
        Code::WHITE,
    );
    text(
        f,
        slow_str!("Keep CH1 and CH2 disconnected."),
        PANEL_TEXT_X,
        PANEL_LINE_Y[1],
        Code::WHITE,
    );
    text(f, slow_str!("Any key: cancel"), PANEL_TEXT_X, PANEL_KEY_Y, crate::look::TEXT_DIM);
}

/// The Self-cal run panel is up (the item box holds the "Running" note).
pub fn selfcal_running(m: &Menu) -> bool {
    m.note(Act::SelfCal) == Some("Running")
}

/// `SCREEN` entry: the main-screen reference with the CH1 menu open.
pub fn reference(f: &mut Frame) {
    crate::main_screen::reference(f);
    let mut m = Menu::new();
    let mut u = UserSettings::new();
    m.key(&mut u, 0, Key::Ch1, 0);
    draw(f, &view(&m, &u, 0));
}

/// The confirm panel and the measure checklist in FACE_S (fresh look): ink inside their boxes, the key
/// line's ": confirm" right after the key name (no 6-px column assumption).
#[cfg(test)]
mod fresh_panel_tests {
    extern crate std;
    use super::*;

    fn ink_cols(img: &crate::Image, c: Code, a: Area) -> std::vec::Vec<i32> {
        (a.x0..=a.x1)
            .filter(|&x| (a.y0..=a.y1).any(|y| img.get(x as usize, y as usize) == c))
            .collect()
    }

    #[test]
    fn confirm_panel_text_inside_and_key_line_joined() {
        let img = crate::tests::image(|f| {
            panel_draw(f, &PanelView { slot: 0, act: Act::DefaultSetting });
        });
        let p = PANEL_AREA;
        let inner = Area { x0: p.x0 + 1, x1: p.x1 - 1, y0: p.y0 + 1, y1: p.y1 - 1 };
        // the dim hint text and the selection fill are look roles, never the SURFACE_HI palette index (1.3:1 on the panel)
        assert_ne!(
            crate::look::TEXT_DIM,
            palette::PANEL,
            "hint text must differ from the panel fill"
        );
        assert_ne!(
            crate::look::SELECT_FILL,
            palette::PANEL,
            "selection fill must differ from the panel fill"
        );
        assert_ne!(
            crate::look::SELECT_INK,
            crate::look::SELECT_FILL,
            "selection ink must differ from its fill"
        );
        assert_ne!(
            crate::look::TEXT_DIM,
            crate::carbon::SURFACE_HI,
            "fresh hint text is not the SURFACE_HI index"
        );
        for c in [palette::GREEN, crate::look::TEXT_DIM] {
            let whole = ink_cols(
                &img,
                c,
                Area { x0: 0, x1: crate::WIDTH as i32 - 1, y0: 0, y1: crate::HEIGHT as i32 - 1 },
            );
            assert!(
                !whole.is_empty() && whole.iter().all(|&x| x > inner.x0 && x < inner.x1),
                "{c:?} inside the panel"
            );
        }
        // key line: "F1" then ": confirm   Return: cancel" with no gap wider than a word space up to "confirm"
        let key = ink_cols(
            &img,
            crate::look::TEXT_DIM,
            Area {
                x0: PANEL_TEXT_X,
                x1: PANEL_TEXT_X + 40,
                y0: PANEL_KEY_Y - 8,
                y1: PANEL_KEY_Y + 2,
            },
        );
        let widest_gap = key.windows(2).map(|w| w[1] - w[0]).max().unwrap();
        assert!(key[0] <= PANEL_TEXT_X + 1 && widest_gap <= 6, "key line columns {key:?}");
    }

    #[test]
    fn measure_checklist_names_inside_their_rows() {
        let l = ListView { slot: 1, at: 2, measures: 0b101 };
        let img = crate::tests::image(|f| bar::list(f, &l));
        let (x0, x1) = box_cols(1);
        // entry 0's first row (the peek column, rows 26..183) and the ink of the entries off the highlight
        let (row0, ink_off) = (28, crate::carbon::GREY2);
        for (k, _) in MEASURE_LIST.iter().enumerate().take(13) {
            let y0 = row0 + 12 * k as i32;
            let ink = if k == 2 { crate::look::SELECT_INK } else { ink_off };
            let cols = ink_cols(&img, ink, Area { x0: x0 + 16, x1, y0, y1: y0 + 11 });
            assert!(!cols.is_empty() && *cols.last().unwrap() <= x1, "entry {k}: {cols:?}");
        }
    }
}
