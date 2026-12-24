//! `uirender`: host tool: PNG render of the no_std `ui` crate, console-dump decode (FRAME?/SCREENSHOT) and bar read (own workspace; build and test from `mcu/host`:
//! `cargo build --release`, `cargo test`). The colour key (code 0) is drawn as a dark checker. Usage: the `OPTIONS` table.
mod raw_record;
mod read_bar;
mod uic_dumps;
use fpgamap::focus::Focus;
use std::{env, fs, io::BufReader, io::BufWriter, path::Path, process::exit};
use ui::main_screen::TEXT_SLOTS;
use ui::{Code, Frame, HEIGHT, Image, WIDTH, code_rgb, code_rgb565};

/// The whole screen as the firmware sweeps it (band renderer): `draw` once per band.
fn render(mut draw: impl FnMut(&mut Frame)) -> Box<Image> {
    let mut img = Box::new(Image::new());
    img.render(&mut Frame::new(), &mut draw);
    img
}

/// Where the saved `--fresh-check` reference pictures live: one `<name>.png` per screen, 8-bit indexed (palette index =
/// `ui::Code` value, palette = `code_rgb` with a dark key), so a viewer shows the screen and the codes stay exact.
const FRESH_REF_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/ref/fresh_check");

/// The scope-screen view of the `--fresh-check` pictures (r1_1: Trig, focus CH1, CH2 on; r1_2: Stop, TRIG focus, CH2 off).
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
        // the look's time/div label and zero T offset (fresh_look main_chrome::CHROME_PREFIX, CHROME_ZERO)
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

/// The DMM state of the `--fresh-check` DMM page: DC V 1.234 V (ui dmm_tests `DCV`), then Run/Stop = HOLD.
fn dmm_hold() -> dmm::Session {
    let mut d = dmm::Session::new();
    let _ = d.enter();
    let _ = d.frame(&[0x32, 0x04, 0xD2, 0x10, 0x01, 0x20, 0]);
    let _ = ui::dmm_screen::key(&mut d, ui::menu::Key::RunStop);
    d
}

/// The `--fresh-check` screens as the product draws them today, in check order (name, picture). Same views as the
/// saved references: r1_1 / r1_2 (`ui::main_screen::draw` of `scope_view`), the DMM page (r1_5) and the GEN page
/// (r1_6, output on, power-up cursor) from product views, and the menu pages (`ui::menu::draw` over the scope view in
/// `screen::draw`'s order: main screen with the menu open, the status cells at the menu stage, the menu): r1_3b = the
/// Trigger menu page 2 from keys Trigger, F4; r1_3c = the same in Mode Serial = 5 pages;
/// r2_03 = the CH1 menu (probe 1X) with the Coupling peek list from keys Ch1, F2, F2, F2 under PEEK_MS, no tick.
fn fresh_screens() -> Vec<(&'static str, Box<Image>)> {
    use ui::main_screen::{MainView, Pill, PowerShown, draw, menu_cells};
    let power = PowerShown { external: true, battery_bars: 3, ..Default::default() };
    let mut out = vec![
        (
            "r1_1_scope_run_T2",
            render(|f| draw(f, &scope_view(Pill::Trig, "Trig", Focus::Channel(0), true))),
        ),
        (
            "r1_2_scope_stop_trig",
            render(|f| draw(f, &scope_view(Pill::Stop, "Stop", Focus::Trigger, false))),
        ),
    ];
    let dmm_view = ui::dmm_screen::view(&dmm_hold()).with_power(power);
    out.push(("r1_5_dmm", render(|f| ui::dmm_screen::draw(f, &dmm_view))));
    let (mut gs, gu) = (ui::gen_screen::GenSettings::new(), ui::gen_screen::GenUi::new());
    gs.on = true;
    let gen_view = ui::gen_screen::view(&gs, &gu).with_power(power);
    out.push(("r1_6_gen", render(|f| ui::gen_screen::draw(f, &gen_view))));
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
    out.push(("r1_3b_menu_tray_keys_T2", menu_shot(&m, &u, &trig)));
    let mut u5 = ui::menu::UserSettings::new();
    u5.set(ui::menu::Setting::TriggerType, 6); // "Serial" (menu defs TRIG_MODES)
    let mut m5 = ui::menu::Menu::new();
    m5.key(&mut u5, 0, ui::menu::Key::Trigger, 0);
    m5.key(&mut u5, 0, ui::menu::Key::F4, 10);
    out.push(("r1_3c_menu_tray_keys_5_pages_T2", menu_shot(&m5, &u5, &trig)));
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
    let ch1 =
        MainView { menu_open: true, ..scope_view(Pill::Trig, "Trig", Focus::Channel(0), true) };
    out.push(("r2_03_r1_4_peek_list_tray_b", menu_shot(&m, &u, &ch1)));
    out
}

/// `--fresh-ref`: save `fresh_screens()` as the reference pictures in `FRESH_REF_DIR` (the one way to change them: a
/// deliberate look change = `cd mcu/host && cargo run -- --fresh-ref` + commit `ref/fresh_check/`).
fn fresh_ref() -> i32 {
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
/// saved reference pictures (`FRESH_REF_DIR`, taken from the product by `--fresh-ref`), per `ui::Code` pixel
/// (`check_screen`), no mask. Plus markers_clamp_r1_1: r1_1 with the zero / level markers at both clamp
/// ends through `live`. Writes `fresh_check_<name>.png` and prints one line per unmatched pixel +
/// a summary line with the number of mismatches; exit 0 only if every screen matches.
fn fresh_check(dir: &Path) -> i32 {
    fs::create_dir_all(dir).unwrap();
    let mut ok = true;
    for (name, got) in fresh_screens() {
        ok &= check_screen(dir, name, &load_ref(name), &got);
    }
    // .5: r1_1's view with the markers at the clamp ends, their rows from `main_screen::live` (so
    // through `marker_row` and the look's marker half-heights): CH1 and the trigger level (on CH1) far above the plot,
    // CH2 far below it. The reference is the saved r1_1 with its marker blocks (CH1 rows 69 +-5 and CH2 rows 169 +-5
    // of cols 0..=9, the level rows 109 +-5 of cols 311..=319, `scope_view` zero_row / trig_level_row) moved so the
    // tab touches the first / last trace row (cursor ROW_MIN 20 / ROW_MAX 219: tab rows 20..=30 and 209..=219), the
    // strips under the old blocks filled with the strip's row-120 pixel (no marker there in r1_1).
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
            stopped: false,
            auto_sweep: true,
            single: false,
            triggered: true,
            roll: false,
            tb_label: "500us",
            ch: [lane(FAR), lane(-FAR)],
            rate_milli_sps: 250_000_000,
            trig_source: 0,
            rising: true,
            trig_level_px: FAR,
            trig_ac: false,
            trig_mean_px: 0,
            focus: fpgamap::focus::Focus::Channel(0),
            h_pos_ps: 0,
            tb_ps: 500_000_000,
            record: (8000, 0, 8000),
            power: PowerInput { battery_mv: Some(3800), external: true, low_battery_off: false },
        };
        let mut text = LiveText::new();
        let rows = live(&inp, &mut text, TextBlocks::ALL);
        let mut clamped = scope_view(Pill::Trig, "Trig", Focus::Channel(0), true);
        clamped.ch[0].zero_row = rows.ch[0].zero_row;
        clamped.ch[1].zero_row = rows.ch[1].zero_row;
        clamped.trig_level_row = rows.trig_level_row;
        let r1_1 = load_ref("r1_1_scope_run_T2");
        let mut want = Box::new(Image::new());
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                want.set(x, y, r1_1.get(x, y));
            }
        }
        // (columns, reference centre row, clamp-end centre row): the tab spans the centre row +-5
        let moves = [(0..=9usize, 69usize, 25usize), (0..=9, 169, 214), (311..=319, 109, 25)];
        for (cols, _, _) in &moves {
            for x in cols.clone() {
                for y in 19..=220 {
                    want.set(x, y, r1_1.get(x, 120));
                }
            }
        }
        for (cols, from, to) in &moves {
            for x in cols.clone() {
                for d in 0..=10 {
                    want.set(x, to - 5 + d, r1_1.get(x, from - 5 + d));
                }
            }
        }
        ok &= check_screen(dir, "markers_clamp_r1_1", &want, &render(|f| draw(f, &clamped)));
    }
    println!("VERDICT fresh-check {}", if ok { "PASS" } else { "FAIL" });
    if ok { 0 } else { 1 }
}

/// One `--fresh-check` screen: `got` against `want` per `ui::Code` pixel; writes `fresh_check_<name>.png` (agreeing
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
    png_rgb(&p, &data).unwrap();
    for l in &lines {
        println!("{l}");
    }
    let bbox =
        if n == 0 { "-".to_string() } else { format!("x {}..{} y {}..{}", bb.0, bb.2, bb.1, bb.3) };
    println!("FRESH-CHECK {name} mismatches {n} bbox {bbox} png {}", p.display());
    n == 0
}

/// The one PNG writer: `data` = WIDTH x HEIGHT x 3 RGB bytes.
fn png_rgb(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut enc =
        png::Encoder::new(BufWriter::new(fs::File::create(path)?), WIDTH as u32, HEIGHT as u32);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()?.write_image_data(data)?;
    Ok(())
}

fn write_png(frame: &Image, path: &Path) -> std::io::Result<()> {
    let mut data = Vec::with_capacity(WIDTH * HEIGHT * 3);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let key = if (x / 8 + y / 8) % 2 == 0 { [24, 24, 24] } else { [40, 40, 40] };
            data.extend_from_slice(&code_rgb(frame.get(x, y), key));
        }
    }
    png_rgb(path, &data)
}

/// `--hor-tag`: the scope screen with every acquisition tag (`ui::main_screen::acq_tag`, low-pass off / on), the HOR cell
/// focused or not, both channel layouts; one 1x and one 4x PNG each, the written paths are printed.
fn hor_tag_render(dir: &Path) {
    use ui::main_screen::{Pill, acq_tag, draw};
    fs::create_dir_all(dir).unwrap();
    let modes = [
        (fpgamap::start::AcqMode::Sample, "Sa"),
        (fpgamap::start::AcqMode::Peak, "Pk"),
        (fpgamap::start::AcqMode::HiRes, "HR"),
    ];
    for (ch2, chs) in [(true, "dual"), (false, "single")] {
        for (focused, fs_name) in [(false, "unfocused"), (true, "focused")] {
            for lp in [false, true] {
                for (m, mn) in modes {
                    let focus = if focused { Focus::Horizontal } else { Focus::Channel(0) };
                    let view = ui::main_screen::MainView {
                        acq_tag: acq_tag(m),
                        acq_lp: lp,
                        ..scope_view(Pill::Trig, "Trig", focus, ch2)
                    };
                    let img = render(|f| draw(f, &view));
                    let name =
                        format!("hor_{mn}_lp{}_{fs_name}_{chs}", if lp { "on" } else { "off" });
                    let p1 = dir.join(format!("{name}_1x.png"));
                    write_png(&img, &p1).unwrap();
                    println!("{}", p1.display());
                    let p4 = dir.join(format!("{name}_4x.png"));
                    write_png_scaled(&img, &p4, 4).unwrap();
                    println!("{}", p4.display());
                }
            }
        }
    }
}

/// `write_png` enlarged `k` times (nearest neighbour; the pixel grid stays visible).
fn write_png_scaled(frame: &Image, path: &Path, k: usize) -> std::io::Result<()> {
    let mut data = Vec::with_capacity(WIDTH * HEIGHT * k * k * 3);
    for y in 0..HEIGHT * k {
        for x in 0..WIDTH * k {
            let (sx, sy) = (x / k, y / k);
            let key = if (sx / 8 + sy / 8) % 2 == 0 { [24, 24, 24] } else { [40, 40, 40] };
            data.extend_from_slice(&code_rgb(frame.get(sx, sy), key));
        }
    }
    let mut enc = png::Encoder::new(
        BufWriter::new(fs::File::create(path)?),
        (WIDTH * k) as u32,
        (HEIGHT * k) as u32,
    );
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()?.write_image_data(&data)?;
    Ok(())
}

/// The reference screens (`ui::screens::ALL`), one `<name>.png` each into `dir`; the written paths are printed.
fn screens_render(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    for (name, draw) in ui::screens::ALL {
        let f = render(draw);
        let p = dir.join(format!("{name}.png"));
        write_png(&f, &p).unwrap();
        println!("{}", p.display());
    }
}

/// One option: the flag, the operands the usage line shows (`<name>` operands are required, the rest optional), how many
/// are required, and the run (operands after the flag -> exit code). The table `OPTIONS` is the only dispatch.
struct Opt {
    flag: &'static str,
    operands: &'static str,
    required: usize,
    run: fn(&[String]) -> i32,
}

/// A run that takes one output directory.
macro_rules! dir_opt {
    ($flag:expr, $f:path) => {
        Opt {
            flag: $flag,
            operands: "<out_dir>",
            required: 1,
            run: |a| {
                $f(Path::new(&a[0]));
                0
            },
        }
    };
}

