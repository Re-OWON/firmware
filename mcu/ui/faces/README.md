# Fresh-look faces

The source of `mcu/ui/src/face_tables.rs`: edit a glyph in `H1_S.txt` / `H1_M.txt` / `H1_XL.txt` here, then regenerate. The generator first converts the three `.txt` files to `H1_S.bdf` / `H1_M.bdf` / `H1_XL.bdf`, then writes the tables. The generator is `fontgen.py` in this directory (`python3 -I mcu/ui/faces/fontgen.py --device mcu/ui/faces --out mcu/ui/src/face_tables.rs`; it calls `glyphtxt2bdf.py`).

Two runs are byte-identical for the BDFs and `face_tables.rs`. The ui test `tables_equal_the_bdf_sources` checks the statics against the BDFs;
`face_clean` asserts zero touching over all 100 x 100 ordered pairs of the charset for S and M, and zero touching with at least 4 empty columns on every shared row over all ordered pairs of the 14 inked XL glyphs.

| Static | File | Face | Source | Version | Licence |
|---|---|---|---|---|---|
| FACE_S | H1_S.txt -> H1_S.bdf | H1 S: own drawing, cap 8, x-height 6, desc 2, stem 1, digit advance 6, 100 glyphs | hand-drawn `.txt`; drawn from stock metric numbers only; 35/99 S and 4/99 M glyph shapes coincide with helvR08/helvB14 (forced shapes at this grid); no stock pixel comparison recorded | H1 | own work (project licence) |
| FACE_M | H1_M.txt -> H1_M.bdf | H1 M: own drawing, cap 10, x-height 8, desc 3, stem 2, digit advance 8, 100 glyphs | hand-drawn `.txt`; same provenance line as FACE_S | H1 | own work (project licence) |
| FACE_XL | H1_XL.txt -> H1_XL.bdf | H1 XL: own drawing, cap 46, stem 7, digit ink 28, digit advance 34, 1 bpp, digits + `. -`, space, O, L (15 glyphs) | hand-drawn `.txt`; no Noto or stock pixel comparison recorded. The former XL face was Noto Sans Condensed Bold 64 px (OFL); it is not in this tree | H1 | own work (project licence) |

The former S / M faces were Adobe Helvetica `helvR08.bdf` 100 dpi / `helvB14.bdf` 75 dpi (X.Org `font-adobe-*dpi` 1.0.4, Markus Kuhn
ISO10646-1 extension, `Ω` / `Δ` hand-drawn in them, Adobe / DEC permission notice). They are not in this tree. The H1 faces replaced them; the
research below names them "C1".

## Fresh look style sheet (the code version, one rule per line: rule - source item)

- Faces per role: S = FACE_S for tray, menu, notes, labels; M = FACE_M for the DMM function name and unit; XL = FACE_XL for the large DMM digits (rows of the table above) - `face::T2` (`.s` / `.m` / `.xl`), `fresh_look/dmm_page.rs`.
- Ink roles: primary text WHITE, secondary text (key hints, About labels, tray titles) grey - `look::TEXT_DIM` (= `carbon::GREY2`); selected fill WHITE with BLACK ink - `look::SELECT_FILL`, `look::SELECT_INK`.
- Number and unit touch, no space: "2.500Vpp", "50Ω" (stock look keeps "2.500 Vpp", "50 Ohm") - `note::UNIT_GAP` (fresh ""), `note::OHM_TEXT`, `gen_page::LOAD_UNIT` (Ω U+03A9).
- Micro prefix is "μ" on screen, ASCII "u" only in off-screen text (files, console) - `text::PREFIX_READOUT` <- `main_chrome::CHROME_PREFIX[2]`, `text::PREFIX_LOWER`.
- Delta in cursor labels is "Δ" ("ΔT:", "1/ΔT:"), line labels "A:" / "B:" - `cursor::DELTA_T`, `cursor::INV_DELTA_T`, `cursor::LINE_LABELS`.
- Menu tab: ALL CAPS (the title is upper-cased when drawn) - `fresh_look/menu_bar.rs` (`to_ascii_uppercase`); menu titles themselves are Title case ("Switch", "Coupling").
- Values are Title case, including "Off": "On" / "Off" - `menu::defs::ON_OFF`; "Switch" means on / off only, never "alternate" - `menu::defs` channel menu.
- Status pill: one word, Title case: Auto / Trig / Ready / Scan / Stop - `MainView::mode` (`main_screen::Status` strings in `live`).
- Tray cell, two lines: title (S, grey) at `tray::TITLE_BASE`, value (S, white) at `tray::VALUE_BASE`.
- Tray cell, action: title only, one line centred in the value ink at `tray::TITLE_ONLY_BASE`.
- GEN tray cells: F2 "Swap to" over the alternate field, F3 "Previous", F4 "Next" (one-line actions) - `gen_page::TRAY_ALTERNATE_TITLE`, `TRAY_PREV_ROW`, `TRAY_NEXT_ROW`.
- Note box: one line at top centre in `note::BAND` (rows 20..=34) inside a 1-px LINE frame, FACE_S - `note::BAND`.
- Note tone Info: white, 3 s - done action (saved, recalled, Self-cal done, upgrade armed) - `note::Tone::Info`, `note::INFO_MS`.
- Note tone Hint: white, 5 s - refused key, limit, empty slot, no ARB file, no signal - `note::Tone::Hint`, `note::ERROR_MS`.
- Note tone Error: red, 5 s - failures: not saved, write error, Full, Busy, "exists", No drive, battery low, Self-cal fail - `note::Tone::Error`, `note::ERROR_MS`.
- A long-run result (Self-cal) stays until the next key; any key clears the note and still does its job - `note::Span`.

