# Fresh-look faces

## What the files are

The source of `mcu/ui/src/face_tables.rs`: one glyph text file per face, read by `fontgen.py`.

| Static | File | Face | Licence |
|---|---|---|---|
| FACE_S | H1_S.txt | H1 S: cap 8, x-height 6, desc 2, stem 1, digit advance 6, 100 glyphs | own work (project licence) |
| FACE_M | H1_M.txt | H1 M: cap 10, x-height 8, desc 3, stem 2, digit advance 8, 100 glyphs | own work (project licence) |
| FACE_XL | H1_XL.txt | H1 XL: cap 46, stem 7, digit ink 28, digit advance 34, 1 bpp, digits + `. -`, space, O, L (15 glyphs) | own work (project licence) |

Provenance: the three faces are own drawings, hand-drawn in the `.txt` files from metric numbers only; no font file is part of this tree.

## How to regenerate

Edit a glyph in `H1_S.txt` / `H1_M.txt` / `H1_XL.txt`, then from the hds307s directory run `python3 -I mcu/ui/faces/fontgen.py` (`--faces` and `--out` name other places). The file comes out as `cargo fmt` keeps it: over unchanged glyph files the run gives the committed `face_tables.rs` byte for byte (`fontgen_test.py`). The ui tests check the tables: `tables_equal_the_glyph_text_files` compares the statics to the `.txt` files, and `face_clean` asserts zero touching over all 100 x 100 ordered pairs of the charset for S and M, and zero touching with at least 4 empty columns on every shared row over all ordered pairs of the 14 inked XL glyphs.

## Glyph format

One block per glyph: a line `U+0048 H 8` (code point, the character or a name, advance in pixels), then one row per pixel row, `#` = ink, `.` = empty, the row width = the advance. A `<` after a row marks the row that sits on the baseline; rows after it are below the baseline. The first line of a file is `FACE <name> cap=<n> xh=<n> desc=<n>`; `# ` starts a comment line (a lone `#` is one only outside a glyph block: in a block it is a row of a glyph 1 pixel wide). The full text is in the docstring of `fontgen.py`.
