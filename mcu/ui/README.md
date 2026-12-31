# ui

The user interface of the scope: the overlay band `Frame`, one module per screen, the pixel
format and the style rules below. Drawing only; no hardware access.

## Style sheet

One rule per line: rule - source item.

- Faces per role: S = FACE_S for tray, menu, notes, labels; M = FACE_M for the DMM function
  name and unit; XL = FACE_XL for the large DMM digits (`faces/README.md`) - `face::FACE_S` /
  `FACE_M` / `FACE_XL`, `fresh_look/dmm_page.rs`.
- Ink roles: primary text WHITE, secondary text (key hints, About labels, tray titles) grey -
  `look::TEXT_DIM` (= `carbon::GREY2`); selected fill WHITE with BLACK ink -
  `look::SELECT_FILL`, `look::SELECT_INK`.
- Number and unit touch, no space: "2.500Vpp", "50Ω" - `note::UNIT_GAP` (""), `note::OHM_TEXT`,
  `gen_page::LOAD_UNIT` (Ω U+03A9).
- Micro prefix is "μ" on screen, ASCII "u" only in off-screen text (files, console) -
  `text::PREFIX_READOUT` <- `main_chrome::CHROME_PREFIX[2]`, `text::PREFIX_LOWER`.
- Delta in cursor labels is "Δ" ("ΔT:", "1/ΔT:"), line labels "A:" / "B:" - `cursor::DELTA_T`,
  `cursor::INV_DELTA_T`, `cursor::LINE_LABELS`.
- Menu tab: ALL CAPS (the title is upper-cased when drawn) - `fresh_look/menu_bar.rs`
  (`to_ascii_uppercase`); menu titles themselves are Title case ("Switch", "Coupling").
- Values are Title case, including "Off": "On" / "Off" - `menu::defs::ON_OFF`; "Switch" means
  on / off only, never "alternate" - `menu::defs` channel menu.
- Status pill: one word, Title case: Auto / Trig / Ready / Scan / Stop - `MainView::mode`
  (`main_screen::Status` strings in `live`).
- Tray cell, two lines: title (S, grey) at `tray::TITLE_BASE`, value (S, white) at
  `tray::VALUE_BASE`.
- Tray cell, action: title only, one line centred in the value ink at `tray::TITLE_ONLY_BASE`.
- GEN tray cells: F2 "Swap to" over the alternate field, F3 "Previous", F4 "Next" (one-line
  actions) - `gen_page::TRAY_ALTERNATE_TITLE`, `TRAY_PREV_ROW`, `TRAY_NEXT_ROW`.
- Note box: one line at top centre in `note::BAND` (rows 20..=34) inside a 1-px LINE frame,
  FACE_S - `note::BAND`.
- Note tone Info: white, 3 s - done action (saved, recalled, Self-cal done) -
  `note::Tone::Info`, `note::INFO_MS`.
- Note tone Hint: white, 5 s - refused key, limit, empty slot, no ARB file, no signal -
  `note::Tone::Hint`, `note::ERROR_MS`.
- Note tone Error: red, 5 s - failures: not saved, write error, Full, Busy, "exists", No drive,
  battery low, Self-cal fail - `note::Tone::Error`, `note::ERROR_MS`.
- A long-run result (Self-cal) stays until the next key; any key clears the note and still does
  its job - `note::Span`.

## Decode bus row (`decode_view`)

One row of 14 pixel rows (`ROW_TOP..=ROW_BOTTOM` = 179..192) across the trace area: the protocol
label ("UART 9600 8N1", "I2C", "SPI Rise MSB", "CAN 125k", "LIN 9600") at the row's left end,
then per decoded entry one box with angled (chamfered) ends over its time span, in MAGENTA; the
entry as text inside (`decode::text::entry_text`: "41" / "A" / "65" per the Format item, "S" /
"P" / "50W" / "100" / "BRK" ... by kind) when the box is wide enough, else only the box; an
entry with any fault (parity, framing, NAK, stuff, CRC ...) is drawn red (box and text).

The row is not drawn while a menu is open: the open menu's tab (rows 184..=195) and its popups
cover rows of the bus row; the view hides the row (`decode_view::view`).

Label over the data: the held decode covers the whole window, so a box can start anywhere, the
left edge included. The label (and the idle reason after it) is drawn last on its own panel: the
band background over the full row height from the first plot column to one column right of the
text (`label_end`). A box under the panel is cut square at the panel's right edge (no chamfer
there: it did not start there, it continues behind the label), and its text is centred in the part
right of the panel. The boxes right of the label are not clipped: a clipped box would show a
chamfered start at the panel edge, a start time the data does not have.

Which decoded bytes and where: `Entry` start / end are sample indices of the shown window, 0 = its
first sample at the first plot column (scope-core `decode::job`: the decode read starts at the
window's first sample, the decoder counts from 0, `run_end` shifts by `take::Plan::decode_skip`
back to window samples); the caller passes the window's samples per plot column (x 256,
`decode::job::per_px_q8`), so the same draw serves any window of the record.

Brackets: while the scope runs, a window longer than a decode read is decoded in part
(`Decoded::part`, the samples `DecodeJob::entries` names). Two brackets of the row's height, one
pixel wide, in `look::DECODED_PART` stand at the first and the last column of that part; outside
them nothing was decoded. The same brackets, also of a stopped record, end the part at the last
entry when the list was full before the end of the window (`EntryList::is_cut`). The boxes and the
label panel are drawn over them. A row with a reason text has no brackets, nor has a window whose
entries are all listed.

## Event list (`event_list`)

Panel (`PANEL`, columns COL_MIN + 2 .. COL_MAX - 2, rows 24 .. 157): a title line "Event list"
with the selection and page on its right ("12/873 Page 2/110"), a column header "# Time Type
Data Error", then `ROWS` entry rows of one text cell each (`draw::CELL_H`). The rows shown are the
`ROWS`-row screen of the selection (`decode::table::Cursor::top`); `ROWS` divides
`decode::list::MAX_ENTRIES`, so a screen never straddles two job pages. The selected row is
inverted (light fill, dark text); an entry with a fault is drawn red. While the job re-decodes
for another page (`decode::job::DecodeJob::page` is None) the rows read "Decoding...", or
the bus row's reason when no page will come (`decode_view::idle_text`), as "No signal" for a flat
record or "Timebase too slow" when the job refused the rate (`Idle::Rate`: under the least rate of the
protocol).

Columns: "#" the entry number from 1, Time from the trigger (`text::eng`, ps base), Type
(`Kind::name`), Data (`decode::text::entry_text` in the menu's Format, cut to its column), Error
(`Fault::name`).
