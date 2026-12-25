//! The `--fresh-check` / `--fresh-ref` / `--screens` / `--hor-tag` / `--product` screens and the
//! PNG writers.
use crate::render;
use crate::scene::{Group, Scene, scenes, scope_view};
use scope_core::channel::ChannelId;
use scope_core::focus::Focus;
use std::{env, fs, io::BufReader, io::BufWriter, path::Path};
use ui::{Code, HEIGHT, Image, WIDTH, code_rgb, code_rgb565};

/// Where the saved `--fresh-check` reference pictures live: one `<name>.png` per screen, 8-bit
/// indexed (palette index =
/// `ui::Code` value, palette = `code_rgb` with a dark key), so a viewer shows the screen and the
/// codes stay exact.
const FRESH_REF_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/ref/fresh_check");

/// `--fresh-ref`: save the `Group::Fresh` scenes as the reference pictures in `FRESH_REF_DIR` (the
/// one way to change them: a deliberate look change = `cd mcu/host && cargo run -- --fresh-ref` +
/// commit `ref/fresh_check/`).
pub(crate) fn fresh_ref() -> Result<(), String> {
    make_dir(Path::new(FRESH_REF_DIR))?;
    for Scene { name, img, .. } in scenes(Group::Fresh) {
        let p = Path::new(FRESH_REF_DIR).join(format!("{name}.png"));
        let mut data = Vec::with_capacity(WIDTH * HEIGHT);
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                data.push(img.get(x, y).value());
            }
        }
        let mut enc = png::Encoder::new(
            BufWriter::new(fs::File::create(&p).map_err(path_err(&p))?),
            WIDTH as u32,
            HEIGHT as u32,
        );
        enc.set_color(png::ColorType::Indexed);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_palette(
            (0..16u8).flat_map(|c| code_rgb(Code::new(c), [24, 24, 24])).collect::<Vec<u8>>(),
        );
        // finish: the IEND chunk and the last buffer are written here, not in a Drop that drops the error
        let mut writer = enc.write_header().map_err(path_err(&p))?;
        writer.write_image_data(&data).map_err(path_err(&p))?;
        writer.finish().map_err(path_err(&p))?;
        println!("FRESH-REF saved {}", p.display());
    }
    Ok(())
}

/// A saved reference picture back as an `Image` (palette indices = `ui::Code` values).
fn load_ref(name: &str) -> Result<Box<Image>, String> {
    let p = Path::new(FRESH_REF_DIR).join(format!("{name}.png"));
    let at = path_err(&p);
    let file = fs::File::open(&p).map_err(|e| {
        format!("reference {}: {e} (regenerate: uirender --fresh-ref)", p.display())
    })?;
    let mut dec = png::Decoder::new(BufReader::new(file));
    dec.set_transformations(png::Transformations::IDENTITY);
    let mut rd = dec.read_info().map_err(&at)?;
    let size = rd.output_buffer_size().ok_or_else(|| format!("{}: reference size", p.display()))?;
    let mut buf = vec![0u8; size];
    let info = rd.next_frame(&mut buf).map_err(&at)?;
    let got = (info.width as usize, info.height as usize, info.color_type, info.bit_depth);
    let want = (WIDTH, HEIGHT, png::ColorType::Indexed, png::BitDepth::Eight);
    if got != want {
        return Err(format!("reference {name}: {got:?}, want {want:?}"));
    }
    if buf.len() < WIDTH * HEIGHT {
        return Err(format!("reference {name}: {} bytes of pixels", buf.len()));
    }
    let mut img = Box::new(Image::new());
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            img.set(x, y, Code::new(buf[y * WIDTH + x]));
        }
    }
    Ok(img)
}