const OPTIONS: [Opt; 15] = [
    dir_opt!("--product", product_render),
    // uirender --hor-tag <out_dir>: the HOR cell's acquisition tag, low-pass off / on x unfocused / focused x Sa / Pk / HR x
    // dual / single channel, as `<name>_1x.png` and `<name>_4x.png` (the 4x picture is the nearest-neighbour enlargement).
    dir_opt!("--hor-tag", hor_tag_render),
    // uirender --screens <out_dir>: the reference screens (`ui::screens::ALL`: key, palette, skeleton ..),
    // one `<name>.png` each.
    dir_opt!("--screens", screens_render),
    Opt {
        flag: "--frame",
        operands: "<dump.txt> <out.png>",
        required: 2,
        run: |a| frame_render(Path::new(&a[0]), Path::new(&a[1])),
    },
    Opt {
        flag: "--read-bar",
        operands: "<dump.txt>",
        required: 1,
        run: |a| read_bar::run(Path::new(&a[0])),
    },
    dir_opt!("--bar-dumps", bar_dumps_render),
    dir_opt!("--uic-dumps", uic_dumps::run),
    Opt {
        flag: "--shot",
        operands: "<dump.txt> <out.png>",
        required: 2,
        run: |a| shot_render(Path::new(&a[0]), Path::new(&a[1])),
    },
    // GEN screen check: uirender --gen <out_prefix> [KEY | GEN=<args>]... -> the GEN screen after the keys / console
    // GEN commands (in order) from the fw's power-up GenUi: <out_prefix>.png, <out_prefix>.565 (u16 LE RGB565 per pixel,
    // key pixels = 0) + the Gen setting. `GEN=SQU,1000,1000,0,HZ` = console `GEN SQU 1000 1000 0 HZ`, `GEN=OFF` = `GEN OFF`; every form of the fw console
    // GEN parser (console crate) is taken: `GEN=RAMP,1.5,1000,0,HZ,SYM=250`, `GEN=PULS,10,1000,DUTY=100,RISE=40,FALL=40`.
    // `GENUI=<GENUI? reply>` (one argument, the whole console reply line) = the page state the unit reads back
    // (selected row, alternate fields, window, digit cursors, output note), taken where it stands (put it after the GEN=).
    // `GENMOD=<GEN MOD? reply>` = the modulation settings the unit reads back (mode and the active mode's values, drawn in
    // the Mod rows), as the raw record the fw sends (`GENMOD=%GENMOD 1 2710 3e8 0`) or its text (`GENMOD=GEN MOD SWEEP stop 10000 time 1000 LIN`);
    // put it after the GEN= (the burst period is judged against the carrier).
    // `NOTE=<NOTE? reply>` = the note line the unit shows (the GEN limit notes "Max 2.500 Vpp at 50 Ohm".., the scope key note; `GENUI?` does
    // not carry them); drawn over the page as the fw does (red: the reply has no tone, the notes on the GEN page are refusals); `NOTE - -` = none.
    Opt {
        flag: "--gen",
        operands: "<out_prefix> [KEY | GEN=<args> | GENUI=<GENUI? reply> | GENMOD=<GEN MOD? record or text> | NOTE=<NOTE? reply>]...",
        required: 1,
        run: |a| {
            gen_render(&a[0], &a[1..]);
            0
        },
    },
    // Scope page check: uirender --scope <out_prefix> <SETUP? reply>... -> the scope page (menu closed, no overlay) from the
    // scope state the fw reads back with the console `SETUP?`, optionally followed by the `SETUP2?` reply (FFT view, REF slots, Mask, Invert / Hold /
    // Refresh; fixture defaults for what the replies do not carry) and the `SETUP3?` reply (the held states' detail). Each reply is ONE argument, in
    // either form: the raw record as the fw sends it (`%SETUP peak f 1 ..`, `%SETUP2 5eb ..`, `%SETUP3 5 12345 ..`, console reply/keys.rs) or the
    // text the PC decoder `rawrec` makes of it (`SETUP tb 15 ..`; the unit scripts feed that); both forms fill the same
    // `ScopeState` (`raw_record` turns a record into the text, one parser reads both). A cut record (`~` mark), a record with too few / too many
    // words or a word out of range prints `SCOPE error ..` and ends with 1. An argument `FOCUS <CH1|CH2|HOR|TRIG|CURSOR|FFT>` (the
    // console `FOCUS?` reply) draws that key focus (absent = the power-up CH1):
    // <out_prefix>.png, <out_prefix>.565 (u16 LE RGB565 per pixel; 0 = key pixels = the FPGA layers, and the `mode` + `status`
    // text slots = the trigger status and the battery / USB icon, which SETUP? does not read back).
    Opt {
        flag: "--scope",
        operands: "<out_prefix> <SETUP? reply>... [FOCUS <name>] [SET <name> <n>]... (one argument per reply: a text reply as the PC tools rebuild it (`SETUP tb ..`, a note's double space survives) or the raw record as the fw sends it (`%SETUP ..`, `%SETUP2 ..`, `%SETUP3 ..`); words are joined by single spaces)",
        required: 2,
        run: scope_run,
    },
    // DMM screen check: uirender --dmm <out_prefix> <hex byte>... [/ <hex byte>...]... -> the DMM screen after the raw
    // frame payloads in order (a lone "/" separates frames; each as the fw's DMM? console logs it, bytes after "f "),
    // from dmm::Session::new(): <out_prefix>.png (no slow PIX? dump). a frame sequence (a
    // measuring frame, then one that measures nothing) renders the page the fw shows after both.
    Opt {
        flag: "--dmm",
        operands: "<out_prefix> <hex byte>... [/ <hex byte>...]... [HOLD] [NOTE=<text>]",
        required: 1,
        run: |a| {
            dmm_render(&a[0], &a[1..]);
            0
        },
    },
    // The product screens of `fresh_screens()`
    // against the saved reference pictures `ref/fresh_check/*.png` per `ui::Code` pixel, no mask; diff PNGs into <out_dir>;
    // exit 0 = every screen equal.
    Opt {
        flag: "--fresh-check",
        operands: "<out_dir>",
        required: 1,
        run: |a| fresh_check(Path::new(&a[0])),
    },
    // Regenerate the `--fresh-check` reference pictures from today's product render (a deliberate look change).
    Opt { flag: "--fresh-ref", operands: "", required: 0, run: |_| fresh_ref() },
    // (30h review): the ui crate's layout rects / rows / columns as one JSON object on stdout
    // (`{"look": ..., "rects": {"module.item": [numbers]}}`), read by the unit checkers fresh_unit / d37_rows / uic_unit.
    Opt { flag: "--rects", operands: "", required: 0, run: |_| rects_json() },
    // uirender --model-bar <spec.txt>: the four tray cells of a spec drawn by ui::tray (the product's cell primitive), as a
    // `F <y> <320 hex codes>` dump on stdout; the host fakes of the unit scripts draw their menu bar with it.
    Opt {
        flag: "--model-bar",
        operands: "<spec.txt>",
        required: 1,
        run: |a| model_bar(Path::new(&a[0])),
    },
];

/// `--model-bar`: the spec has one line per cell, `title<TAB>value<TAB>selected<TAB>chevron` (`selected`, `chevron` = 0 / 1;
/// at most four lines, a missing or empty line is the empty cell). The cells are drawn through `ui::tray::ground` and
/// `ui::tray::cell` over an empty frame; the output is every row of the picture as `F <y> <hex digit per column>`.
fn model_bar(spec: &Path) -> i32 {
    let text = match fs::read_to_string(spec) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("model-bar: {}: {e}", spec.display());
            return 1;
        }
    };
    let mut cells: Vec<(String, String, bool, bool)> = Vec::new();
    for line in text.lines().take(4) {
        let f: Vec<&str> = line.split('\t').collect();
        let at = |i: usize| f.get(i).copied().unwrap_or("");
        cells.push((at(0).to_string(), at(1).to_string(), at(2) == "1", at(3) == "1"));
    }
    cells.resize(4, (String::new(), String::new(), false, false));
    let img = render(|b| {
        ui::tray::ground(b);
        for (k, (title, value, selected, chevron)) in cells.iter().enumerate() {
            ui::tray::cell(
                b,
                k as i32,
                &ui::tray::Item { title, value, selected: *selected, chevron: *chevron },
            );
        }
    });
    for y in 0..HEIGHT {
        let row: String = (0..WIDTH)
            .map(|x| char::from_digit(u32::from(img.get(x, y).value()), 16).unwrap_or('?'))
            .collect();
        println!("F {y:03} {row}");
    }
    0
}

/// `--rects`: `ui::rects::entries` as JSON (names are `module.item`, values integer lists; the key order is the emit order).
fn rects_json() -> i32 {
    let mut out = String::from("{\"rects\": {");
    let mut first = true;
    ui::rects::entries(&mut |name, v| {
        let nums: Vec<String> = v.iter().map(|n| n.to_string()).collect();
        out += &format!("{}\n  \"{}\": [{}]", if first { "" } else { "," }, name, nums.join(", "));
        first = false;
    });
    println!("{out}\n}}}}");
    0
}

fn main() {
    // A reader that closed stdout (`uirender --bar-dumps <dir> | head`) ends the run as the SIGPIPE does (status 141 in a shell), never as a success:
    // Rust starts a program with SIGPIPE ignored (a write then fails with EPIPE and `println!` panics), so the default action is put back.
    #[cfg(unix)]
    {
        extern "C" {
            fn signal(signum: i32, handler: usize) -> usize;
        }
        const SIGPIPE: i32 = 13; // Linux
        const SIG_DFL: usize = 0;
        // SAFETY: `signal` of the C library with a valid signal number and SIG_DFL, before any other thread exists.
        unsafe {
            signal(SIGPIPE, SIG_DFL);
        }
    }
    let args: Vec<String> = env::args().collect();
    if let Some(opt) = args.get(1).and_then(|a| OPTIONS.iter().find(|o| o.flag == a)) {
        let operands = &args[2..];
        if operands.len() < opt.required {
            eprintln!("usage: uirender {} {}", opt.flag, opt.operands);
            exit(2);
        }
        exit((opt.run)(operands));
    }
    // An option this binary does not know (stale build), or none: usage, never an output directory named after the argument.
    match args.get(1) {
        Some(a) => eprintln!("uirender: unknown option {a} (stale binary? rebuild in mcu/host)"),
        None => eprintln!("usage: uirender <option> <operands> (options: the OPTIONS table)"),
    }
    exit(2);
}

/// The DMM session after `--dmm` operands: frames of hex bytes separated by a lone "/", fed in order after `enter()`; a lone `HOLD` operand then presses
/// Run/Stop through `ui::dmm_screen::key` (the fw's own key path, so the HOLD chip, the frozen reading or the refusal note come from the ui code; the latch is
/// not in the chip's frames; the REL chip needs no operand: it is the frames' REL flag, `Session::rel_active`); a `NOTE=<text>` operand then sets the
/// session note line (the fw's `dmm_ui.note` of a log start / stop, `NOTE?` reads it back with the DMM page up, the unit check also decodes it from the screenshot).
fn dmm_session_after(operands: &[String]) -> dmm::Session {
    let mut d = dmm::Session::new();
    let _ = d.enter();
    let note = operands.iter().find_map(|t| t.strip_prefix("NOTE="));
    let hold = operands.iter().any(|t| t == "HOLD");
    let operands: Vec<String> =
        operands.iter().filter(|t| !t.starts_with("NOTE=") && *t != "HOLD").cloned().collect();
    for frame in operands.split(|t| t == "/").filter(|f| !f.is_empty()) {
        let p: Vec<u8> =
            frame.iter().map(|h| u8::from_str_radix(h, 16).expect("hex byte")).collect();
        let _ = d.frame(&p);
    }
    if hold {
        let _ = ui::dmm_screen::key(&mut d, ui::menu::Key::RunStop);
    }
    if let Some(n) = note {
        d.note = Box::leak(n.to_string().into_boxed_str());
    }
    d
}

fn dmm_render(prefix: &str, operands: &[String]) {
    let d = dmm_session_after(operands);
    let f = render(|b| ui::dmm_screen::draw(b, &ui::dmm_screen::view(&d)));
    write_png(&f, Path::new(&format!("{prefix}.png"))).unwrap();
    println!("{:?}", d.shown());
    // soft keys as drawn (c4: Input '-' outside voltage / current), one parseable line
    let labels: Vec<String> = ui::dmm_screen::soft_key_labels(&d)
        .iter()
        .map(|(n, v, on)| format!("{}={}{}", n, v, if *on { "*" } else { "" }))
        .collect();
    println!("KEYS {}", labels.join(" "));
}

/// `--product`: the product screens (scope plain, scope with the Measure bar + cursors + counter, About, GEN, DMM)
/// drawn from `ui::screen::Screen` values through `ui::screen::draw`.
fn product_render(dir: &Path) {
    use ui::menu::{Key, Menu, Setting, UserSettings};
    use ui::screen::{Overlay, Page, draw};
    fs::create_dir_all(dir).unwrap();
    let mut fx = ui::fixture::Fixture::default();
    // CH1 values for the Show = On / Stats / All panels (the panels of the other entries are Off)
    use fpgamap::measure::Value::{MilliHz, Ps, Uv};
    let run = |d: i64| {
        let mut a = [None; fpgamap::measure::Kind::COUNT];
        a[0] = Some(MilliHz((1_000_000 + 1000 * d) as u64));
        a[1] = Some(Ps((1_000_000_000 - 1000 * d) as u64));
        a[2] = Some(Uv(2_000_000 + 1000 * d));
        a[3] = Some(Uv(-1_000_000));
        a[4] = Some(Uv(1_000_000 + 1000 * d));
        a[5] = Some(Uv(2_000_000));
        a[6] = Some(Uv(50_000 + d));
        a[7] = Some(Uv(700_000));
        a[8] = Some(Ps(40_000_000));
        a[9] = (d != 2).then_some(Ps(42_000_000));
        a[10] = Some(Ps(500_000_000));
        a[11] = Some(Ps(500_000_000));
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
    stats_u.set_measures((1 << 0) | (1 << 1) | (1 << 5) | (1 << 6) | (1 << 7) | (1 << 9));
    all_u.set_measures(1);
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
        write_png(&f, &path).unwrap();
        println!("PRODUCT png {}", path.display());
    }
}

/// The FRAME? dump text of a rendered frame (the format the fw sends: F rows, empty span lines, end line); the one writer of
/// `--bar-dumps` and `--uic-dumps`.
fn frame_dump_text(img: &Image) -> String {
    use fpgamap::glass::frame_dump::{
        END_MAX, End, ROW_MAX, SPAN_LINES, SPAN_MAX, end_line, line_sum, row, span_line,
    };
    use fpgamap::spans::{EMPTY, SPAN_COLS};
    let (mut out, mut sum, mut buf, mut sp) =
        (String::new(), 0u32, [0u8; ROW_MAX], [0u8; SPAN_MAX]);
    for y in 0..HEIGHT {
        let n = row(&|x| img.get(x, y).value(), y, &mut buf);
        sum = sum.wrapping_add(line_sum(&buf[..n]));
        out.push_str(std::str::from_utf8(&buf[..n]).unwrap());
    }
    let spans = [[EMPTY; SPAN_COLS]; 2];
    for ch in 0..2 {
        for part in 0..SPAN_LINES {
            let n = span_line(&spans, ch, part, &mut sp);
            sum = sum.wrapping_add(line_sum(&sp[..n]));
            out.push_str(std::str::from_utf8(&sp[..n]).unwrap());
        }
    }
    let mut e = [0u8; END_MAX];
    let n = end_line(
        &End { rows: HEIGHT as u32, sum, progress: None, refs: 0, lanes_valid: true },
        &mut e,
    );
    out.push_str(std::str::from_utf8(&e[..n]).unwrap());
    out
}