## Font research

Tool (retired: `uirender --face-sheet` is gone): TTF/OTF -> mono BDF by a FreeType program (native + auto hinter, lowest-defect variant kept). The rank list below comes from the face sheets it made. The tool and the downloaded font files are not part of this tree; the download list below is kept as a record.
Rules: S cap 7..8 px, M cap 10..11 px, proportional, Ω μ Δ only from the same face; class b only at pixel-grid sizes.
No family has a bold M inside the size rule except where listed; Ark Pixel, Pixel Operator, PixelMplus, Pixelify borrow C1 M.

Ranked (touching = touching pairs on screen + specimen strings; digadv = digit advance; wider = specimen strings wider than C1, of 11):

| # | S + M | class | licence | S touching / digadv / wider | M touching / digadv / wider | bytes S+M |
|---|---|---|---|---|---|---|
| 1 | Ark Pixel 10 px prop + C1 helvB14 (borrowed) | a | OFL-1.1 | 0 / 5 / 0 | 7 / 8 / 0 | 2844 |
| 2 | C1 product helvR08 + helvB14 (current) | builtin | Adobe/DEC | 0 / 6 / - | 7 / 8 / - | 2884 |
| 3 | Lucida Sans luRS10 + luBS14 (75 dpi) | a | B&H/Sun X11 notice (no 'Lucida' name if modified) | 3 / 6 / 2 | 1 / 10 / 9 | 2728 (no Ω Δ) |
| 4 | Open Sans 10 native + Semibold 14 auto | c | Apache-2.0 | 11 / 6 / 2 | 1 / 8 / 2 | 2789 |
| 5 | Galmuri7 + Galmuri11-Bold | a | OFL-1.1 | 0 / mixed / 0 | 0 / mixed / 0 | 2706 (S no Ω, M no Δ) |
| 6 | IBM Plex Sans 11 + SemiBold 15 (auto) | c | OFL-1.1 | 4 / 7 / 10 | 4 / 9 / 8 | 2890 |
| 7 | DejaVu Sans 9 + Bold 14 (auto) | c | Bitstream Vera + PD | 7 / 6 / 3 | 1 / 10 / 11 | 2944 |
| 8 | B612 9 auto + Bold 14 native | c | OFL-1.1 | 11 / 6 / 1 | 5 / 9 / 7 | 2848 |
| 9 | Fira Sans 11 + SemiBold 15 (auto) | c | OFL-1.1 | 4 / mixed / 5 | 2 / mixed / 5 | 2813 |
| 10 | Atkinson Hyperlegible 11 + Bold 16 (auto) | c | OFL-1.1 | 9 / mixed / 9 | 1 / mixed / 11 | 2980 |
| 11 | Pixel Operator 8 + C1 M | b | CC0-1.0 | 0 / 7 / 8 | C1 | 2827 (no Ω Δ) |
| 12 | PixelMplus10 + C1 M | b | M+ | 8 / 5 / 2 | C1 | 2817 |
| 13 | Droid Sans 10 + Bold 14 native | c | Apache-2.0 | 16 / 5 / 0 | 7 / 8 / 1 | 2770 |
| 14 | Cantarell 10 + Bold 15 (auto) | c | OFL-1.1 | 7 / mixed / 7 | 3 / mixed / 8 | 2925 |
| 15 | Carlito 13 + Bold 15 (auto) | c | OFL-1.1 | 5 / 7 / 10 | 14 / 8 / 0 | 2902 |
| 16 | Pixelify Sans 11 + C1 M | b | OFL-1.1 | 0 / mixed / 6 (2 lost counters) | C1 | 2874 |
| 17 | Source Sans 3 10 + w600 15 (native) | c | OFL-1.1 | 29 / 5 / 1 | 7 / 8 / 0 | 2746 |
| ref | C1 raw (before hand edits) | - | - | 11 / 6 / 0 | 18 / 8 / 0 | 2884 |
| ref | C0 / C2 / C3 | builtin | - | 90 / 50 / 9 touching | 22 / 21 / 1 touching | 3118 / 2939 / 4611 |