/// `--fresh-check <dir>`: the product renders of the `Group::Fresh` scenes against the
/// saved reference pictures (`FRESH_REF_DIR`, taken from the product by `--fresh-ref`), per
/// `ui::Code` pixel
/// (`check_screen`), no mask. Plus `scope_markers_clamp`: `scope_trig_ch1_focus` with the zero /
/// level markers at both clamp ends through `live`. Writes `fresh_check_<name>.png` and prints one
/// line per unmatched pixel + a summary line with the number of mismatches; exit 0 only if every
/// screen matches (`Ok(1)`); an `Err` is a file that cannot be read or written.
pub(crate) fn fresh_check(dir: &Path) -> Result<i32, String> {
    make_dir(dir)?;
    let mut ok = true;
    for Scene { name, img: got, .. } in scenes(Group::Fresh) {
        ok &= check_screen(dir, &name, &*load_ref(&name)?, &got)?;
    }
    // The view of scope_trig_ch1_focus with the markers at the clamp ends, their rows from
    // `main_screen::live` (so through `marker_row` and the look's marker half-heights): CH1 and
    // the trigger level (on CH1) far above the plot, CH2 far below it. The reference is the saved
    // scope_trig_ch1_focus with its marker blocks (CH1 rows 69 +-5 and CH2 rows 169 +-5 of cols
    // 0..=9, the level rows 109 +-5 of cols 311..=319, `scope_view` zero_row / trig_level_row)
    // moved so the tab touches the first / last trace row (cursor ROW_MIN 20 / ROW_MAX 219: tab
    // rows 20..=30 and 209..=219), the strips under the old blocks filled with the strip's row-120
    // pixel (no marker there in that picture).
    {
        use ui::main_screen::{
            Coupling, LiveChannel, LiveInput, LiveText, Pill, PowerInput, TextBlocks, draw, live,
        };
        const FAR: i32 = 10_000;
        let lane = |pos_px| LiveChannel {
            on: true,
            coupling: Coupling::Dc,
            vdiv_uv: 1_000_000,
            amp: false,
            pos_px,
        };
        let inp = LiveInput {
            acq_mode: scope_core::setup::AcqMode::Sample,
            acq_lp: false,
            ets: scope_core::hold::EtsState::Off,
            running: true,
            status: ui::main_screen::Status::Trig,
            roll: false,
            tb_label: "500us",
            ch: [lane(FAR), lane(-FAR)],
            rate_milli_sps: 250_000_000,
            trig_source: ChannelId::Ch1,
            rising: true,
            trig_level_px: FAR,
            trig_ac: false,
            trig_mean_px: 0,
            focus: scope_core::focus::Focus::Channel(scope_core::channel::ChannelId::Ch1),
            h_pos_ps: 0,
            tb_ps: 500_000_000,
            record: ui::main_screen::RecordWindow { samples: 8000, first: 0, shown: 8000 },
            power: PowerInput { battery_bars: Some(2), external: true, low_battery_off: false },
        };
        let mut text = LiveText::new();
        let rows = live(&inp, &mut text, TextBlocks::ALL);
        let mut clamped = scope_view(
            Pill::Trig,
            "Trig",
            Focus::Channel(scope_core::channel::ChannelId::Ch1),
            true,
        );
        clamped.ch[0].zero_row = rows.ch[0].zero_row;
        clamped.ch[1].zero_row = rows.ch[1].zero_row;
        clamped.trig_level_row = rows.trig_level_row;
        let base = load_ref("scope_trig_ch1_focus")?;
        let mut want = load_ref("scope_trig_ch1_focus")?;
        // (columns, reference centre row, clamp-end centre row): the tab spans the centre row +-5
        let moves = [(0..=9usize, 69usize, 25usize), (0..=9, 169, 214), (311..=319, 109, 25)];
        for (cols, _, _) in &moves {
            for x in cols.clone() {
                for y in 19..=220 {
                    want.set(x, y, base.get(x, 120));
                }
            }
        }
        for (cols, from, to) in &moves {
            for x in cols.clone() {
                for d in 0..=10 {
                    want.set(x, to - 5 + d, base.get(x, from - 5 + d));
                }
            }
        }
        ok &= check_screen(dir, "scope_markers_clamp", &want, &render(|f| draw(f, &clamped)))?;
    }
    println!("VERDICT fresh-check {}", if ok { "PASS" } else { "FAIL" });
    Ok(i32::from(!ok))
}

/// One `--fresh-check` screen: `got` against `want` per `ui::Code` pixel; writes
/// `fresh_check_<name>.png` (agreeing
/// pixels dimmed, mismatches magenta), prints one line per unmatched pixel and a summary line;
/// `Ok(true)` = no unmatched pixel.
fn check_screen(dir: &Path, name: &str, want: &Image, got: &Image) -> Result<bool, String> {
    let mut data = Vec::with_capacity(WIDTH * HEIGHT * 3);
    let (mut n, mut bb) = (0usize, (usize::MAX, usize::MAX, 0usize, 0usize));
    let mut lines = Vec::new();
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let (w, g) = (want.get(x, y), got.get(x, y));
            let mut rgb = code_rgb(w, [24, 24, 24]).map(|c| c / 3);
            if w != g {
                rgb = [255, 0, 255];
                n += 1;
                bb = (bb.0.min(x), bb.1.min(y), bb.2.max(x), bb.3.max(y));
                lines.push(format!("FRESH-CHECK {name} pixel x {x} y {y} want {w:?} got {g:?}"));
            }
            data.extend_from_slice(&rgb);
        }
    }
    let p = dir.join(format!("fresh_check_{name}.png"));
    png_rgb(&p, (WIDTH, HEIGHT), &data).map_err(path_err(&p))?;
    for l in &lines {
        println!("{l}");
    }
    let bbox =
        if n == 0 { "-".to_string() } else { format!("x {}..{} y {}..{}", bb.0, bb.2, bb.1, bb.3) };
    println!("FRESH-CHECK {name} mismatches {n} bbox {bbox} png {}", p.display());
    Ok(n == 0)
}

