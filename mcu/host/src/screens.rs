//! The `--fresh-check` / `--fresh-ref` / `--screens` / `--hor-tag` / `--product` screens and the
//! PNG writers.
use crate::render;
use crate::uic_dumps;
use fpgamap::focus::Focus;
use std::{env, fs, io::BufReader, io::BufWriter, path::Path};
use ui::{Code, HEIGHT, Image, WIDTH, code_rgb, code_rgb565};

/// Where the saved `--fresh-check` reference pictures live: one `<name>.png` per screen, 8-bit
/// indexed (palette index =
/// `ui::Code` value, palette = `code_rgb` with a dark key), so a viewer shows the screen and the
/// codes stay exact.
const FRESH_REF_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/ref/fresh_check");

/// The scope-screen view of the `--fresh-check` pictures (`scope_trig_ch1_focus`: Trig, focus CH1,
/// CH2 on; `scope_stop_trigger_focus`: Stop, TRIG focus, CH2 off).
fn scope_view(
    pill: ui::main_screen::Pill,
    mode: &'static str,
    focus: Focus,
    ch2_on: bool,
) -> ui::main_screen::MainView<'static> {
    use ui::main_screen::{ChannelView, Coupling, MainView, PowerShown};
    let ch = |on: bool, tag, zero_row| ChannelView {
        on,
        tag,
        scale: "1.00V",
        coupling: Coupling::Dc,
        zero_row,
    };
    MainView {
        mode,
        pill,
        acq_tag: "Sa",
        acq_lp: false,
        ets: fpgamap::hold::EtsState::Off,
        record_len: "8K",
        running: true,
        // the look's time/div label and zero T offset (fresh_look main_chrome::CHROME_PREFIX,
        // CHROME_ZERO)
        timebase: "500μs",
        trig_delay: "0.000s",
        window: (150, 190),
        trig_col_bar: 172,
        power: PowerShown { external: true, battery_bars: 3, ..PowerShown::default() },
        ch: [ch(true, "1", 69), ch(ch2_on, "2", 169)],
        focus,
        sample_rate: "250kSa/s",
        trig_source: 0,
        trig_label: "CH1:DC",
        rising: true,
        trig_level: "400mV",
        trig_coupling: Coupling::Dc,
        trig_level_row: 109,
        trig_time_col: 160,
        trig_pos_shown: true,
        menu_open: false,
    }
}

/// The DMM state of the `--fresh-check` DMM page: DC V 1.234 V (ui dmm_tests `DCV`), then Run/Stop
/// = HOLD.
fn dmm_hold() -> dmm::Session {
    let mut d = dmm::Session::new();
    let _ = d.enter();
    let _ = d.frame(&[0x32, 0x04, 0xD2, 0x10, 0x01, 0x20, 0]);
    let _ = ui::dmm_screen::key(&mut d, ui::menu::Key::RunStop);
    d
}