/// `--bar-dumps`: FRAME? dumps (`bar_<scene>.txt`, the format the fw sends: F rows, empty span lines, end line) of product menu screens
/// for the tests of `--read-bar` (the menu-label script's `--selftest`); a PNG per dump too. each over the product
/// scope screen through `ui::screen::draw` (the fw draw_screen call), so the status cells above the open menu show as on the unit.
fn bar_dumps_render(dir: &Path) {
    use ui::menu::{Key, Setting};
    use ui::screen::{Overlay, Page, draw};
    fs::create_dir_all(dir).unwrap();
    let fx = ui::fixture::Fixture::default();
    let open = uic_dumps::menu_open;
    let scenes = [
        ("system_p1", open(&[Key::System], None)),
        ("system_p2", open(&[Key::System, Key::F4], None)),
        ("system_system", open(&[Key::System, Key::F2], None)),
        ("trigger_p1", open(&[Key::Trigger], None)),
        ("trigger_p2", open(&[Key::Trigger, Key::F4], None)),
        ("trigger_p4_holdoff", {
            // A time option with a micro unit ("200μs"); Edge re-packs page 4 to Holdoff alone
            let (m, mut u) = open(&[Key::Trigger, Key::F4, Key::F4, Key::F4], None);
            let t200us = (0..fpgamap::acq::TRIG_TIMES)
                .position(|i| fpgamap::acq::trig_time_ns(i) == 200_000)
                .unwrap();
            u.set(Setting::TriggerHoldoff, t200us as u8 + 1); // Holdoff index 0 = Off, then every Time option
            (m, u)
        }),
        ("save_file_wave3", open(&[Key::Save, Key::F3], Some((0, 2)))),
        ("save_file_image3", open(&[Key::Save, Key::F3], Some((1, 2)))),
        ("cursor", {
            let (m, mut u) = open(&[Key::Measure, Key::F2], None);
            u.set(Setting::CursorType, 1); // a cursor type shows the A / B / AB radios (selected one on the WHITE cell)
            (m, u)
        }),
        ("ch1", open(&[Key::Ch1], None)),
        ("measure", open(&[Key::Measure], None)),
    ];
    for (name, (m, u)) in &scenes {
        let s = fx.screen(Page::Scope, m, u, Overlay::None);
        let img = render(|b| draw(b, &s, false));
        let out = frame_dump_text(&img);
        let (txt, png) = (dir.join(format!("bar_{name}.txt")), dir.join(format!("bar_{name}.png")));
        fs::write(&txt, out).unwrap();
        write_png(&img, &png).unwrap();
        println!("{}", txt.display());
    }
}

/// `GEN=<args>` (comma separated, `OFF` = GEN OFF) as the console line `GEN <args with spaces>`: the fw console parser itself
/// (`console::Console`, every form of its `GEN` command: fractional Hz, `BITS<p>`, `SYM=` / `DUTY=` / `RISE=` / `FALL=`, same
/// ranges and refusals) and its `GenArgs::gen` mapping (the one the fw console_gen uses). `Ok(None)` = `GEN OFF`.
fn gen_of_args(args: &str) -> Result<Option<fpgamap::gen::Gen>, String> {
    use console::{Action, Console, DeviceCmd};
    let mut c = Console::new();
    let stat = |_: &mut console::Line| {};
    for b in format!("GEN {}", args.replace(',', " ")).bytes() {
        let _ = c.feed(b, &stat);
    }
    match c.feed(b'\n', &stat) {
        Action::Device(DeviceCmd::Gen(g)) => Ok(g.map(|g| g.gen())),
        _ => Err(format!(
            "GEN={args}: the console refuses it (GEN <SIN|SQU|RAMP|PULS|ARB0..15|FILE1..8|BITS<p>> <Hz> <mVpp> [<offset mV> [<ohm>|HZ]] [SYM=|DUTY=|RISE=|FALL=..] | OFF)"
        )),
    }
}

/// Console `GEN` command as the GEN screen takes it (`GenUi::take`: the screen shows what the console set); see `gen_of_args`.
fn gen_console(s: &mut ui::gen_screen::GenSettings, g: &mut ui::gen_screen::GenUi, args: &str) {
    let gen = gen_of_args(args).unwrap_or_else(|e| panic!("{e}"));
    g.take(s, gen.as_ref());
}

/// The console `GENUI?` reply (console reply/keys.rs gen_ui) as the state it printed.
fn genui_of_reply(reply: &str) -> Result<ui::gen_screen::GenUiState, String> {
    let bad = |what: &str| format!("GENUI reply {reply:?}: {what}");
    let r = reply.trim_end().strip_prefix("GENUI ").ok_or_else(|| bad("no GENUI word"))?;
    let (head, note) = r.split_once(" nt ").ok_or_else(|| bad("no nt"))?;
    let w: Vec<&str> = head.split(' ').collect();
    let [ks, sel, ka, alt, kc, sc, kd, dg, kmd, md] = w[..] else { return Err(bad("word count")) };
    if [ks, ka, kc, kd, kmd] != ["sel", "alt", "sc", "dg", "md"] {
        return Err(bad("field names"));
    }
    let num = |t: &str, what: &str| t.parse::<u8>().map_err(|_| bad(what));
    let mut digit = [0i8; fpgamap::gen_settings::FIELDS];
    let ds: Vec<&str> = dg.split(',').collect();
    if ds.len() != digit.len() {
        return Err(bad("dg count"));
    }
    for (d, t) in digit.iter_mut().zip(ds) {
        *d = t.parse().map_err(|_| bad("dg"))?;
    }
    let mut mdig = [0u8; 4];
    let ms: Vec<&str> = md.split(',').collect();
    if ms.len() != 4 {
        return Err(bad("md count"));
    }
    for (m, t) in mdig.iter_mut().zip(ms) {
        *m = u8::from_str_radix(t, 16).map_err(|_| bad("md"))?;
    }
    // `Box::leak`: the GenUi holds a `&'static str` note (a host tool run, a few bytes)
    let note: &'static str =
        if note == "-" { "" } else { Box::leak(note.to_string().into_boxed_str()) };
    Ok(ui::gen_screen::GenUiState {
        sel: num(sel, "sel")?,
        alt: num(alt, "alt")?,
        scroll: num(sc, "sc")?,
        digit,
        mdig,
        note,
    })
}

/// The console `GEN MOD?` reply (console reply/device.rs gen_mod: the record `%GENMOD <mode> <hex words>` as the fw sends it, or its text
/// `GEN MOD <mode> ..` as the PC tools rebuild it, `raw_record`) as the `GEN MOD <mode>..` set command it reads back
/// (`GEN MOD SWEEP stop 5000 time 2500 LOG` = `GEN MOD SWEEP 5000 2500 LOG`), parsed by the fw console parser itself.
fn genmod_of_reply(reply: &str) -> Result<console::GenModCmd, String> {
    use console::{Action, Console, DeviceCmd};
    let bad = |what: &str| format!("GENMOD reply {reply:?}: {what}");
    let text = raw_record::text_of_operand(reply).map_err(|e| format!("GENMOD reply: {e}"))?;
    let reply = text.as_str();
    let w: Vec<&str> = reply.split_whitespace().collect();
    let [g, m, mode, rest @ ..] = &w[..] else { return Err(bad("word count")) };
    if [*g, *m] != ["GEN", "MOD"] {
        return Err(bad("not a GEN MOD? reply"));
    }
    // `<key> <value>` pairs (stop/time, depth/rate, dev/rate, cycles/period); a sweep's LIN|LOG stands alone: keep the values
    let mut vals: Vec<&str> = rest.iter().skip(1).step_by(2).copied().collect();
    if *mode == "SWEEP" {
        vals.extend(rest.get(4).copied());
    }
    let args = vals.join(" ");
    let line =
        if *mode == "OFF" { "GEN MOD OFF".to_string() } else { format!("GEN MOD {mode} {args}") };
    let mut c = Console::new();
    let stat = |_: &mut console::Line| {};
    for b in line.bytes() {
        let _ = c.feed(b, &stat);
    }
    match c.feed(b'\n', &stat) {
        Action::Device(DeviceCmd::GenMod(Some(cmd))) => Ok(cmd),
        _ => Err(bad(&format!("the console refuses {line:?}"))),
    }
}

/// The console `NOTE?` reply (console reply/keys.rs note: `NOTE <tag|-> <text|->`) as the note slot it printed; None = no note.
/// The reply has no tone: the notes on the GEN page are refusals (limit notes, scope key note), white hints.
fn note_of_reply(reply: &str) -> Result<Option<ui::note::Note>, String> {
    let bad = |what: &str| format!("NOTE reply {reply:?}: {what}");
    let r = reply.trim_end().strip_prefix("NOTE ").ok_or_else(|| bad("no NOTE word"))?;
    let (_tag, text) = r.split_once(' ').ok_or_else(|| bad("no text field"))?;
    Ok((text != "-").then(|| ui::note::Note::showing(text, ui::note::Tone::Hint)))
}

/// The read-back modulation on the GEN settings: the fw's own mapping (`GenModCmd::apply`), then the burst period as
/// the unit holds it (the reply is what it holds; re-clamping against the carrier here would redraw a value the unit does not show).
fn apply_genmod(s: &mut ui::gen_screen::GenSettings, cmd: console::GenModCmd) {
    let f = s.f_uhz();
    cmd.apply(&mut s.modulation, f);
    if let console::GenModCmd::Burst { period_us: Some(us), .. } = cmd {
        // the lower limit at the highest carrier (MAX_UHZ) is at or below the unit's own one, so the held value passes unchanged
        s.modulation.set_burst_period_us(i64::from(us), fpgamap::gen::MAX_UHZ);
    }
}

/// The console `FOCUS?` reply (console reply/keys.rs focus; names of fw pass/keys.rs focus_query).
fn focus_of_reply(reply: &str) -> Result<Focus, String> {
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

/// GEN screen check helper: the GEN screen after `keys` (Key names as on the console; `GEN=<args>` = a console GEN
/// command, see `gen_console`; `GENUI=<reply>` = the read-back page state, see `genui_of_reply`; `GENMOD=<reply>`, see `genmod_of_reply`; `NOTE=<reply>` = the note line, see `note_of_reply`) from `GenUi::new()`.
fn gen_render(prefix: &str, keys: &[String]) {
    let (mut s, mut g) = (ui::gen_screen::GenSettings::new(), ui::gen_screen::GenUi::new());
    let mut note = None;
    for k in keys {
        if let Some(args) = k.strip_prefix("GEN=") {
            gen_console(&mut s, &mut g, args);
            continue;
        }
        if let Some(reply) = k.strip_prefix("GENUI=") {
            g.set_state(&genui_of_reply(reply).unwrap_or_else(|e| panic!("{e}")));
            continue;
        }
        if let Some(reply) = k.strip_prefix("GENMOD=") {
            apply_genmod(&mut s, genmod_of_reply(reply).unwrap_or_else(|e| panic!("{e}")));
            continue;
        }
        if let Some(reply) = k.strip_prefix("NOTE=") {
            note = note_of_reply(reply).unwrap_or_else(|e| panic!("{e}"));
            continue;
        }
        let key =
            ui::menu::Key::from_name(k.as_bytes()).unwrap_or_else(|| panic!("unknown key {k}"));
        let _ = g.key(&mut s, key);
    }
    let f = render(|b| {
        ui::gen_screen::draw(b, &ui::gen_screen::view(&s, &g));
        if let Some(n) = &note {
            n.draw(b);
        }
    });
    write_png(&f, Path::new(&format!("{prefix}.png"))).unwrap();
    let mut raw = Vec::with_capacity(WIDTH * HEIGHT * 2);
    let mut keyed = 0;
    // The USB plug + battery are live power state no GEN read-back carries (USB
    // plug on external power = 107 px): 0 in the .565 like the key pixels
    let (p0, p1, q0, q1) = ui::main_screen::POWER_ICONS;
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let in_power = (p0..=p1).contains(&(x as i32)) && (q0..=q1).contains(&(y as i32));
            let w = if in_power {
                0
            } else {
                code_rgb565(f.get(x, y)).unwrap_or_else(|| {
                    keyed += 1;
                    0
                })
            };
            raw.extend_from_slice(&w.to_le_bytes());
        }
    }
    fs::write(format!("{prefix}.565"), raw).unwrap();
    println!("GEN on={} keyed={} {:?}", s.on, keyed, s.gen());
}

/// What `setup_of_reply` read: the shown setup, the run flag, the user settings, the decode job's idle reason and the cursor lines.
struct ScopeState {
    setup: fpgamap::start::Setup,
    running: bool,
    user: ui::menu::UserSettings,
    idle: Option<fpgamap::decode_job::Idle>,
    cursors: ui::cursor::Cursors,
    /// (the `SETUP2?` reply, absent = the power-up defaults): the FFT view, the REF slots, Hold = Mask running.
    fft: Option<fpgamap::fft::Fft>,
    refs: ui::refs::RefShown,
    mask: bool,
    /// (the `mres` / `pk` / `ln1` `ln2` / `cf` fields of the `SETUP2?` reply, required: the fw always prints them): the Mask readout
    /// (failed, tested), the FFT run's peak and each CH1+CH2 lane's peak, the counter (channel it measured, mHz).
    mask_counts: Option<(u32, u32)>,
    fft_peak: Option<((u16, i16), bool)>,
    fft_lanes: [Option<(u16, i16)>; 2],
    counter: (usize, Option<u64>),
    /// (`ui <menu> <list> <seg> <overlay> <selfcal> <note>` of the `SETUP2?` reply, absent = all closed): what the fw draws and this render does not.
    held: Vec<&'static str>,
    /// (the `SETUP3?` reply, which a caller reads only while a `ui` flag is up, else absent): the detail of the held states, drawn through the ui crate.
    ui3: Option<Ui3>,
}

/// (serial, firmware, image id, v3 (map_rev, build), turned-on ms) of the `SETUP3?` About panel.
type AboutNote = (String, String, u16, Option<(u16, u16)>, u64);

/// The `SETUP3?` reply (console reply/keys.rs setup3) as numbers and text; `serial` / `firmware` are owned here, drawn as `ui::about::About`.
struct Ui3 {
    path: [u8; 6],
    on_ms: u64,
    upgrade: ui::menu::UpgradeState,
    seg: ui::menu::SegShown,
    about: Option<AboutNote>,
    image: Option<ui::fpga_image::ImageNote>,
    /// (error tone, text).
    note: Option<(bool, String)>,
    /// The slot whose confirm prompt is up, the item-box note (act, text); None = none.
    armed: Option<u8>,
    item_note: Option<(ui::menu::Act, String)>,
}