/// The one RGB PNG encoder: `data` = `width` x `height` x 3 RGB bytes.
pub(crate) fn png_rgb(
    path: &Path,
    (width, height): (usize, usize),
    data: &[u8],
) -> std::io::Result<()> {
    let mut enc = png::Encoder::new(
        BufWriter::new(fs::File::create(path)?),
        u32::try_from(width).unwrap_or(u32::MAX),
        u32::try_from(height).unwrap_or(u32::MAX),
    );
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header()?;
    writer.write_image_data(data)?;
    // finish: the IEND chunk and the last buffer are written here, not in a Drop that drops the error
    writer.finish()?;
    Ok(())
}

/// The picture as an RGB PNG, enlarged `scale` times (nearest neighbour; 1 = as it is, the pixel
/// grid stays visible when enlarged). The colour key (code 0) is drawn as a dark checker.
pub(crate) fn write_png(frame: &Image, path: &Path, scale: usize) -> std::io::Result<()> {
    let mut data = Vec::with_capacity(WIDTH * HEIGHT * scale * scale * 3);
    for y in 0..HEIGHT * scale {
        for x in 0..WIDTH * scale {
            let (sx, sy) = (x / scale, y / scale);
            let key = if (sx / 8 + sy / 8) % 2 == 0 { [24, 24, 24] } else { [40, 40, 40] };
            data.extend_from_slice(&code_rgb(frame.get(sx, sy), key));
        }
    }
    png_rgb(path, (WIDTH * scale, HEIGHT * scale), &data)
}

/// The error text of a failed operation on `path`: `<path>: <error>`.
pub(crate) fn path_err<E: std::fmt::Display>(path: &Path) -> impl Fn(E) -> String + '_ {
    move |e| format!("{}: {e}", path.display())
}

/// `fs::create_dir_all(dir)` with the path in the error text.
pub(crate) fn make_dir(dir: &Path) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))
}

/// `write_png` with the path in the error text.
pub(crate) fn put_png(frame: &Image, path: &Path, scale: usize) -> Result<(), String> {
    write_png(frame, path, scale).map_err(|e| format!("{}: {e}", path.display()))
}

/// Writes `<prefix>.565`: u16 LE RGB565 per pixel, the colour key (code 0) and every pixel for
/// which `masked(x, y)` is true as 0. Returns the counts of key pixels and of masked pixels that
/// are not key pixels.
pub(crate) fn write_565(
    prefix: &str,
    img: &Image,
    masked: impl Fn(usize, usize) -> bool,
) -> Result<(u32, u32), String> {
    let mut raw = Vec::with_capacity(WIDTH * HEIGHT * 2);
    let (mut keyed, mut masked_px) = (0, 0);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let w = match code_rgb565(img.get(x, y)) {
                None => {
                    keyed += 1;
                    0
                }
                Some(_) if masked(x, y) => {
                    masked_px += 1;
                    0
                }
                Some(w) => w,
            };
            raw.extend_from_slice(&w.to_le_bytes());
        }
    }
    let path = format!("{prefix}.565");
    fs::write(&path, raw).map_err(path_err(Path::new(&path)))?;
    Ok((keyed, masked_px))
}

/// Every scene of `group` as `<prefix><name>.png` into `dir`, one file per scale (a `_<n>x` suffix
/// when there are several); each written path is printed.
fn put_scenes(dir: &Path, group: Group, prefix: &str, scales: &[usize]) -> Result<(), String> {
    make_dir(dir)?;
    for sc in scenes(group) {
        for &scale in scales {
            let suffix = if scales.len() > 1 { format!("_{scale}x") } else { String::new() };
            let p = dir.join(format!("{prefix}{}{suffix}.png", sc.name));
            put_png(&sc.img, &p, scale)?;
            println!("{}", p.display());
        }
    }
    Ok(())
}

/// `--hor-tag`: one 1x and one 4x PNG per scene, the written paths are printed.
pub(crate) fn hor_tag_render(dir: &Path) -> Result<(), String> {
    put_scenes(dir, Group::HorTag, "", &[1, 4])
}

/// The reference screens (`ui::screens::ALL`), one `<name>.png` each into `dir`; the written paths
/// are printed.
pub(crate) fn screens_render(dir: &Path) -> Result<(), String> {
    put_scenes(dir, Group::Reference, "", &[1])
}

/// `--product`: the product screens, `product_<name>.png`.
pub(crate) fn product_render(dir: &Path) -> Result<(), String> {
    make_dir(dir)?;
    for sc in scenes(Group::Product) {
        let path = dir.join(format!("{}.png", sc.name));
        put_png(&sc.img, &path, 1)?;
        println!("PRODUCT png {}", path.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::png_rgb;
    use std::path::Path;

    /// A full disk is an error of the writer, not a cut picture with a good exit code (the end of
    /// the PNG is written when the writer is finished).
    #[test]
    fn png_rgb_to_a_full_device_is_an_error() {
        let data = [0u8; 2 * 2 * 3];
        assert!(png_rgb(Path::new("/dev/full"), (2, 2), &data).is_err());
    }
}