/// The `--fresh-check` screens as the product draws them today, in check order (name, picture),
/// the views of the saved references: `scope_trig_ch1_focus` and `scope_stop_trigger_focus`
/// (`ui::main_screen::draw` of `scope_view`), `dmm_hold`, `gen_output_on` (output on, power-up
/// cursor), and the menu pages (`ui::menu::draw` over the scope view in `screen::draw`'s order:
/// main screen with the menu open, the status cells at the menu stage, the menu):
/// `menu_trigger_page2` = the Trigger menu page 2 from keys Trigger, F4;
/// `menu_trigger_serial_5_pages` = the same in Mode Serial = 5 pages;
/// `menu_ch1_coupling_peek_list` = the CH1 menu (probe 1X) with the Coupling peek list from keys
/// Ch1, F2, F2, F2 under PEEK_MS, no tick.
fn fresh_screens() -> Vec<(&'static str, Box<Image>)> {
    use ui::main_screen::{MainView, Pill, PowerShown, draw, menu_cells};
    let power = PowerShown { external: true, battery_bars: 3, ..Default::default() };
    let mut out = vec![
        (
            "scope_trig_ch1_focus",
            render(|f| {
                draw(
                    f,
                    &scope_view(
                        Pill::Trig,
                        "Trig",
                        Focus::Channel(fpgamap::channel::ChannelId::Ch1),
                        true,
                    ),
                )
            }),
        ),
        (
            "scope_stop_trigger_focus",
            render(|f| draw(f, &scope_view(Pill::Stop, "Stop", Focus::Trigger, false))),
        ),
    ];
    let dmm_view = ui::dmm_screen::view(&dmm_hold()).with_power(power);
    out.push(("dmm_hold", render(|f| ui::dmm_screen::draw(f, &dmm_view))));
    let (mut gs, gu) = (ui::gen_screen::GenSettings::new(), ui::gen_screen::GenUi::new());
    gs.on = true;
    let gen_view = ui::gen_screen::view(&gs, &gu).with_power(power);
    out.push(("gen_output_on", render(|f| ui::gen_screen::draw(f, &gen_view))));
    let trig = MainView { menu_open: true, ..scope_view(Pill::Trig, "Trig", Focus::Trigger, true) };
    let menu_shot = |mn: &ui::menu::Menu, us: &ui::menu::UserSettings, v: &MainView| {
        render(|f| {
            draw(f, v);
            menu_cells(f, v);
            ui::menu::draw(f, &ui::menu::view(mn, us, 0));
        })
    };
    let mut m = ui::menu::Menu::new();
    let mut u = ui::menu::UserSettings::new();
    m.key(&mut u, 0, ui::menu::Key::Trigger, 0);
    m.key(&mut u, 0, ui::menu::Key::F4, 10);
    out.push(("menu_trigger_page2", menu_shot(&m, &u, &trig)));
    let mut u5 = ui::menu::UserSettings::new();
    u5.set(ui::menu::Setting::TriggerType, 6); // "Serial" (menu defs TRIG_MODES)
    let mut m5 = ui::menu::Menu::new();
    m5.key(&mut u5, 0, ui::menu::Key::Trigger, 0);
    m5.key(&mut u5, 0, ui::menu::Key::F4, 10);
    out.push(("menu_trigger_serial_5_pages", menu_shot(&m5, &u5, &trig)));
    let mut m = ui::menu::Menu::new();
    let mut u = ui::menu::UserSettings::new();
    u.set(ui::menu::Setting::Ch1Probe, 0); // "1X" (menu PROBE options; the power-up choice is 10X)
    for (t, key) in [
        (0, ui::menu::Key::Ch1),
        (10, ui::menu::Key::F2),
        (20, ui::menu::Key::F2),
        (30, ui::menu::Key::F2),
    ] {
        m.key(&mut u, 0, key, t);
    }
    let ch1 = MainView {
        menu_open: true,
        ..scope_view(Pill::Trig, "Trig", Focus::Channel(fpgamap::channel::ChannelId::Ch1), true)
    };
    out.push(("menu_ch1_coupling_peek_list", menu_shot(&m, &u, &ch1)));
    out
}

/// `--fresh-ref`: save `fresh_screens()` as the reference pictures in `FRESH_REF_DIR` (the one way
/// to change them: a
/// deliberate look change = `cd mcu/host && cargo run -- --fresh-ref` + commit `ref/fresh_check/`).
pub(crate) fn fresh_ref() -> i32 {
    fs::create_dir_all(FRESH_REF_DIR).unwrap();
    for (name, img) in fresh_screens() {
        let p = Path::new(FRESH_REF_DIR).join(format!("{name}.png"));
        let mut data = Vec::with_capacity(WIDTH * HEIGHT);
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                data.push(img.get(x, y).value());
            }
        }
        let mut enc = png::Encoder::new(
            BufWriter::new(fs::File::create(&p).unwrap()),
            WIDTH as u32,
            HEIGHT as u32,
        );
        enc.set_color(png::ColorType::Indexed);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_palette(
            (0..16u8).flat_map(|c| code_rgb(Code::new(c), [24, 24, 24])).collect::<Vec<u8>>(),
        );
        enc.write_header().unwrap().write_image_data(&data).unwrap();
        println!("FRESH-REF saved {}", p.display());
    }
    0
}

/// A saved reference picture back as an `Image` (palette indices = `ui::Code` values).
fn load_ref(name: &str) -> Box<Image> {
    let p = Path::new(FRESH_REF_DIR).join(format!("{name}.png"));
    let mut dec = png::Decoder::new(BufReader::new(fs::File::open(&p).unwrap_or_else(|e| {
        panic!("reference {}: {e} (regenerate: uirender --fresh-ref)", p.display())
    })));
    dec.set_transformations(png::Transformations::IDENTITY);
    let mut rd = dec.read_info().unwrap();
    let mut buf = vec![0u8; rd.output_buffer_size().expect("reference size")];
    let info = rd.next_frame(&mut buf).unwrap();
    assert_eq!(
        (info.width as usize, info.height as usize, info.color_type, info.bit_depth),
        (WIDTH, HEIGHT, png::ColorType::Indexed, png::BitDepth::Eight),
        "reference {name}"
    );
    let mut img = Box::new(Image::new());
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            img.set(x, y, Code::new(buf[y * WIDTH + x]));
        }
    }
    img
}