/// The quoted text at the start of `s` (`"` and `\` escaped by a backslash, written by the fw's `quoted`) and the rest after the closing quote.
fn take_quoted(s: &str) -> Option<(String, &str)> {
    let mut chars = s.strip_prefix('"')?.char_indices();
    let mut out = String::new();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => return Some((out, &s[i + 2..])),
            '\\' => out.push(chars.next()?.1),
            c => out.push(c),
        }
    }
    None
}

/// Parse `SETUP3 mp .. on .. up .. sg .. ab .. im .. nt ..` (`raw` = from the word SETUP3 on; the note text is the quoted text after ` nt <tone> `, spaces as written: `--scope` takes the reply as ONE argument, several arguments are joined by single spaces).
fn setup3_of_reply(raw: &str) -> Result<Ui3, String> {
    let bad = |k: &str| format!("SETUP3? reply: bad {k} in {raw:?}");
    let (head, tail) = raw.split_once(" nt ").ok_or_else(|| bad("nt"))?;
    let w: Vec<&str> = head.split_whitespace().collect();
    let n = |k: usize| -> Result<u64, String> {
        w.get(k)
            .and_then(|v| v.parse().ok())
            .ok_or_else(|| bad(w.get(k.wrapping_sub(1)).copied().unwrap_or("end")))
    };
    let mut i = 1;
    let (mut path, mut on_ms, mut upgrade, mut seg, mut about, mut image) = (
        [0u8; 6],
        0,
        0,
        ui::menu::SegShown { count: 1, max: 1, held: false, finished: 0, k: 0, ts_clocks: 0 },
        None,
        None,
    );
    while i < w.len() {
        let key = w[i];
        match key {
            "mp" => {
                for (k, p) in path.iter_mut().enumerate() {
                    *p = u8::try_from(n(i + 1 + k)?).map_err(|_| bad(key))?;
                }
                i += 7;
            }
            "on" => {
                on_ms = n(i + 1)?;
                i += 2;
            }
            "up" => {
                upgrade = n(i + 1)?;
                i += 2;
            }
            "sg" => {
                seg = ui::menu::SegShown {
                    count: n(i + 1)? as u8,
                    max: n(i + 2)? as u8,
                    held: n(i + 3)? == 1,
                    finished: n(i + 4)? as u8,
                    k: n(i + 5)? as u8,
                    ts_clocks: n(i + 6)?,
                };
                i += 7;
            }
            "ab" | "im" if w.get(i + 1) == Some(&"-") => i += 2,
            "ab" => {
                let (v3, used) = if w.get(i + 4) == Some(&"-") {
                    (None, 1)
                } else {
                    (Some((n(i + 4)? as u16, n(i + 5)? as u16)), 2)
                };
                about = Some((
                    w.get(i + 1).ok_or_else(|| bad(key))?.to_string(),
                    w.get(i + 2).ok_or_else(|| bad(key))?.to_string(),
                    n(i + 3)? as u16,
                    v3,
                    n(i + 4 + used)?,
                ));
                i += 4 + used + 1;
            }
            "im" => {
                // the image kind read ends the field: `-` = not read; a reply of an older fw ends after the expected map_rev
                let (kind, used) = match w.get(i + 7) {
                    None => (None, 7),
                    Some(&"-") => (None, 8),
                    Some(_) => (Some(n(i + 7)? as u16), 8),
                };
                image = Some(ui::fpga_image::ImageNote {
                    missing: n(i + 1)? == 1,
                    ready: n(i + 2)? as u16,
                    id: n(i + 3)? as u16,
                    map_rev: n(i + 4)? as u16,
                    expect: (n(i + 5)? as u16, n(i + 6)? as u16),
                    kind,
                });
                i += used;
            }
            _ => return Err(bad(key)),
        }
    }
    let upgrade = [
        ui::menu::UpgradeState::Idle,
        ui::menu::UpgradeState::Armed,
        ui::menu::UpgradeState::Error,
    ]
    .get(upgrade as usize)
    .copied()
    .ok_or_else(|| bad("up"))?;
    // `nt -|<tone> "<text>"`, then `ar -|<slot>` and `bx -|<act> "<text>"`, both required
    let tail = tail.trim();
    let (note, rest) = match tail.strip_prefix('-') {
        Some(rest) => (None, rest),
        None => {
            let (tone, q) = tail.split_once(' ').ok_or_else(|| bad("nt"))?;
            let (text, rest) = take_quoted(q).ok_or_else(|| bad("nt"))?;
            (Some((tone == "1", text)), rest)
        }
    };
    let mut armed = None;
    let mut item_note = None;
    let mut rest = rest.trim();
    let mut seen = (false, false);
    while !rest.is_empty() {
        let (key, after) = rest.split_once(' ').ok_or_else(|| bad("ar/bx"))?;
        let (val, after) = after.split_once(' ').unwrap_or((after, ""));
        match (key, val) {
            ("ar", "-") | ("bx", "-") => {
                seen = (seen.0 || key == "ar", seen.1 || key == "bx");
                rest = after.trim();
            }
            ("ar", n) => {
                armed = Some(n.parse::<u8>().map_err(|_| bad("ar"))?);
                seen.0 = true;
                rest = after.trim();
            }
            ("bx", n) => {
                let act = n
                    .parse::<u8>()
                    .ok()
                    .and_then(ui::menu::Act::from_code)
                    .ok_or_else(|| bad("bx"))?;
                let (text, r) = take_quoted(after.trim()).ok_or_else(|| bad("bx"))?;
                item_note = Some((act, text));
                seen.1 = true;
                rest = r.trim();
            }
            _ => return Err(bad(key)),
        }
    }
    if seen != (true, true) {
        return Err(bad(if seen.0 { "bx" } else { "ar" }));
    }
    Ok(Ui3 { path, on_ms, upgrade, seg, about, image, note, armed, item_note })
}

/// `SETUP?` reply text (`reply::setup`: `SETUP tb <n> running <bool> sweep <Auto|Normal|Single> trig <1|2> lv <px> ch1 <on|off> r<range> p<pos> ch2 ..`,
/// then the setup's `depth <Depth> hpos <ps> slope <Rising|Falling> xy <0|1> mode <Sample|Peak|HiRes>`, the `SetupMore` fields `tac <0|1> math <n>`, the
/// setup's `cpl1 <Dc|Ac|Gnd> cpl2 ..` and `SetupMore` `probe1 <1|10> probe2 ..`, then the overlay fields `dec <u16> why <-|off|hold|nosetup|peak|inputoff> show <0..3> meas <mask> msrc <n> cnt <0|1>
/// cur <type> <active> <rowA> <rowB> <colA> <colB> trend <0|1> seg <n>`) into the setup and the user settings the screen shows: the fw draws `shown` = the user setup (`SetupQuery` prints
/// it) with the user settings' Trigger Coupling / Probe / Math; a field the reply lacks stays at the default, except the `SETUP2?` keyword fields `mres` `pk` `ln1` `ln2` `cf` (an error).
/// Returns the `ScopeState`.
fn setup_of_reply(text: &str) -> Result<ScopeState, String> {
    use fpgamap::{
        acq::{Depth, Slope, Sweep},
        fe::Coupling,
        start::{AcqMode, Setup},
    };
    use ui::menu::{Setting, UserSettings};
    // the `SETUP3?` reply may follow the `SETUP2?` one
    let (text, ui3) = match text.find("SETUP3 ") {
        Some(p) => (&text[..p], Some(setup3_of_reply(&text[p..])?)),
        None => (text, None),
    };
    let mut w: Vec<&str> = text.split_whitespace().collect();
    // the `SETUP2?` reply may follow (`SETUP2 fft .. mask <0|1> inv <c1> <c2> hold <n> rfr <n> ui <menu> <list> <seg> <overlay> <selfcal> <note>`, console reply/keys.rs setup2)
    let tail = w.iter().position(|k| *k == "SETUP2").map(|p| w.split_off(p)).unwrap_or_default();
    if w.first() != Some(&"SETUP") {
        return Err(format!("not a SETUP? reply: {text:?}"));
    }
    let mut s = Setup::default();
    let mut user = UserSettings::new();
    let mut running = None;
    let mut idle = None;
    let mut cursors = ui::cursor::Cursors::default();
    let mut i = 1;
    let bad = |k: &str| format!("SETUP? reply: bad {k} in {text:?}");
    let coupling = |v: &str| {
        [Coupling::Dc, Coupling::Ac, Coupling::Gnd].into_iter().find(|c| format!("{c:?}") == v)
    };
    while i < w.len() {
        let (key, val) = (w[i], *w.get(i + 1).ok_or_else(|| bad(w[i]))?);
        i += 2;
        match key {
            "tb" => s.tb = val.parse().map_err(|_| bad(key))?,
            "running" => running = Some(val == "true"),
            "sweep" => {
                s.sweep = match val {
                    "Auto" => Sweep::Auto,
                    "Normal" => Sweep::Normal,
                    "Single" => Sweep::Single,
                    _ => return Err(bad(key)),
                }
            }
            "trig" => s.trig_source = val.parse::<u8>().map_err(|_| bad(key))?.wrapping_sub(1),
            "lv" => s.trig_level_px = val.parse().map_err(|_| bad(key))?,
            "ch1" | "ch2" => {
                let c = &mut s.ch[usize::from(key == "ch2")];
                c.on = val == "on";
                let (r, p) = (
                    w.get(i).and_then(|r| r.strip_prefix('r')),
                    w.get(i + 1).and_then(|p| p.strip_prefix('p')),
                );
                c.range = r.and_then(|r| r.parse().ok()).ok_or_else(|| bad(key))?;
                c.pos = p.and_then(|p| p.parse().ok()).ok_or_else(|| bad(key))?;
                i += 2;
            }
            "depth" => {
                s.depth = Depth::ALL
                    .into_iter()
                    .find(|d| format!("{d:?}") == val)
                    .ok_or_else(|| bad(key))?;
            }
            "hpos" => s.h_pos_ps = val.parse().map_err(|_| bad(key))?,
            "slope" => {
                s.slope = match val {
                    "Rising" => Slope::Rising,
                    "Falling" => Slope::Falling,
                    _ => return Err(bad(key)),
                }
            }
            "xy" => s.xy = val == "1",
            "mode" => {
                s.mode = [AcqMode::Sample, AcqMode::Peak, AcqMode::HiRes]
                    .into_iter()
                    .find(|m| format!("{m:?}") == val)
                    .ok_or_else(|| bad(key))?;
            }
            "tac" => user.set(Setting::TriggerCoupling, u8::from(val == "1")),
            "math" => user.set_math(val.parse().map_err(|_| bad(key))?),
            "cpl1" | "cpl2" => {
                s.ch[usize::from(key == "cpl2")].coupling =
                    coupling(val).ok_or_else(|| bad(key))?;
            }
            "probe1" | "probe2" => {
                let p = match val {
                    "1" => 0,
                    "10" => 1,
                    _ => return Err(bad(key)),
                };
                user.set(if key == "probe1" { Setting::Ch1Probe } else { Setting::Ch2Probe }, p);
            }
            "dec" => {
                let word = val.parse().map_err(|_| bad(key))?;
                user.set_decode(fpgamap::decode_menu::DecodeOptions::unpack(word));
            }
            "why" => {
                use fpgamap::decode_job::Idle;
                idle = match val {
                    "-" => None,
                    "off" => Some(Idle::Off),
                    "hold" => Some(Idle::LoopHold),
                    "nosetup" => Some(Idle::NoSetup),
                    "peak" => Some(Idle::Peak),
                    "inputoff" => Some(Idle::InputOff),
                    _ => return Err(bad(key)),
                }
            }
            "show" => user.set_show(val.parse().map_err(|_| bad(key))?),
            "meas" => user.set_measures(val.parse().map_err(|_| bad(key))?),
            "msrc" => user.set(Setting::MeasureSource, val.parse().map_err(|_| bad(key))?),
            "cnt" => user.set(Setting::Counter, u8::from(val == "1")),
            "cur" => {
                // `cur <type> <active> <rowA> <rowB> <colA> <colB>`
                let n: Vec<Option<i32>> =
                    (0..5).map(|k| w.get(i + k).and_then(|v| v.parse().ok())).collect();
                let n: Option<Vec<i32>> = n.into_iter().collect();
                let n = n.ok_or_else(|| bad(key))?;
                user.set(Setting::CursorType, val.parse().map_err(|_| bad(key))?);
                user.set(Setting::CursorActive, n[0] as u8);
                cursors = ui::cursor::Cursors { rows: [n[1], n[2]], cols: [n[3], n[4]] };
                i += 5;
            }
            "trend" => user.set_trend(val == "1"),
            "seg" => user.set_seg_choice(val.parse().map_err(|_| bad(key))?),
            _ => return Err(bad(key)),
        }
    }
    if s.trig_source > 1 {
        return Err(bad("trig"));
    }
    let (mut fft, mut refs, mut mask) = (None, ui::refs::RefShown::new(), false);
    let (mut mask_counts, mut fft_peak, mut counter) = (None, None, None);
    let mut lanes = [None; 2];
    let mut lane_seen = [false; 2];
    let mut held: Vec<&'static str> = Vec::new();
    let bad2 = |k: &str| format!("SETUP2? reply: bad {k} in {text:?}");
    let num = |k: usize| -> Result<u32, String> {
        tail.get(k)
            .and_then(|v| v.parse().ok())
            .ok_or_else(|| bad2(tail.get(k - 1).copied().unwrap_or("end")))
    };
    let mut i = 1;
    while i < tail.len() {
        let key = tail[i];
        match key {
            "fft" if tail.get(i + 1) == Some(&"off") => i += 2,
            "fft" if tail.get(i + 1) == Some(&"on") => {
                use fpgamap::fft::{Fft, Source, Window};
                fft = Some(Fft {
                    on: true,
                    source: Source::Ch1.with_option(num(i + 2)? as u8),
                    window: [Window::Rect, Window::Hann, Window::FlatTop]
                        .get(num(i + 3)? as usize)
                        .copied()
                        .ok_or_else(|| bad2(key))?,
                    size: fpgamap::fft::Size::from_code(num(i + 4)? as u8)
                        .ok_or_else(|| bad2(key))?,
                    zoom: num(i + 5)? as u8,
                    start_bin: num(i + 6)? as u16,
                    ..Default::default()
                });
                i += 7;
            }
            "r1" | "r2" | "r3" | "r4" | "miss" if tail.get(i + 1) == Some(&"-") => i += 2,
            "r1" | "r2" | "r3" | "r4" => {
                let info = fpgamap::refwave::Info {
                    source: num(i + 1)? as u8,
                    range: num(i + 2)? as u8,
                    tb: num(i + 3)? as u8,
                    probe: num(i + 4)? as u8,
                };
                let slot = (key.as_bytes()[1] - b'1') as usize; // the fw's shown state (no REF words drawn here)
                (refs.mask, refs.info[slot]) = (refs.mask | 1 << slot, Some(info));
                i += 5;
            }
            "miss" => {
                use ui::refs::Missing;
                let why = [
                    Missing::Empty,
                    Missing::NoDrive,
                    Missing::UsbBusy,
                    Missing::ReadError,
                    Missing::NoLayer,
                    Missing::OtherFormat,
                    Missing::Lost,
                    Missing::DriveError,
                    Missing::DriveFull,
                    Missing::BadFile,
                ]
                .into_iter()
                .find(|m| {
                    Some(format!("{m:?}").as_str()) == tail.get(i + 2).map(|v| v.trim_matches('"'))
                })
                .ok_or_else(|| bad2(key))?;
                refs.missing = Some(((num(i + 1)? as usize % fpgamap::refwave::SLOTS) as u8, why));
                i += 3;
            }
            "mask" => {
                mask = num(i + 1)? == 1;
                i += 2;
            }
            "inv" => {
                for (c, ch) in s.ch.iter_mut().enumerate() {
                    user.set_invert(c, num(i + 1 + c)? == 1);
                    ch.invert = num(i + 1 + c)? == 1;
                }
                i += 3;
            }
            "ui" => {
                let flag = |k: usize,
                            name: &'static str,
                            held: &mut Vec<&'static str>|
                 -> Result<(), String> {
                    match num(i + 1 + k)? {
                        0 => {}
                        1 => held.push(name),
                        _ => return Err(bad2(key)),
                    }
                    Ok(())
                };
                flag(0, "menu", &mut held)?;
                flag(1, "list", &mut held)?;
                flag(2, "seg", &mut held)?;
                match num(i + 4)? {
                    0 => {}
                    1 => held.push("about"),
                    2 => held.push("image"),
                    _ => return Err(bad2(key)),
                }
                flag(4, "selfcal", &mut held)?;
                flag(5, "note", &mut held)?;
                i += 7;
            }
            "mres" if tail.get(i + 1) == Some(&"-") => {
                mask_counts = Some(None);
                i += 2;
            }
            "mres" => {
                mask_counts = Some(Some((num(i + 1)?, num(i + 2)?)));
                i += 3;
            }
            "pk" if tail.get(i + 1) == Some(&"-") => {
                fft_peak = Some(None);
                i += 2;
            }
            "pk" => {
                fft_peak = Some(Some((
                    (
                        num(i + 1)? as u16,
                        tail.get(i + 2).and_then(|v| v.parse().ok()).ok_or_else(|| bad2(key))?,
                    ),
                    num(i + 3)? == 1,
                )));
                i += 4;
            }
            "ln1" | "ln2" => {
                let lane = (key.as_bytes()[2] - b'1') as usize;
                if tail.get(i + 1) == Some(&"-") {
                    lanes[lane] = None;
                    i += 2;
                } else {
                    lanes[lane] = Some((
                        num(i + 1)? as u16,
                        tail.get(i + 2).and_then(|v| v.parse().ok()).ok_or_else(|| bad2(key))?,
                    ));
                    i += 3;
                }
                lane_seen[lane] = true;
            }
            "cf" => {
                let hz = if tail.get(i + 2) == Some(&"-") {
                    None
                } else {
                    Some(tail.get(i + 2).and_then(|v| v.parse().ok()).ok_or_else(|| bad2(key))?)
                };
                counter = Some((num(i + 1)? as usize, hz));
                i += 3;
            }
            "hold" => {
                user.set_hold(num(i + 1)? as u8);
                i += 2;
            }
            "rfr" => {
                user.set(Setting::Refresh, num(i + 1)? as u8);
                i += 2;
            }
            _ => return Err(bad2(key)),
        }
    }
    // the keyword fields of the `SETUP2?` reply are required (a reply without them is no unit's: the fw prints them all)
    let mask_counts = mask_counts.ok_or_else(|| bad2("mres"))?;
    let fft_peak = fft_peak.ok_or_else(|| bad2("pk"))?;
    if lane_seen != [true; 2] {
        return Err(bad2(if lane_seen[0] { "ln2" } else { "ln1" }));
    }
    let counter = counter.ok_or_else(|| bad2("cf"))?;
    Ok(ScopeState {
        setup: s,
        running: running.ok_or_else(|| bad("running"))?,
        user,
        idle,
        cursors,
        fft,
        refs,
        mask,
        mask_counts,
        fft_peak,
        fft_lanes: lanes,
        counter,
        held,
        ui3,
    })
}