Downloads (version, sha256 first 16 hex, licence file; the font files are not kept in this tree):
- B612, Atkinson Hyperlegible, Pixelify Sans `[wght]`, Fira Sans, Source Sans 3 `[wght]`: github.com/google/fonts ofl/* (main);
  B612 139dce659100a83b / 91749541ac7b2c32, Atkinson 7fb917c89019896d / 5a3b0c8cc8ca5451, Pixelify 9ba86cd010a4de30,
  Fira c29556a2719bf613 / db0321f83eb3e9f5 / a4d8e149ecdd4874, Source Sans 3 042fe2cc0b933e32; OFL.txt each.
- DejaVu 2.37 (github dejavu-fonts version_2_37, ttf tar.bz2) fa9ca4d13871dd12, LICENSE.
- IBM Plex Sans @ibm/plex-sans@1.3.6 (github IBM/plex, zip) a52bd405930040a6, LICENSE.txt.
- X.Org font-bh-75dpi-1.0.4 6026d8c073563dd3, font-bh-100dpi-1.0.4 fd8f5efe8491faab (x.org/releases/individual/font/), COPYING.
- Galmuri v2.40.4 (github quiple/galmuri) c8b3d9861a62ae73, LICENSE.txt (OFL).
- Ark Pixel 2026.11.10 (github TakWolf/ark-pixel-font) 10px 4ff006d3c3566ecc, 12px f8f2880a97acb834, proportional BDF, OFL.txt.
- Pixel Operator (dafont pixel_operator, no tag) 95b33667e4884f57, LICENSE.txt (CC0).
- PixelMplus v1.0.0 (github itouhiro/PixelMplus, 20130602 zip) ca4b5eecc9cf869e, LICENSE_E.
- Later round: Bitcount Prop Single `[CRSV,ELSH,ELXP,slnt,wght]` and
  PT Sans Caption (google/fonts ofl/*, main, OFL.txt); Roboto v2.136 hinted zip (github googlefonts/roboto-2; v2.138 has no
  hinted zip); Selawik 1.01 (github microsoft/Selawik release, LICENSE.txt OFL); Clear Sans (github intel/clear-sans main TTF,
  LICENSE.txt Apache-2.0); Pixeloid Sans (itch.io ggbot/pixeloid-font, signed URL per fetch; LICENSE.txt from
  github ChewKeanHo/visuals-fonts-pixeloid, OFL).
- System copies: Open Sans 1.10 (Fedora, Apache-2.0; Apache text not yet saved beside it), Droid Sans 20200215 (Apache-2.0),
  Cantarell 0.301 (OFL), Carlito 1.103 (OFL).

Rejected: Tewi (licence unclear, author withdrew it: Monaco-derived), URW Nimbus Sans (exception covers documents only),
GNU FreeSans (GPLv3, font exception covers documents only), Microsoft/Apple/Monotype faces (licence), monospace faces
GalmuriMono, PixelOperatorMono, Ark Pixel mono, Terminus (no monospace S rule).