/// `--fresh-check <dir>`: the product renders of `fresh_screens()` against the
/// saved reference pictures (`FRESH_REF_DIR`, taken from the product by `--fresh-ref`), per
/// `ui::Code` pixel
/// (`check_screen`), no mask. Plus `scope_markers_clamp`: `scope_trig_ch1_focus` with the zero /
/// level markers at both clamp ends through `live`. Writes `fresh_check_<name>.png` and prints one
/// line per unmatched pixel + a summary line with the number of mismatches; exit 0 only if every
/// screen matches.
pub(crate) fn fresh_check(dir: &Path) -> i32 {
    fs::create_dir_all(dir).unwrap();
    let mut ok = true;
    for (name, got) in fresh_screens() {
        ok &= check_screen(dir, name, &load_ref(name), &got);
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
            acq_mode: fpgamap::start::AcqMode::Sample,
            acq_lp: false,
            ets: fpgamap::hold::EtsState::Off,
            running: true,
            status: ui::main_screen::Status::Trig,
            roll: false,
            tb_label: "500us",
            ch: [lane(FAR), lane(-FAR)],
            rate_milli_sps: 250_000_000,
            trig_source: 0,
            rising: true,
            trig_level_px: FAR,
            trig_ac: false,
            trig_mean_px: 0,
            focus: fpgamap::focus::Focus::Channel(fpgamap::channel::ChannelId::Ch1),
            h_pos_ps: 0,
            tb_ps: 500_000_000,
            record: (8000, 0, 8000),
            power: PowerInput { battery_mv: Some(3800), external: true, low_battery_off: false },
        };
        let mut text = LiveText::new();
        let rows = live(&inp, &mut text, TextBlocks::ALL);
        let mut clamped =
            scope_view(Pill::Trig, "Trig", Focus::Channel(fpgamap::channel::ChannelId::Ch1), true);
        clamped.ch[0].zero_row = rows.ch[0].zero_row;
        clamped.ch[1].zero_row = rows.ch[1].zero_row;
        clamped.trig_level_row = rows.trig_level_row;
        let base = load_ref("scope_trig_ch1_focus");
        let mut want = load_ref("scope_trig_ch1_focus");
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
        ok &= check_screen(dir, "scope_markers_clamp", &want, &render(|f| draw(f, &clamped)));
    }
    println!("VERDICT fresh-check {}", if ok { "PASS" } else { "FAIL" });
    if ok { 0 } else { 1 }
}

/// One `--fresh-check` screen: `got` against `want` per `ui::Code` pixel; writes
/// `fresh_check_<name>.png` (agreeing
/// pixels dimmed, mismatches magenta), prints one line per unmatched pixel and a summary line;
/// true = no unmatched pixel.
fn check_screen(dir: &Path, name: &str, want: &Image, got: &Image) -> bool {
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
    png_rgb(&p, (WIDTH, HEIGHT), &data).unwrap();
    for l in &lines {
        println!("{l}");
    }
    let bbox =
        if n == 0 { "-".to_string() } else { format!("x {}..{} y {}..{}", bb.0, bb.2, bb.1, bb.3) };
    println!("FRESH-CHECK {name} mismatches {n} bbox {bbox} png {}", p.display());
    n == 0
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
    enc.write_header()?.write_image_data(data)?;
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
) -> (u32, u32) {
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
    fs::write(format!("{prefix}.565"), raw).unwrap();
    (keyed, masked_px)
}

/// `--hor-tag`: the scope screen with every acquisition tag (`ui::main_screen::acq_tag`, low-pass
/// off / on), the HOR cell
/// focused or not, both channel layouts; one 1x and one 4x PNG each, the written paths are printed.
pub(crate) fn hor_tag_render(dir: &Path) -> Result<(), String> {
    use ui::main_screen::{Pill, acq_tag, draw};
    make_dir(dir)?;
    let modes = [
        (fpgamap::start::AcqMode::Sample, "Sa"),
        (fpgamap::start::AcqMode::Peak, "Pk"),
        (fpgamap::start::AcqMode::HiRes, "HR"),
    ];
    for (ch2, chs) in [(true, "dual"), (false, "single")] {
        for (focused, fs_name) in [(false, "unfocused"), (true, "focused")] {
            for lp in [false, true] {
                for (m, mn) in modes {
                    let focus = if focused {
                        Focus::Horizontal
                    } else {
                        Focus::Channel(fpgamap::channel::ChannelId::Ch1)
                    };
                    let view = ui::main_screen::MainView {
                        acq_tag: acq_tag(m),
                        acq_lp: lp,
                        ..scope_view(Pill::Trig, "Trig", focus, ch2)
                    };
                    let img = render(|f| draw(f, &view));
                    let name =
                        format!("hor_{mn}_lp{}_{fs_name}_{chs}", if lp { "on" } else { "off" });
                    let p1 = dir.join(format!("{name}_1x.png"));
                    put_png(&img, &p1, 1)?;
                    println!("{}", p1.display());
                    let p4 = dir.join(format!("{name}_4x.png"));
                    put_png(&img, &p4, 4)?;
                    println!("{}", p4.display());
                }
            }
        }
    }
    Ok(())
}