/// `SET <name> <n>` operand of `--scope`: a menu setting the `SETUP?` reply does not carry (the trigger Mode and the Time option of the Trigger menu: the unit answers the
/// Mode to `:TRIGger:TYPE?`, the Time option only by the cell text). Only the names a unit script reads back another way are accepted.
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

/// `--scope` operands: the reply operands (text or `%` records, `raw_record`) are joined into the text `setup_of_reply` parses, `FOCUS` and `SET` operands apart.
fn scope_run(a: &[String]) -> i32 {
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
    let setup = match setup
        .iter()
        .map(|r| raw_record::text_of_operand(r))
        .collect::<Result<Vec<_>, String>>()
    {
        Ok(v) => v.join(" "),
        Err(e) => {
            println!("SCOPE error {e}");
            return 1;
        }
    };
    scope_render(&a[0], &setup, focus, &sets)
}

/// `--scope`: the scope page of the `SETUP?` state through `ui::screen::draw` (the fw's draw_screen call; `ui::fixture::Fixture` holds the
/// fw's power-up values for the rest). Mask file as documented at the option; prints `SCOPE keyed=<n> masked=<n> running=<bool> held=<-|menu,list,seg,about,image,selfcal,note,confirm>` (held: the fw state this closed render does not draw).
fn scope_render(
    prefix: &str,
    reply: &str,
    focus: Option<fpgamap::focus::Focus>,
    sets: &[(ui::menu::Setting, u8)],
) -> i32 {
    use ui::screen::{Overlay, Page, draw};
    let ScopeState {
        setup,
        running,
        mut user,
        idle,
        cursors,
        fft,
        refs,
        mask,
        mask_counts,
        fft_peak,
        fft_lanes,
        counter,
        mut held,
        ui3,
    } = match setup_of_reply(reply) {
        Ok(v) => v,
        Err(e) => {
            println!("SCOPE error {e}");
            return 1;
        }
    };
    // A `ui` flag of the `SETUP2?` reply that is up has its detail in the `SETUP3?` reply (the fw prints it only then, every caller reads it
    // only then): a reply with a flag up and no SETUP3 is no readout of the unit
    if !held.is_empty() && ui3.is_none() {
        println!(
            "SCOPE error the SETUP2? ui flags {} are up but the reply has no SETUP3 (the SETUP3? reply of the held states)",
            held.join(",")
        );
        return 1;
    }
    // The `SET <name> <n>` operands = menu settings the SETUP? reply does not carry, read back by the caller another way
    for (setting, v) in sets {
        user.set(*setting, *v);
    }
    let fx = ui::fixture::Fixture { shown: setup, cursors, ..Default::default() };
    // The held states drawn from the `SETUP3?` detail through the ui crate's own draw code (Menu::from_path_code replays the keys that open
    // the path; the About / image panels, the Self-cal note of the Upgrade-box and the note line are the fw's inputs of `ui::screen::draw`); a state whose detail
    // the SETUP3 reply itself lacks (its field is `-`) stays in `held`
    let mut menu = ui::menu::Menu::new();
    let mut note = ui::note::Note::new();
    let mut about = None;
    let mut image = None;
    if let Some(d) = &ui3 {
        let fft_opts = ui::screen::fft_items(fft);
        let open = held.contains(&"menu") || held.contains(&"list");
        if open {
            match ui::menu::Menu::from_path_code(d.path, &user, fft_opts, held.contains(&"list")) {
                Some(m) if m.is_open() => {
                    menu = m;
                    held.retain(|h| *h != "menu" && *h != "list");
                }
                _ => {}
            }
        }
        menu.set_inputs(
            menu.inputs().with_segments(d.seg).with_on_ms(d.on_ms).with_upgrade(d.upgrade),
        );
        held.retain(|h| *h != "seg"); // `draw` takes the readout from `Menu::segments`
        // The armed confirm prompt ("Again?") is the state the keys leave: the press of the armed slot on the replayed path (an unarmable slot,
        // e.g. a menu the path does not open, is `confirm` in `held`); the item-box note is set after it (the press clears none, the fw sets it later)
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
        // the item-box note of any act (the Upgrade box "ERR", the Hold box "Normal", the Save box results, the Self-cal "Running") is `Menu::note_shown` of the fw;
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
        if held.contains(&"about") {
            if let Some((serial, fw, id, v3, ms)) = &d.about {
                about = Some((serial.clone(), fw.clone(), *id, *v3, *ms));
                held.retain(|h| *h != "about");
            }
        }
        if held.contains(&"image") {
            image = d.image;
            held.retain(|h| image.is_none() || *h != "image");
        }
        if held.contains(&"note") {
            if let Some((error, text)) = &d.note {
                // the wire carries only "error" (fw console keys.rs NOTE? field): a hint reads as info, the same white ink
                note = ui::note::Note::showing(
                    text,
                    if *error { ui::note::Tone::Error } else { ui::note::Tone::Info },
                );
                held.retain(|h| *h != "note");
            }
        }
    }
    // The read-back key focus (after the menu replay: the keys that open a path move the focus, the readout is the unit's)
    if let Some(f) = focus {
        menu.set_focus(f);
    }
    let about_view = about.as_ref().map(|(serial, fw, id, v3, ms)| ui::about::About {
        model: "HDS307S",
        serial,
        firmware: fw,
        image_id: *id,
        v3: *v3,
        on_ms: *ms,
    });
    let overlay = match (&about_view, image) {
        (Some(a), _) => Overlay::About(*a),
        (None, Some(n)) => Overlay::Image(n),
        _ => Overlay::None,
    };
    let mut s = fx.screen(Page::Scope, &menu, &user, overlay);
    s.note = &note;
    s.cursor_focus = menu.focus(&user) == fpgamap::focus::Focus::Cursor; // as the fw's screen view (pass/screen.rs)
    s.running = running;
    s.decode.idle = idle;
    s.fft_cfg = fft;
    s.refs = refs;
    s.mask = mask.then(|| mask_counts.unwrap_or((0, 0)));
    s.fft_peak = fft_peak;
    s.fft_lanes = fft_lanes;
    // the counter as the fw hands it to the screen (pass/screen.rs: only the trigger source's measurement, only while an acquisition runs)
    let (counter_ch, counter_hz) = counter;
    s.counter_freq = counter_hz.filter(|_| counter_ch == setup.trig_source as usize & 1 && running);
    let f = render(|b| draw(b, &s, false));
    write_png(&f, Path::new(&format!("{prefix}.png"))).unwrap();
    // the values the reply does not carry or that change every frame, masked: the decode bus row right of the label
    // panel (the held record's entries), the measure panel (values) and Trend labels, the counter / Mask / segment readouts (top right)
    let key = ui::draw::KEY_AREA;
    let (left, right) = (ui::measure_view::panel_cols(user.show()), (150, key.x1));
    let mut boxes: Vec<(i32, i32, i32, i32)> = Vec::new();
    if fpgamap::decode_menu::is_on(user.decode()) {
        boxes.push((
            ui::decode_view::panel_end(user.decode(), idle) + 1,
            ui::cursor::COL_MAX,
            ui::decode_view::ROW_TOP,
            ui::decode_view::ROW_BOTTOM,
        ));
    }
    if user.show() != 0 {
        let (r0, r1) = ui::measure_view::rows_lines(
            ui::screen::meas_bottom(&menu),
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
    // The counter frequency and the Mask readout "Mask failed/tested" (counter row) are drawn from the reply (`cf`, `mres`) and masked only
    // while an acquisition runs: the counter's mHz digits re-measure and the Mask counts grow with every frame, so the SETUP2? read and the FRAME? picture of a
    // running unit differ in them; a stopped unit holds both (the fw then prints the counter '-'), so they compare exactly.
    if running && (user.get(ui::menu::Setting::Counter) == 1 || mask) {
        boxes.push((
            right.0,
            right.1,
            ui::measure_view::COUNTER_ROWS.0,
            ui::measure_view::COUNTER_ROWS.1,
        ));
    }
    // The FFT label's peak text (`pk`) and the CH1+CH2 label's lane peaks (`ln1` `ln2`, whose presence also names the
    // title's channels) are drawn from the reply and compared: they follow the last finished FFT run, not every frame.
    // the AC trigger marker (its row follows the channel mean, which changes every frame)
    if user.get(ui::menu::Setting::TriggerCoupling) == 1 {
        let (c0, c1) = ui::main_screen::LEVEL_MARKER_COLS; // the level marker: pointer + tab 311..=319
        boxes.push((c0, c1, ui::cursor::ROW_MIN, ui::cursor::ROW_MAX));
    }
    // The look's trigger-state box (the whole pill incl. its rim): Trig / Wait / Stop is live state
    // SETUP? does not read back (Wait rim 148 px)
    let sp = ui::main_screen::STATE_PILL;
    boxes.push(sp);
    if user.seg_choice() != 0 {
        boxes.push((right.0, right.1, ui::measure_view::SEG_ROWS.0, ui::measure_view::SEG_ROWS.1));
    }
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
    // The Segments readout is masked while the Segments choice is set (SEG_ROWS above), else it is a held state of its own
    if user.seg_choice() != 0 {
        held.retain(|h| *h != "seg");
    }
    let held = if held.is_empty() { "-".to_string() } else { held.join(",") };
    println!("SCOPE keyed={keyed} masked={masked} running={running} held={held}");
    0
}

/// `--frame`: decode a FRAME? dump and write its picture; prints `FRAME png <path> progress <n|-> refs <hex>`, or `FRAME error <e>` and exit 1.
fn frame_render(dump: &Path, png_path: &Path) -> i32 {
    use fpgamap::glass::compose::{Layers, NO_REFS};
    use fpgamap::glass::frame_dump::Collector;
    let text = fs::read(dump).unwrap_or_else(|e| panic!("{}: {e}", dump.display()));
    let mut c = Box::new(Collector::new());
    for line in text.split(|&b| b == b'\n') {
        if c.line(line) {
            break;
        }
    }
    let end = match c.verdict() {
        Ok(end) => end,
        Err(e) => {
            println!("FRAME error {e:?}");
            return 1;
        }
    };
    let layers = Layers { spans: &c.spans, refs: NO_REFS, lane2: Some(&c.lane2) };
    let mut data = Vec::with_capacity(WIDTH * HEIGHT * 3);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            data.extend_from_slice(&ui::rgb565_to_888(layers.pixel(c.image.get(x, y), x, y)));
        }
    }
    png_rgb(png_path, &data).unwrap_or_else(|e| panic!("{}: {e}", png_path.display()));
    let progress = end.progress.map_or("-".to_string(), |p| p.to_string());
    println!("FRAME png {} progress {progress} refs {:x}", png_path.display(), end.refs);
    0
}

/// `--shot`: decode a SCREENSHOT stream and write its picture; prints `SHOT png <path>`, or `SHOT error <e>` and exit 1.
fn shot_render(dump: &Path, png_path: &Path) -> i32 {
    use fpgamap::glass::shot_stream::Collector;
    let text = fs::read(dump).unwrap_or_else(|e| panic!("{}: {e}", dump.display()));
    let mut c = Box::new(Collector::new());
    for line in text.split(|&b| b == b'\n') {
        if c.line(line) {
            break;
        }
    }
    if let Err(e) = c.verdict() {
        println!("SHOT error {e:?}");
        return 1;
    }
    let data: Vec<u8> = c.pixels.iter().flat_map(|&p| ui::rgb565_to_888(p)).collect();
    png_rgb(png_path, &data).unwrap_or_else(|e| panic!("{}: {e}", png_path.display()));
    println!("SHOT png {}", png_path.display());
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fw's `GEN MOD?` reply (console reply::device::gen_mod) read back reproduces the settings it printed in every
    /// mode (the drawn ones: mode + the active mode's values, burst manual / period), and the page drawn with it differs from the
    /// one without (modulation on the unit, power-up modulation in the host render = the gap).
    /// The `SET <name> <n>` operands of `--scope` reach the menu settings: the Trigger menu page 3 of the unit's power-up readback (Mode Edge: Cond and Time hidden)
    /// draws different pixels with `SET TriggerType 1` (Pulse: Cond + Time shown) and again with another `SET TriggerTime`; an unknown name or a bad value is refused.
    #[test]
    fn scope_set_operands_reach_the_trigger_menu() {
        let reply = "SETUP tb 10 running true sweep Auto trig 2 lv 0 ch1 on r10 p0 ch2 on r10 p0 depth K4 hpos 0 slope Rising xy 0 mode Sample tac 0 math 0 cpl1 Dc cpl2 Dc probe1 10 probe2 10 \
                     dec 12 why off show 0 meas 0 msrc 0 cnt 0 cur 0 0 69 169 110 210 trend 0 seg 0 \
                     SETUP2 fft off r1 - r2 - r3 - r4 - miss - mask 0 inv 0 0 hold 0 rfr 0 ui 1 0 0 0 0 0 mres - pk - ln1 - ln2 - cf 0 - \
                     SETUP3 mp 5 2 255 0 255 0 on 0 up 0 sg 1 1 0 0 0 0 ab - im - nt - ar - bx -";
        let dir = std::env::temp_dir().join(format!("scope_set_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let render = |name: &str, sets: &[&str]| {
            let prefix = dir.join(name);
            let sets: Vec<(ui::menu::Setting, u8)> =
                sets.iter().map(|o| set_of_operand(o).unwrap()).collect();
            assert_eq!(scope_render(prefix.to_str().unwrap(), reply, None, &sets), 0);
            std::fs::read(dir.join(format!("{name}.565"))).unwrap()
        };
        let edge = render("edge", &[]);
        let pulse = render("pulse", &["SET TriggerType 1"]);
        let pulse_t = render("pulse_t", &["SET TriggerType 1", "SET TriggerTime 5"]);
        assert_ne!(edge, pulse, "Pulse shows Cond and Time");
        assert_ne!(pulse, pulse_t, "another Time option");
        assert!(
            set_of_operand("SET Nope 1").is_err()
                && set_of_operand("SET TriggerTime x").is_err()
                && set_of_operand("SET TriggerTime 1 2").is_err()
        );
    }

    /// A `--scope` reply whose `SETUP2?` ui flags are all 0 needs no SETUP3 (the fw prints it only while a held state is up); a reply with a flag up and
    /// no SETUP3 is `SCOPE error`, exit 1 (no held-default render of a flag without its data); the same flag with the SETUP3 reply renders.
    #[test]
    fn scope_setup3_is_required_only_while_a_ui_flag_is_up() {
        let head = "SETUP tb 10 running true sweep Auto trig 2 lv 0 ch1 on r10 p0 ch2 on r10 p0 depth K4 hpos 0 slope Rising xy 0 mode Sample tac 0 math 0 cpl1 Dc cpl2 Dc probe1 10 probe2 10 \
                    dec 12 why off show 0 meas 0 msrc 0 cnt 0 cur 0 0 69 169 110 210 trend 0 seg 0 \
                    SETUP2 fft off r1 - r2 - r3 - r4 - miss - mask 0 inv 0 0 hold 0 rfr 0 ui";
        let tail = "mres - pk - ln1 - ln2 - cf 0 -";
        let s3 = "SETUP3 mp 5 2 255 0 255 0 on 0 up 0 sg 1 1 0 0 0 0 ab - im - nt - ar - bx -";
        let dir = std::env::temp_dir().join(format!("scope_setup3_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let prefix = dir.join("s3");
        let run = |reply: &str| scope_render(prefix.to_str().unwrap(), reply, None, &[]);
        assert_eq!(
            run(&format!("{head} 0 0 0 0 0 0 {tail}")),
            0,
            "all ui flags 0: no SETUP3 needed"
        );
        assert_eq!(
            run(&format!("{head} 1 0 0 0 0 0 {tail}")),
            1,
            "a ui flag up without SETUP3: SCOPE error"
        );
        assert_eq!(run(&format!("{head} 0 0 0 0 0 1 {tail}")), 1, "the note flag alone too");
        assert_eq!(
            run(&format!("{head} 1 0 0 0 0 0 {tail} {s3}")),
            0,
            "the flag with its SETUP3 renders"
        );
    }

    /// `--dmm` frames split on a lone "/" reach one session in order, so a measuring frame
    /// followed by one that measures nothing (same V input) leaves no value shown but the last function offered.
    #[test]
    fn dmm_operands_feed_a_frame_sequence() {
        let ops = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
        let dcv = "31 00 12 0c 01 20 00";
        let zero_v = "30 00 00 00 00 20 00";
        let one = dmm_session_after(&ops(dcv));
        assert!(one.shown().is_some());
        let two = dmm_session_after(&ops(&format!("{dcv} / {zero_v}")));
        assert_eq!(two.shown(), None);
        assert_eq!(two.last_function().map(|r| r.func), Some(Some(dmm::Func::Dcv)));
        let leading = dmm_session_after(&ops(&format!("/ {dcv} / / {zero_v} /")));
        assert_eq!(leading, two, "empty frames between separators are skipped");
    }

    /// A `HOLD` operand draws the HOLD chip through the fw's Run/Stop path; the REL chip is the frames' REL flag (b7 bit 6): both are
    /// drawn by `ui::dmm_screen::draw`, and the chip columns of the page differ from the plain page in exactly their own chip rect.
    #[test]
    fn dmm_hold_and_rel_chips_are_drawn() {
        let mut rects = std::collections::HashMap::new();
        ui::rects::entries(&mut |n, v| {
            rects.insert(n.to_string(), v.to_vec());
        });
        let hold_chip = &rects["dmm_page.hold_chip"]; // [x0, x1, y0, y1]
        let rel_cols = &rects["dmm_page.REL_COLS"];
        let (hold_cols, rel_cols, chip_rows) = (
            (hold_chip[0], hold_chip[1]),
            (rel_cols[0], rel_cols[1]),
            (hold_chip[2], hold_chip[3]),
        );
        let ops = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
        let dcv = "31 00 12 0c 01 20 00";
        let rel = "31 00 12 0c 01 20 40";
        let img = |s: &str| {
            let d = dmm_session_after(&ops(s));
            render(|b| ui::dmm_screen::draw(b, &ui::dmm_screen::view(&d)))
        };
        let plain = img(dcv);
        let held = img(&format!("{dcv} HOLD"));
        let relf = img(rel);
        let diff = |a: &Image, b: &Image| {
            let (mut x0, mut x1, mut y0, mut y1) = (i32::MAX, i32::MIN, i32::MAX, i32::MIN);
            for y in 0..240 {
                for x in 0..320 {
                    if a.get(x as usize, y as usize) != b.get(x as usize, y as usize) {
                        (x0, x1, y0, y1) = (x0.min(x), x1.max(x), y0.min(y), y1.max(y));
                    }
                }
            }
            (x0, x1, y0, y1)
        };
        let (hx0, hx1, hy0, hy1) = diff(&plain, &held);
        assert!(hx0 <= hx1, "both chips are drawn (a changed pixel each)");
        assert!(
            hx0 >= hold_cols.0 && hx1 <= hold_cols.1 && hy0 >= chip_rows.0 && hy1 <= chip_rows.1,
            "HOLD operand changes only the HOLD chip rect"
        );
        let (rx0, rx1, ry0, ry1) = diff(&plain, &relf);
        assert!(rx0 <= rx1, "the REL frame flag draws a chip");
        assert!(
            rx0 >= rel_cols.0 && rx1 <= rel_cols.1 && ry0 >= chip_rows.0 && ry1 <= chip_rows.1,
            "the REL frame flag changes only the REL chip rect"
        );
    }

    #[test]
    fn genmod_reply_round_trips_and_draws() {
        use fpgamap::gen_settings::{GenMod, ModMode};
        let reply = |m: &GenMod| {
            let console::Action::Reply(l) = console::reply::device::gen_mod(m) else {
                panic!("gen_mod is a reply")
            };
            raw_record::text_of_record(std::str::from_utf8(l.as_bytes()).unwrap())
                .unwrap_or_else(|e| panic!("{e}"))
        };
        let mut s0 = ui::gen_screen::GenSettings::new();
        let mut seen = Vec::new();
        for (mode, set) in [
            (ModMode::Off, (|_: &mut GenMod| ()) as fn(&mut GenMod)),
            (ModMode::Sweep, |m| {
                m.set_f2_hz(5000);
                m.set_sweep_time_ms(2500);
                m.set_log(true);
            }),
            (ModMode::Am, |m| {
                m.set_depth(750);
                m.set_rate_dhz(25);
            }),
            (ModMode::Fm, |m| {
                m.set_f2_hz(2000);
                m.set_rate_dhz(40);
            }),
            (ModMode::Burst, |m| {
                m.count = 7;
                m.set_manual(false);
                m.set_burst_period_us(123_456, 1_000_000_000);
            }),
            (ModMode::Burst, |m| m.set_manual(true)),
        ] {
            let mut m = GenMod::new();
            set(&mut m);
            m.mode = mode;
            let text = reply(&m);
            let mut s = ui::gen_screen::GenSettings::new();
            apply_genmod(&mut s, genmod_of_reply(&text).unwrap_or_else(|e| panic!("{e}")));
            let (a, b) = (s.modulation, m);
            assert_eq!((a.mode, a.log(), a.manual()), (b.mode, b.log(), b.manual()), "{text}");
            let shown = |g: &GenMod| match g.mode {
                ModMode::Off => [0; 3],
                ModMode::Sweep => [g.f2_hz, g.sweep_time_ms(), 0],
                ModMode::Am => [u32::from(g.depth), u32::from(g.rate_dhz()), 0],
                ModMode::Fm => [g.f2_hz, u32::from(g.rate_dhz()), 0],
                ModMode::Burst => {
                    [u32::from(g.count), if g.manual() { 0 } else { g.burst_period_us() }, 0]
                }
            };
            assert_eq!(shown(&a), shown(&b), "{text}");
            // the page: with the read-back = the page of the modulation itself; without = the power-up Off page
            let gu = ui::gen_screen::GenUi::new();
            s0.modulation = m;
            let own = render(|f| ui::gen_screen::draw(f, &ui::gen_screen::view(&s0, &gu)));
            let read = render(|f| ui::gen_screen::draw(f, &ui::gen_screen::view(&s, &gu)));
            assert!(
                (0..HEIGHT).all(|y| (0..WIDTH).all(|x| own.get(x, y) == read.get(x, y))),
                "{text}"
            );
            seen.push(read);
        }
        // the six pages differ pairwise at least from the Off page (the Mod row and the mode's rows)
        let base = &seen[0];
        for (i, f) in seen.iter().enumerate().skip(1) {
            assert!(
                (0..HEIGHT).any(|y| (0..WIDTH).any(|x| base.get(x, y) != f.get(x, y))),
                "mode {i} draws like Off"
            );
        }
        // refusals: a foreign reply, a missing key word
        assert!(genmod_of_reply("GEN shape SIN out off").is_err());
        assert!(genmod_of_reply("GEN MOD SWEEP stop 5000").is_err());
        assert!(genmod_of_reply("GEN MOD AM depth 1001 rate 10").is_err());
    }

    /// The fw's `NOTE?` reply (console reply::keys::note) of every GEN limit note parses back to the note text, and the page drawn with
    /// it differs from the one without (the refused-limit note on the unit, none in the host render = the gap); `NOTE - -` = no note.
    #[test]
    fn note_reply_round_trips_and_draws() {
        let reply = |n: &ui::note::Note| match console::reply::keys::note(n.tag(), n.text()) {
            console::Action::Reply(l) => String::from_utf8(l.as_bytes().to_vec()).unwrap(),
            _ => panic!("note is a reply"),
        };
        let (s, g) = (ui::gen_screen::GenSettings::new(), ui::gen_screen::GenUi::new());
        let bare = render(|b| ui::gen_screen::draw(b, &ui::gen_screen::view(&s, &g)));
        let mut n = ui::note::Note::new();
        assert!(note_of_reply(&reply(&n)).unwrap().is_none());
        assert!(note_of_reply("NOTE - -").unwrap().is_none());
        for (i, set) in [
            (|n: &mut ui::note::Note| n.gen_limit(0, 2500, Some(50))) as fn(&mut ui::note::Note),
            |n| n.gen_limit(0, 5000, None),
            |n| n.gen_offset_limit(0, 250),
            |n| n.gen_freq_max(0, 25_000_000_000_000, "Sine"),
            |n| n.gen_freq_min(0),
        ]
        .iter()
        .enumerate()
        {
            let mut n = ui::note::Note::new();
            set(&mut n);
            let text = reply(&n);
            let read = note_of_reply(&text).unwrap_or_else(|e| panic!("{e}")).expect("a note");
            assert_eq!(read.text(), n.text(), "{text}");
            let with = render(|b| {
                ui::gen_screen::draw(b, &ui::gen_screen::view(&s, &g));
                read.draw(b);
            });
            let own = render(|b| {
                ui::gen_screen::draw(b, &ui::gen_screen::view(&s, &g));
                n.draw(b);
            });
            assert!(
                (0..HEIGHT).all(|y| (0..WIDTH).all(|x| own.get(x, y) == with.get(x, y))),
                "note {i} {text}"
            );
            assert!(
                (0..HEIGHT).any(|y| (0..WIDTH).any(|x| bare.get(x, y) != with.get(x, y))),
                "note {i} draws like no note"
            );
        }
        n.gen_limit(0, 2500, Some(50));
        let want = "NOTE - Max 2.500Vpp at 50\u{3a9}";
        assert_eq!(reply(&n).trim_end(), want);
        assert!(note_of_reply("GENUI sel 0").is_err());
        assert!(note_of_reply("NOTE -").is_err());
    }

    /// The fw's `GENUI?` reply (console reply::keys::gen_ui) parses back to the state it printed (note with spaces, every
    /// field moved off its power-up value), and the `FOCUS?` names to the focus; a moved selection draws a different GEN page.
    #[test]
    fn genui_and_focus_replies_round_trip() {
        let reply = |st: &ui::gen_screen::GenUiState| match console::reply::keys::gen_ui(st) {
            console::Action::Reply(l) => String::from_utf8(l.as_bytes().to_vec()).unwrap(),
            _ => panic!("gen_ui is a reply"),
        };
        let mut st = ui::gen_screen::GenUi::new().state();
        assert_eq!(genui_of_reply(&reply(&st)).unwrap(), st);
        st.sel = 3;
        st.alt = 5;
        st.scroll = 1;
        st.digit[0] = -7;
        st.mdig = [0xab, 0, 0x10, 0xff];
        st.note = "No gen cal";
        assert_eq!(genui_of_reply(&reply(&st)).unwrap(), st);
        assert!(genui_of_reply("GENUI sel 3").is_err());
        assert!(genui_of_reply("FOCUS CH1").is_err());
        use fpgamap::focus::Focus;
        for (n, f) in [
            ("CH1", Focus::Channel(0)),
            ("CH2", Focus::Channel(1)),
            ("HOR", Focus::Horizontal),
            ("TRIG", Focus::Trigger),
            ("CURSOR", Focus::Cursor),
            ("FFT", Focus::Fft),
        ] {
            assert_eq!(focus_of_reply(&format!("FOCUS {n}\r\n")).unwrap(), f);
        }
        assert!(focus_of_reply("FOCUS X").is_err());
        // the drawn page follows the state: selection 3 differs from the power-up selection 0
        let page = |sel: u8| {
            let (mut s, mut g) = (ui::gen_screen::GenSettings::new(), ui::gen_screen::GenUi::new());
            gen_console(&mut s, &mut g, "PULS,1000,1000,0,HZ");
            let mut st = g.state();
            st.sel = sel;
            g.set_state(&st);
            let f = render(|b| ui::gen_screen::draw(b, &ui::gen_screen::view(&s, &g)));
            (0..HEIGHT)
                .flat_map(|y| (0..WIDTH).map(move |x| (x, y)))
                .map(|(x, y)| code_rgb565(f.get(x, y)))
                .collect::<Vec<_>>()
        };
        assert_ne!(page(0), page(3));
    }

    /// `uirender --gen` `GEN=<args>` yields what the fw console parser yields (the same `console::Console` line parse and
    /// `GenArgs::gen` mapping the fw console_gen uses): fractional Hz, the shape keywords, the defaults and the refusals.
    #[test]
    fn gen_console_args_are_the_console_parser() {
        use fpgamap::gen::{Arb, Gen, Load, Shape};
        let g = |a: &str| gen_of_args(a).unwrap().unwrap();
        let base =
            |shape, f_uhz, ampl_mv, offset_mv, load| Gen { shape, f_uhz, ampl_mv, offset_mv, load };
        assert_eq!(g("SIN,1000,1000"), base(Shape::Sine, 1_000_000_000, 1000, 0, Load::Ohm(50)));
        assert_eq!(
            g("SIN,1.5,1000,-250,HZ"),
            base(Shape::Sine, 1_500_000, 1000, -250, Load::HighZ)
        );
        assert_eq!(g("SIN,1.000001,1000").f_uhz, 1_000_001);
        assert_eq!(g("SIN,12.34,5,0,75").load, Load::Ohm(75));
        assert_eq!(g("SQU,30000000,500").shape, Shape::Square { duty: 500 });
        assert_eq!(g("RAMP,10,100").shape, Shape::Ramp { symmetry: 500 });
        assert_eq!(
            g("RAMP,10.25,100,0,HZ,SYM=250"),
            base(Shape::Ramp { symmetry: 250 }, 10_250_000, 100, 0, Load::HighZ)
        );
        assert_eq!(g("RAMP,10,100,SYM=1000").shape, Shape::Ramp { symmetry: 1000 });
        assert_eq!(g("PULS,10,100").shape, Shape::Pulse { duty: 500, rise_ns: 0, fall_ns: 0 });
        assert_eq!(
            g("PULS,2.5,100,0,50,DUTY=125,RISE=40,FALL=1000000000").shape,
            Shape::Pulse { duty: 125, rise_ns: 40, fall_ns: 1_000_000_000 }
        );
        assert_eq!(
            g("PULS,2,100,FALL=7").shape,
            Shape::Pulse { duty: 500, rise_ns: 0, fall_ns: 7 }
        );
        assert_eq!(g("ARB15,5,100").shape, Shape::Arb(Arb::ALL[15]));
        assert_eq!(g("FILE8,5,100").shape, Shape::File(8));
        assert_eq!(g("BITS1,5,100").shape, Shape::Bits(1));
        assert_eq!(gen_of_args("OFF"), Ok(None));
        // refusals of console::args::gen_args: range, digits, keyword of another shape, positional after a keyword, repeats
        for bad in [
            "SIN,0.9,100",
            "SIN,0.000001,100",
            "SIN,30000001,100",
            "SIN,1.1234567,100",
            "SIN,1.,100",
            "SIN,.5,100",
            "SIN,1,20001",
            "SIN,1,100,0,0",
            "SIN,1,100,SYM=500",
            "RAMP,1,100,DUTY=500",
            "SQU,1,100,DUTY=500",
            "RAMP,1,100,SYM=1001",
            "PULS,1,100,RISE=1000000001",
            "PULS,1,100,DUTY=5,0",
            "PULS,1,100,DUTY=5,DUTY=6",
            "PULS,1,100,DUTY",
            "ARB16,1,100",
            "FILE0,1,100",
            "FILE9,1,100",
            "TRI,1,100",
        ] {
            assert!(gen_of_args(bad).is_err(), "{bad}");
        }
    }

    /// The `ui` tail of the `SETUP2?` reply (console reply/keys.rs test setup2_text_and_worst_case) names every held state; absent or
    /// all 0 = none; a value out of range or a short field list is refused.
    #[test]
    fn setup2_ui_tail_names_the_held_state() {
        let t = "SETUP tb 10 running false sweep Auto trig 2 lv 0 ch1 on r10 p0 ch2 on r10 p0 SETUP2 fft off r1 - r2 - r3 - r4 - miss - mask 0 inv 0 0 hold 0 rfr 0 mres - pk - ln1 - ln2 - cf 0 -";
        assert!(setup_of_reply(t).unwrap().held.is_empty());
        assert!(setup_of_reply(&format!("{t} ui 0 0 0 0 0 0")).unwrap().held.is_empty());
        assert_eq!(
            setup_of_reply(&format!("{t} ui 1 0 1 2 0 1")).unwrap().held,
            ["menu", "seg", "image", "note"]
        );
        assert_eq!(
            setup_of_reply(&format!("{t} ui 0 1 0 1 1 0")).unwrap().held,
            ["list", "about", "selfcal"]
        );
        for bad in ["ui 2 0 0 0 0 0", "ui 0 0 0 3 0 0", "ui 0 0 0 0 0", "ui 0 0 0 0 0 x"] {
            assert!(setup_of_reply(&format!("{t} {bad}")).is_err(), "{bad}");
        }
    }

    /// The `mres` / `pk` / `ln1` `ln2` / `cf` fields of the `SETUP2?` reply (console reply/keys.rs test setup2_text_and_worst_case) reach the
    /// state; a reply without one of them, a short or a non-numeric field is refused.
    #[test]
    fn setup2_value_fields_round_trip() {
        let t = "SETUP tb 10 running true sweep Auto trig 2 lv 0 ch1 on r10 p0 ch2 on r10 p0 SETUP2 fft off r1 - r2 - r3 - r4 - miss - mask 1 inv 0 0 hold 0 rfr 0 ui 0 0 0 0 0 0";
        assert!(setup_of_reply(t).is_err());
        let full = format!("{t} mres 3 40 pk 1234 -57 1 ln1 10 -3 ln2 - cf 1 1000500");
        let s = setup_of_reply(&full).unwrap();
        assert_eq!(
            (s.mask_counts, s.fft_peak, s.fft_lanes, s.counter),
            (
                Some((3, 40)),
                Some(((1234, -57), true)),
                [Some((10, -3)), None],
                (1, Some(1_000_500))
            )
        );
        for gone in [" mres 3 40", " pk 1234 -57 1", " ln1 10 -3", " ln2 -", " cf 1 1000500"] {
            assert!(setup_of_reply(&full.replace(gone, "")).is_err(), "{gone}");
        }
        let n = setup_of_reply(&format!("{t} mres - pk - ln1 - ln2 - cf 0 -")).unwrap();
        assert_eq!(
            (n.mask_counts, n.fft_peak, n.fft_lanes, n.counter),
            (None, None, [None; 2], (0, None))
        );
        for bad in ["mres 3", "pk 1 x 1", "pk 1 2", "ln1 5", "cf 1 x", "cf 1"] {
            assert!(
                setup_of_reply(&format!("{t} mres - pk - ln1 - ln2 - cf 0 - {bad}")).is_err(),
                "{bad}"
            );
        }
    }

    /// The `SETUP?` text of console `reply::keys` test `setup_text_and_worst_case` (Debug of the enums, here unquoted as the fw prints them) parses
    /// back into every field the scope page draws; a `SETUP?` reply without the later overlay fields keeps the defaults (`kw` = the required `SETUP2?` keyword fields).
    #[test]
    fn setup_reply_round_trip() {
        use fpgamap::{
            acq::{Depth, Slope, Sweep},
            fe::Coupling,
            start::{AcqMode, Setup},
        };
        use ui::menu::Setting;
        let t = "SETUP tb 15 running true sweep Auto trig 1 lv -33 ch1 on r9 p-12 ch2 off r0 p0 depth K8 hpos -2500000 slope Falling xy 0 mode Peak tac 1 math 2 cpl1 Ac cpl2 Gnd probe1 10 probe2 1";
        let kw = " SETUP2 mres - pk - ln1 - ln2 - cf 0 -";
        let ScopeState { setup: s, running, user: u, .. } =
            setup_of_reply(&format!("{t}{kw}")).unwrap();
        assert!(running);
        assert_eq!(
            (
                s.tb,
                s.sweep,
                s.trig_source,
                s.trig_level_px,
                s.depth,
                s.h_pos_ps,
                s.slope,
                s.xy,
                s.mode
            ),
            (15, Sweep::Auto, 0, -33, Depth::K8, -2_500_000, Slope::Falling, false, AcqMode::Peak)
        );
        assert_eq!(
            (s.ch[0].on, s.ch[0].range, s.ch[0].pos, s.ch[0].coupling),
            (true, 9, -12, Coupling::Ac)
        );
        assert_eq!((s.ch[1].on, s.ch[1].coupling), (false, Coupling::Gnd));
        assert_eq!(
            (u.get(Setting::TriggerCoupling), u.math(), u.probe_factor(0), u.probe_factor(1)),
            (1, 2, 10, 1)
        );
        let old = setup_of_reply("SETUP tb 10 running false sweep Auto trig 2 lv 0 ch1 on r10 p0 ch2 on r10 p0 SETUP2 mres - pk - ln1 - ln2 - cf 0 -").unwrap().setup;
        assert_eq!(
            (old.depth, old.h_pos_ps, old.slope, old.ch[0].coupling),
            (Setup::default().depth, 0, Slope::Rising, Coupling::Dc)
        );
        // The overlay fields (console reply/keys.rs test setup_text_and_worst_case)
        let t2 = format!(
            "{t} dec 291 why peak show 2 meas 2053 msrc 2 cnt 1 cur 3 2 60 150 100 220 trend 1 seg 3{kw}"
        );
        let o = setup_of_reply(&t2).unwrap();
        let u = &o.user;
        assert_eq!(
            (
                u.decode().pack(),
                o.idle,
                u.show(),
                u.measures(),
                u.measure_source(),
                u.get(Setting::Counter),
                u.trend(),
                u.seg_choice()
            ),
            (291, Some(fpgamap::decode_job::Idle::Peak), 2, 2053, 2, 1, true, 3)
        );
        assert_eq!(
            (
                u.get(Setting::CursorType),
                u.get(Setting::CursorActive),
                o.cursors.rows,
                o.cursors.cols
            ),
            (3, 2, [60, 150], [100, 220])
        );
        assert!(setup_of_reply(&t2.replace("why peak", "why xx")).is_err());
        assert!(setup_of_reply(&t2.replace("cur 3 2 60 150 100 220", "cur 3 2 60")).is_err());
        assert!(setup_of_reply(&t.replace("depth K8", "depth K9")).is_err());
        assert!(setup_of_reply(&t.replace("cpl1 Ac", "cpl1 Xx")).is_err());
    }

    /// The `SETUP3?` reply (console reply/keys.rs test setup3_text_and_worst_case) is parsed into the held states' detail, the note text unquoted.
    #[test]
    fn setup3_reply_is_parsed() {
        let t = "SETUP tb 10 running false sweep Auto trig 2 lv 0 ch1 on r10 p0 ch2 on r10 p0 SETUP2 fft off r1 - r2 - r3 - r4 - miss - mask 0 inv 0 0 hold 0 rfr 0 ui 1 0 1 1 1 1 mres - pk - ln1 - ln2 - cf 0 - SETUP3 mp 4 1 2 0 255 0 on 65000 up 1 sg 8 16 1 5 2 123456 ab 12345 product 4660 1 2 65000 im 0 1 85 3 4660 4 nt 1 \"Saved \\\"x\\\"\" ar - bx -";
        let d = setup3_of_reply(&t[t.find("SETUP3").unwrap()..]).unwrap();
        assert_eq!(
            (d.path, d.on_ms, d.upgrade),
            ([4, 1, 2, 0, 255, 0], 65_000, ui::menu::UpgradeState::Armed)
        );
        assert_eq!(
            (d.seg.count, d.seg.max, d.seg.held, d.seg.finished, d.seg.k, d.seg.ts_clocks),
            (8, 16, true, 5, 2, 123_456)
        );
        assert_eq!(d.about, Some(("12345".into(), "product".into(), 0x1234, Some((1, 2)), 65_000)));
        assert_eq!(
            d.image.map(|n| (n.missing, n.ready, n.id, n.map_rev, n.expect, n.kind)),
            Some((false, 1, 0x55, 3, (0x1234, 4), None))
        );
        let k = setup3_of_reply("SETUP3 mp 0 0 255 0 255 0 on 0 up 0 sg 1 1 0 0 0 0 ab - im 0 1 21444 256 21444 256 4 nt - ar - bx -").unwrap();
        assert_eq!(
            k.image.map(|n| (n.id, n.map_rev, n.expect, n.kind)),
            Some((21444, 256, (21444, 256), Some(4)))
        );
        let unread = setup3_of_reply("SETUP3 mp 0 0 255 0 255 0 on 0 up 0 sg 1 1 0 0 0 0 ab - im 1 0 0 0 21444 256 - nt - ar - bx -").unwrap();
        assert_eq!(unread.image.map(|n| (n.missing, n.kind)), Some((true, None)));
        assert_eq!(d.note, Some((true, "Saved \"x\"".to_string())));
        let r = setup_of_reply(t).unwrap();
        assert_eq!(r.held, ["menu", "seg", "about", "selfcal", "note"]);
        assert!(r.ui3.is_some());
        let n = setup3_of_reply(
            "SETUP3 mp 0 0 255 0 255 0 on 0 up 0 sg 1 1 0 0 0 0 ab - im - nt - ar - bx -",
        )
        .unwrap();
        assert!(n.about.is_none() && n.image.is_none() && n.note.is_none());
        assert!(setup3_of_reply("SETUP3 mp 0 0 255 0 255 0 bogus 1 nt -").is_err());
        let v2 = setup3_of_reply(
            "SETUP3 mp 0 0 255 0 255 0 on 0 up 0 sg 1 1 0 0 0 0 ab 1 f 2 - 5 im - nt - ar - bx -",
        )
        .unwrap();
        assert_eq!(v2.about, Some(("1".into(), "f".into(), 2, None, 5)));
    }

    /// The `ar` / `bx` fields of the `SETUP3?` reply (console reply/keys.rs test setup3_text_and_worst_case) arm the replayed menu and set its box note;
    /// a reply without either is refused; an unarmable slot stays in `held` as `confirm`.
    #[test]
    fn setup3_confirm_and_box_note() {
        let d = setup3_of_reply("SETUP3 mp 4 1 2 0 255 0 on 65000 up 1 sg 8 16 1 5 2 123456 ab 12345 product 4660 1 2 65000 im 0 1 85 3 4660 4 nt 1 \"Saved ?x?\" ar 2 bx 11 \"Run?ning\"").unwrap();
        assert_eq!(d.note, Some((true, "Saved ?x?".to_string())));
        assert_eq!(
            (d.armed, d.item_note),
            (Some(2), Some((ui::menu::Act::SelfCal, "Run?ning".to_string())))
        );
        let n = setup3_of_reply(
            "SETUP3 mp 0 0 255 0 255 0 on 0 up 0 sg 1 1 0 0 0 0 ab - im - nt - ar - bx -",
        )
        .unwrap();
        assert!(n.note.is_none() && n.armed.is_none() && n.item_note.is_none());
        let o = setup3_of_reply(
            "SETUP3 mp 0 0 255 0 255 0 on 0 up 0 sg 1 1 0 0 0 0 ab - im - nt 0 \"a b\" ar - bx -",
        )
        .unwrap();
        assert!(
            o.armed.is_none()
                && o.item_note.is_none()
                && o.note == Some((false, "a b".to_string()))
        );
        let e = setup3_of_reply("SETUP3 mp 0 0 255 0 255 0 on 0 up 0 sg 1 1 0 0 0 0 ab - im - nt 1 \"say \\\"x\\\"\" ar 1 bx - ").unwrap();
        assert_eq!((e.note, e.armed), (Some((true, "say \"x\"".to_string())), Some(1)));
        for older in ["nt 0 \"a b\"", "nt - ar -", "nt - bx -"] {
            assert!(
                setup3_of_reply(&format!(
                    "SETUP3 mp 0 0 255 0 255 0 on 0 up 0 sg 1 1 0 0 0 0 ab - im - {older}"
                ))
                .is_err(),
                "{older}"
            );
        }
        assert!(
            setup3_of_reply(
                "SETUP3 mp 0 0 255 0 255 0 on 0 up 0 sg 1 1 0 0 0 0 ab - im - nt - ar 1 bx 99 \"x\""
            )
            .is_err()
        );
        assert!(
            setup3_of_reply(
                "SETUP3 mp 0 0 255 0 255 0 on 0 up 0 sg 1 1 0 0 0 0 ab - im - nt - ar x bx -"
            )
            .is_err()
        );
        assert!(setup3_of_reply("SETUP3 mp 0 0 255 0 255 0 on 0 up 0 sg 1 1 0 0 0 0 ab - im - nt - ar 1 bx 11 \"open").is_err());
    }

    /// Nt and bx are one quoted text with `"` and `\` escaped by a backslash (console reply/keys.rs `quoted`), read from the raw reply:
    /// double spaces, a space at either end, a field-like word (` nt `, ` ar 1 `) and the escapes come back as written; an old reply (`?` for the escapes) parses as before.
    #[test]
    fn setup3_quoted_text_both_fields() {
        let head = "SETUP3 mp 0 0 255 0 255 0 on 0 up 0 sg 1 1 0 0 0 0 ab - im - ";
        let tx = |t: &str| setup3_of_reply(&format!("{head}{t}")).unwrap();
        let d = tx("nt 1 \"a  b  \" ar 2 bx 11 \"  x   y\"");
        assert_eq!(
            (d.note, d.armed, d.item_note),
            (
                Some((true, "a  b  ".to_string())),
                Some(2),
                Some((ui::menu::Act::SelfCal, "  x   y".to_string()))
            )
        );
        let d = tx("nt 0 \"q\\\"uote \\\\ nt 1 \" ar 1 bx 11 \"b\\\\x\\\"  \\\\\"");
        assert_eq!(d.note, Some((false, "q\"uote \\ nt 1 ".to_string())));
        assert_eq!(d.armed, Some(1));
        assert_eq!(d.item_note, Some((ui::menu::Act::SelfCal, "b\\x\"  \\".to_string())));
        // the fw writer's worst case (note cut at 44 written characters, box note at 32): 22 and 16 escaped quotes
        let w = format!("nt 1 \"{}\" ar 255 bx 11 \"{}\"", "\\\"".repeat(22), "\\\"".repeat(16));
        let d = tx(&w);
        assert_eq!((d.note.unwrap().1, d.item_note.unwrap().1), ("\"".repeat(22), "\"".repeat(16)));
        assert_eq!(
            tx("nt 1 \"Saved ?x?\" ar 2 bx 11 \"Run?ning\"").note,
            Some((true, "Saved ?x?".to_string()))
        );
    }

    /// The `--scope` run on `operands` with the output prefix `name` in a scratch dir: (its exit code, the .565 picture bytes).
    fn scope_picture(name: &str, operands: &[&str]) -> (i32, Vec<u8>) {
        let dir =
            std::env::temp_dir().join(format!("uirender-scope-records-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let prefix = dir.join(name).to_str().unwrap().to_string();
        let a: Vec<String> =
            std::iter::once(prefix.clone()).chain(operands.iter().map(|s| s.to_string())).collect();
        let rc = scope_run(&a);
        (rc, fs::read(format!("{prefix}.565")).unwrap_or_default())
    }

    /// The raw records pinned in the console crate's tests (`CASES` of raw_record.rs) and the text form of the same values give the same
    /// scope picture; a mixed operand list (record and text) too; a cut record or a word out of range is `SCOPE error` (1), no panic.
    #[test]
    fn scope_records_and_their_text_draw_the_same_picture() {
        use raw_record::CASES;
        let rec = |tag: &str, k: usize| {
            CASES
                .iter()
                .filter(|(r, _)| r.starts_with(&format!("%{tag} ")))
                .nth(k)
                .copied()
                .unwrap()
        };
        // (SETUP, SETUP2, SETUP3) sets: the first of each with its ui flags up and the SETUP3 detail, the zero SETUP2 beside the worst SETUP
        for (n, sets) in [
            [("SETUP", 0), ("SETUP2", 0), ("SETUP3", 0)],
            [("SETUP", 0), ("SETUP2", 1), ("SETUP3", 1)],
            [("SETUP", 1), ("SETUP2", 1), ("SETUP3", 1)],
        ]
        .iter()
        .enumerate()
        {
            let pairs: Vec<(&str, &str)> = sets.iter().map(|&(t, k)| rec(t, k)).collect();
            let records: Vec<&str> = pairs.iter().map(|p| p.0).collect();
            let texts: Vec<&str> = pairs.iter().map(|p| p.1).collect();
            let (rc_t, pic_t) = scope_picture(&format!("t{n}"), &texts);
            let (rc_r, pic_r) = scope_picture(&format!("r{n}"), &records);
            // one text operand holding all replies = the way the unit scripts call it
            let joined = texts.join(" ");
            let (rc_j, pic_j) = scope_picture(&format!("j{n}"), &[joined.as_str()]);
            let mixed = [records[0], texts[1], records[2]];
            let (rc_m, pic_m) = scope_picture(&format!("m{n}"), &mixed);
            assert_eq!(rc_t, rc_r, "set {n}: exit code");
            assert_eq!((rc_t, &pic_t), (rc_j, &pic_j), "set {n}: text in one operand");
            assert_eq!((rc_t, &pic_t), (rc_m, &pic_m), "set {n}: record and text mixed");
            assert_eq!(pic_t, pic_r, "set {n}: records draw the picture of the text");
            // sets 0 and 1 are readable states (a picture); set 2 has the worst-case SETUP words the parser refuses, in both forms alike
            assert_eq!(rc_t, i32::from(n == 2), "set {n}");
            assert_eq!(
                pic_t.len(),
                if n == 2 { 0 } else { WIDTH * HEIGHT * 2 },
                "set {n}: a picture"
            );
        }
        // the state itself: the same fields from the record and from its text
        for (r, t) in CASES.iter().filter(|(r, _)| r.starts_with("%SETUP ")) {
            // (the worst-case SETUP has probe words the parser refuses: both forms must refuse alike)
            let zero2 = rec("SETUP2", 1).1;
            let (a, b) = (
                setup_of_reply(&format!("{} {zero2}", raw_record::text_of_record(r).unwrap())),
                setup_of_reply(&format!("{t} {zero2}")),
            );
            assert_eq!(a.is_ok(), b.is_ok(), "{r}");
            if let (Ok(a), Ok(b)) = (a, b) {
                assert_eq!(
                    format!("{:?}", (&a.setup, a.running, a.idle, &a.held)),
                    format!("{:?}", (&b.setup, b.running, b.idle, &b.held)),
                    "{r}"
                );
            }
        }
        // the SETUP2 and SETUP3 records through the state's fields: the held list, the counter and the FFT peak
        let (r2, t2) = rec("SETUP2", 0);
        let (r3, t3) = rec("SETUP3", 0);
        let (s1, _) = rec("SETUP", 0);
        let from_rec = setup_of_reply(&format!(
            "{} {} {}",
            raw_record::text_of_record(s1).unwrap(),
            raw_record::text_of_record(r2).unwrap(),
            raw_record::text_of_record(r3).unwrap()
        ))
        .unwrap();
        let from_text = setup_of_reply(&format!("{} {t2} {t3}", rec("SETUP", 0).1)).unwrap();
        assert_eq!(from_rec.held, from_text.held);
        assert_eq!(
            (from_rec.counter, from_rec.fft_peak, from_rec.fft_lanes, from_rec.mask_counts),
            (from_text.counter, from_text.fft_peak, from_text.fft_lanes, from_text.mask_counts)
        );
        assert_eq!(from_rec.ui3.is_some(), from_text.ui3.is_some());
    }

    #[test]
    fn scope_cut_and_out_of_range_records_are_errors_not_panics() {
        let (setup, _) = raw_record::CASES[0];
        let (setup2, _) = raw_record::CASES[3];
        let cut = format!("{}~", &setup[..setup.len() - 2]);
        for (name, ops) in [
            ("cut", vec![cut.as_str(), setup2]),
            ("short", vec![&setup[..setup.len() - 2], setup2]),
            (
                "sweep 3",
                vec![
                    "%SETUP peak f 1 3 0 -21 1 9 -c 0 0 0 1 -2625a0 -1 1 0 1 1 2 1 0 a 1 123 2 805 2 1 3 2 3c 96 64 dc 1 3",
                    setup2,
                ],
            ),
            ("tag", vec!["%NOPE 1 2"]),
        ] {
            let (rc, pic) = scope_picture(&format!("e-{}", name.replace(' ', "_")), &ops);
            assert_eq!(rc, 1, "{name}");
            assert!(pic.is_empty(), "{name}: no picture");
        }
        // GENMOD: a record, a cut one and an out of range one
        assert!(genmod_of_reply("%GENMOD 1 2710 3e8 1").is_ok());
        assert_eq!(
            genmod_of_reply("%GENMOD 1 2710 3e8 1"),
            genmod_of_reply("GEN MOD SWEEP stop 10000 time 1000 LOG")
        );
        for bad in ["%GENMOD 1 2710 3e8~", "%GENMOD 1 2710", "%GENMOD 7", "%GENMOD 1 2710 3e8 1 5"]
        {
            assert!(genmod_of_reply(bad).unwrap_err().contains("GENMOD reply"), "{bad}");
        }
    }
}