/// The reference screens (`ui::screens::ALL`), one `<name>.png` each into `dir`; the written paths
/// are printed.
pub(crate) fn screens_render(dir: &Path) -> Result<(), String> {
    make_dir(dir)?;
    for (name, draw) in ui::screens::ALL {
        let f = render(draw);
        let p = dir.join(format!("{name}.png"));
        put_png(&f, &p, 1)?;
        println!("{}", p.display());
    }
    Ok(())
}

/// `--product`: the product screens (scope plain, scope with the Measure bar + cursors + counter,
/// About, GEN, DMM)
/// drawn from `ui::screen::Screen` values through `ui::screen::draw`.
pub(crate) fn product_render(dir: &Path) -> Result<(), String> {
    use ui::menu::{Key, Menu, Setting, UserSettings};
    use ui::screen::{Overlay, Page, draw};
    make_dir(dir)?;
    let mut fx = ui::fixture::Fixture::default();
    // CH1 values for the Show = On / Stats / All panels (the panels of the other entries are Off)
    use fpgamap::measure::Kind;
    use fpgamap::measure::Value::{MilliHz, Ps, Uv};
    let run = |d: i64| {
        let mut a = [None; fpgamap::measure::Kind::COUNT];
        a[Kind::Freq.index()] = Some(MilliHz((1_000_000 + 1000 * d) as u64));
        a[Kind::Period.index()] = Some(Ps((1_000_000_000 - 1000 * d) as u64));
        a[Kind::Amp.index()] = Some(Uv(2_000_000 + 1000 * d));
        a[Kind::Min.index()] = Some(Uv(-1_000_000));
        a[Kind::Max.index()] = Some(Uv(1_000_000 + 1000 * d));
        a[Kind::PkPk.index()] = Some(Uv(2_000_000));
        a[Kind::Mean.index()] = Some(Uv(50_000 + d));
        a[Kind::Rms.index()] = Some(Uv(700_000));
        a[Kind::Rise.index()] = Some(Ps(40_000_000));
        a[Kind::Fall.index()] = (d != 2).then_some(Ps(42_000_000));
        a[Kind::PosWidth.index()] = Some(Ps(500_000_000));
        a[Kind::NegWidth.index()] = Some(Ps(500_000_000));
        a
    };
    for d in [0, -3, 5, 2] {
        fx.stats.push(&run(d));
    }
    fx.meas = (0, run(2));
    let (plain, plain_u) = (Menu::new(), UserSettings::new());
    let (busy, busy_u, _) = uic_dumps::menu_after(&[Key::Measure], |u| {
        u.set(Setting::CursorType, 1);
        u.set(Setting::Counter, 1);
        u.set(Setting::MeasureOn, 1);
    });
    let (mut stats_u, mut all_u) = (UserSettings::new(), UserSettings::new());
    let mask_of = |kinds: &[Kind]| kinds.iter().fold(0u16, |m, k| m | (1 << k.index()));
    let stats = [Kind::Freq, Kind::Period, Kind::PkPk, Kind::Mean, Kind::Rms, Kind::Fall];
    stats_u.set_measures(mask_of(&stats));
    all_u.set_measures(mask_of(&[Kind::Freq]));
    stats_u.set_show(2);
    all_u.set_show(3);
    let about = ui::about::About {
        model: "HDS307S",
        serial: "0",
        firmware: "product",
        image_id: 0x1234,
        v3: Some((1, 2)),
        on_ms: 65_000,
    };
    for (name, page, (menu, user), overlay, held) in [
        ("scope", Page::Scope, (&plain, &plain_u), Overlay::None, false),
        ("scope_stopped", Page::Scope, (&plain, &plain_u), Overlay::None, true),
        ("scope_menu", Page::Scope, (&busy, &busy_u), Overlay::None, false),
        ("scope_about", Page::Scope, (&plain, &plain_u), Overlay::About(about), false),
        ("scope_meas_stats", Page::Scope, (&plain, &stats_u), Overlay::None, false),
        ("scope_meas_all", Page::Scope, (&plain, &all_u), Overlay::None, false),
        ("gen", Page::Gen, (&plain, &plain_u), Overlay::None, false),
        ("dmm", Page::Dmm, (&plain, &plain_u), Overlay::None, false),
    ] {
        let s = fx.screen(page, menu, user, overlay);
        let f = render(|b| draw(b, &s, held));
        let path = dir.join(format!("product_{name}.png"));
        put_png(&f, &path, 1)?;
        println!("PRODUCT png {}", path.display());
    }
    Ok(())
}
