//! `uirender`: host tool: PNG render of the no_std `ui` crate, console-dump decode
//! (FRAME?/SCREENSHOT) and bar read (own workspace; build and test from `mcu/host`:
//! `cargo build --release`, `cargo test`). The colour key (code 0) is drawn as a dark checker.
//! Usage: the `OPTIONS` table.
mod bar_dumps;
mod dmm_render;
mod frame_shot;
mod gen_render;
mod json;
mod raw_record;
mod read_bar;
mod scene;
mod scope_cmd;
mod scope_reply;
#[cfg(test)]
mod scratch;
mod screens;
#[cfg(test)]
mod setup_reply_tests;
mod uic_dumps;
use bar_dumps::bar_dumps_render;
use dmm_render::dmm_render;
use frame_shot::{frame_render, shot_render};
use gen_render::gen_render;
use scope_cmd::scope_run;
use screens::{fresh_check, fresh_ref, hor_tag_render, product_render, screens_render};
use std::{env, fs, path::Path, process::exit};
use ui::{Frame, HEIGHT, Image, WIDTH};

/// The whole screen as the firmware sweeps it (band renderer): `draw` once per band.
fn render(mut draw: impl FnMut(&mut Frame)) -> Box<Image> {
    let mut img = Box::new(Image::new());
    img.render(&mut Frame::new(), &mut draw);
    img
}

/// `text` for the life of the process: the ui structures hold their notes as `&'static str`
/// (firmware notes are constants), and a run of this tool is a few bytes of notes long.
pub(crate) fn leak(text: &str) -> &'static str {
    Box::leak(text.to_string().into_boxed_str())
}

/// One option: the flag, what it does in one line (`--help`), the operands the usage line shows
/// (`<name>` operands are required, the rest optional), how many are required, and the run
/// (operands after the flag -> exit code). The table `OPTIONS` is the only dispatch. A run returns
/// its own exit code or the error text: only `main` prints it.
struct Opt {
    flag: &'static str,
    help: &'static str,
    operands: &'static str,
    required: usize,
    /// True = operands past `required` are the option's own list (`...` in `operands`); false = a
    /// surplus operand is a usage error before the run starts (no operand is ignored).
    tail: bool,
    run: fn(&[String]) -> Result<i32, String>,
}

/// A run that takes one output directory: `fn(&Path) -> Result<(), String>`; exit 0 when it ends.
macro_rules! dir_opt {
    ($flag:expr, $help:expr, $f:path) => {
        Opt {
            flag: $flag,
            help: $help,
            operands: "<out_dir>",
            required: 1,
            tail: false,
            run: |a| $f(Path::new(&a[0])).map(|()| 0),
        }
    };
}

const OPTIONS: [Opt; 15] = [
    dir_opt!(
        "--product",
        "the product screens (scope, stopped, menu, About, measurements, GEN, DMM) as product_<name>.png",
        product_render
    ),
    // uirender --hor-tag <out_dir>: the HOR cell's acquisition tag, low-pass off / on x unfocused /
    // focused x Sa / Pk / HR x dual / single channel, as `<name>_1x.png` and `<name>_4x.png` (the
    // 4x picture is the nearest-neighbour enlargement).
    dir_opt!(
        "--hor-tag",
        "the HOR cell's acquisition tag in every combination, <name>_1x.png and <name>_4x.png",
        hor_tag_render
    ),
    // uirender --screens <out_dir>: the reference screens (`ui::screens::ALL`: key, palette,
    // reserved ..), one `<name>.png` each.
    dir_opt!(
        "--screens",
        "the reference screens of ui::screens::ALL, <name>.png each",
        screens_render
    ),
    Opt {
        flag: "--frame",
        help: "the picture of a FRAME? dump",
        operands: "<dump.txt> <out.png>",
        required: 2,
        tail: false,
        run: |a| frame_render(Path::new(&a[0]), Path::new(&a[1])).map(|()| 0),
    },
    Opt {
        flag: "--read-bar",
        help: "the four bar slots of a FRAME? dump as one JSON line",
        operands: "<dump.txt>",
        required: 1,
        tail: false,
        run: |a| read_bar::run(Path::new(&a[0])).map(|()| 0),
    },
    dir_opt!(
        "--bar-dumps",
        "the menu bar of the product menus as FRAME? dumps (<name>.txt) and pictures",
        bar_dumps_render
    ),
    dir_opt!(
        "--uic-dumps",
        "the menu scenes of the unit checks as dumps, pictures and an index",
        uic_dumps::run
    ),
    Opt {
        flag: "--shot",
        help: "the picture of a SCREENSHOT dump",
        operands: "<dump.txt> <out.png>",
        required: 2,
        tail: false,
        run: |a| shot_render(Path::new(&a[0]), Path::new(&a[1])).map(|()| 0),
    },
    // GEN screen check: uirender --gen <out_prefix> [KEY | GEN=<args>]... -> the GEN screen after
    // the keys / console GEN commands (in order) from the fw's power-up GenUi: <out_prefix>.png,
    // <out_prefix>.565 (u16 LE RGB565 per pixel, key pixels = 0) + the Gen setting.
    // `GEN=SQU,1000,1000,0,HZ` = console `GEN SQU 1000 1000 0 HZ`, `GEN=OFF` = `GEN OFF`; every
    // form of the fw console GEN parser (console crate) is taken: `GEN=RAMP,1.5,1000,0,HZ,SYM=250`,
    // `GEN=PULS,10,1000,DUTY=100,RISE=40,FALL=40`.
    // `GENUI=<GENUI? reply>` (one argument, the whole console reply line) = the page state the unit
    // reads back (selected row, alternate fields, window, digit cursors, output note), taken where
    // it stands (put it after the GEN=). `GENMOD=<GEN MOD? reply>` = the modulation settings the
    // unit reads back (mode and the active mode's values, drawn in the Mod rows), as the raw record
    // the fw sends (`GENMOD=%GENMOD 1 2710 3e8 0`) or its text
    // (`GENMOD=GEN MOD SWEEP stop 10000 time 1000 LIN`); put it after the GEN= (the burst period is
    // judged against the carrier). `NOTE=<NOTE? reply>` = the note line the unit shows (the GEN
    // limit notes "Max 2.500 Vpp at 50 Ohm".., the scope key note; `GENUI?` does not carry them);
    // drawn over the page as the fw does (white hint: the reply has no tone, the notes on the GEN
    // page are refusals); `NOTE - -` = none.
    Opt {
        flag: "--gen",
        help: "the GEN screen after keys and console GEN commands: <out_prefix>.png and .565",
        operands: "<out_prefix> [KEY | GEN=<args> | GENUI=<GENUI? reply> | GENMOD=<GEN MOD? record or text> | NOTE=<NOTE? reply>]...",
        required: 1,
        tail: true,
        run: |a| gen_render(&a[0], &a[1..]).map(|()| 0),
    },
    // Scope page check: uirender --scope <out_prefix> <SETUP? reply>... -> the scope page (menu
    // closed, no overlay) from the scope state the fw reads back with the console `SETUP?`,
    // followed by the `SETUP2?` reply (required: mres, pk, ln1, ln2, cf; FFT view, REF slots, Mask,
    // Invert / Hold / Refresh; fixture defaults for what the replies do not carry) and the
    // `SETUP3?` reply (the held states' detail; required only while a `ui` flag of the SETUP2?
    // reply is up). Each reply is ONE argument, in either form: the raw record as the fw sends it
    // (`%SETUP peak f 1 ..`, `%SETUP2 5eb ..`, `%SETUP3 5 12345 ..`, console reply/keys.rs) or the
    // text the PC decoder `rawrec` makes of it (`SETUP tb 15 ..`; the unit scripts feed that); both
    // forms fill the same `ScopeState` (`raw_record` turns a record into the text, one parser reads
    // both). A cut record (`~` mark), a record with too few / too many words or a word out of range
    // ends with the error `SCOPE error ..` on stderr (exit 1). An argument
    // `FOCUS <CH1|CH2|HOR|TRIG|CURSOR|FFT>` (the console `FOCUS?` reply) draws that key focus
    // (absent = the power-up CH1): <out_prefix>.png, <out_prefix>.565 (u16 LE RGB565 per pixel; 0 =
    // key pixels = the FPGA layers, and the `mode` + `status` text slots = the trigger status and
    // the battery / USB icon, which SETUP? does not read back).
    Opt {
        flag: "--scope",
        help: "the scope page from SETUP? / SETUP2? / SETUP3? replies: <out_prefix>.png and .565",
        operands: "<out_prefix> <SETUP? reply>... [FOCUS <name>] [SET <name> <n>]... (one argument per reply: a text reply as the PC tools rebuild it (`SETUP tb ..`, a note's double space survives) or the raw record as the fw sends it (`%SETUP ..`, `%SETUP2 ..`, `%SETUP3 ..`); words are joined by single spaces)",
        required: 2,
        tail: true,
        run: |a| scope_run(a).map(|()| 0),
    },
    // DMM screen check: uirender --dmm <out_prefix> <hex byte>... [/ <hex byte>...]... -> the DMM
    // screen after the raw frame payloads in order (a lone "/" separates frames; each as the fw's
    // DMM? console logs it, bytes after "f "), from dmm::Session::new(): <out_prefix>.png (no slow
    // PIX? dump). a frame sequence (a measuring frame, then one that measures nothing) renders the
    // page the fw shows after both.
    Opt {
        flag: "--dmm",
        help: "the DMM screen after raw frame payloads: <out_prefix>.png",
        operands: "<out_prefix> <hex byte>... [/ <hex byte>...]... [HOLD] [NOTE=<text>]",
        required: 1,
        tail: true,
        run: |a| dmm_render(&a[0], &a[1..]).map(|()| 0),
    },
    // The product screens of the `Group::Fresh` scenes (scene.rs)
    // against the saved reference pictures `ref/fresh_check/*.png` per `ui::Code` pixel, no mask;
    // diff PNGs into <out_dir>; exit 0 = every screen equal.
    Opt {
        flag: "--fresh-check",
        help: "the product screens against the saved reference pictures, exit 0 = all equal",
        operands: "<out_dir>",
        required: 1,
        tail: false,
        run: |a| fresh_check(Path::new(&a[0])),
    },
    // Regenerate the `--fresh-check` reference pictures from today's product render (a deliberate
    // look change).
    Opt {
        flag: "--fresh-ref",
        help: "save today's product screens as the --fresh-check reference pictures",
        operands: "",
        required: 0,
        tail: false,
        run: |_| fresh_ref().map(|()| 0),
    },
    // (30h review): the ui crate's layout rects / rows / columns as one JSON object on stdout
    // (`{"rects": {"module.item": [numbers]}}`), read by the unit checkers fresh_unit / d37_rows /
    // uic_unit.
    Opt {
        flag: "--rects",
        help: "the layout rects of the ui crate as one JSON object on stdout",
        operands: "",
        required: 0,
        tail: false,
        run: |_| {
            rects_json();
            Ok(0)
        },
    },
    // uirender --model-bar <spec.txt>: the four tray cells of a spec drawn by ui::tray (the
    // product's cell primitive), as a `F <y> <320 hex codes>` dump on stdout; the host fakes of the
    // unit scripts draw their menu bar with it.
    Opt {
        flag: "--model-bar",
        help: "the four tray cells of a spec drawn by ui::tray, as an F-row dump on stdout",
        operands: "<spec.txt>",
        required: 1,
        tail: false,
        run: |a| model_bar(Path::new(&a[0])).map(|()| 0),
    },
];

/// `--model-bar`: the spec has one line per cell, `title<TAB>value<TAB>selected<TAB>chevron`
/// (`selected`, `chevron` = 0 / 1; at most four lines, a missing or empty line is the empty cell).
/// The cells are drawn through `ui::tray::ground` and `ui::tray::cell` over an empty frame; the
/// output is every row of the picture as `F <y> <hex digit per column>`.
fn model_bar(spec: &Path) -> Result<(), String> {
    let text =
        fs::read_to_string(spec).map_err(|e| format!("model-bar: {}: {e}", spec.display()))?;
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
    Ok(())
}

/// `--rects`: `ui::rects::entries` as JSON (names are `module.item`, values integer lists; the key
/// order is the emit order).
fn rects_json() {
    let mut out = String::from("{\"rects\": {");
    let mut first = true;
    ui::rects::entries(&mut |name, v| {
        let nums: Vec<String> = v.iter().map(|n| n.to_string()).collect();
        out += &format!(
            "{}\n  {}: [{}]",
            if first { "" } else { "," },
            json::quote(name),
            nums.join(", ")
        );
        first = false;
    });
    println!("{out}\n}}}}");
}

fn main() {
    // A reader that closed stdout (`uirender --bar-dumps <dir> | head`) ends the run as the SIGPIPE
    // does (status 141 in a shell), never as a success: Rust starts a program with SIGPIPE ignored
    // (a write then fails with EPIPE and `println!` panics), so the default action is put back.
    #[cfg(unix)]
    {
        extern "C" {
            fn signal(signum: i32, handler: usize) -> usize;
        }
        const SIGPIPE: i32 = 13; // Linux
        const SIG_DFL: usize = 0;
        // SAFETY: `signal` of the C library with a valid signal number and SIG_DFL, before any
        // other thread exists.
        unsafe {
            signal(SIGPIPE, SIG_DFL);
        }
    }
    let args: Vec<String> = env::args().collect();
    if args.get(1).is_some_and(|a| a == "--help") {
        println!("usage: uirender <option> <operands>");
        for o in &OPTIONS {
            println!("  {} {}\n      {}", o.flag, o.operands, o.help);
        }
        exit(0);
    }
    if let Some(opt) = args.get(1).and_then(|a| OPTIONS.iter().find(|o| o.flag == a)) {
        let operands = &args[2..];
        if operands.len() < opt.required || (!opt.tail && operands.len() > opt.required) {
            eprintln!("usage: uirender {} {}", opt.flag, opt.operands);
            exit(2);
        }
        match (opt.run)(operands) {
            Ok(code) => exit(code),
            Err(e) => {
                eprintln!("uirender: {e}");
                exit(1);
            }
        }
    }
    // An option this binary does not know (stale build), or none: usage, never an output directory
    // named after the argument.
    match args.get(1) {
        Some(a) => eprintln!("uirender: unknown option {a} (stale binary? rebuild in mcu/host)"),
        None => eprintln!("usage: uirender <option> <operands> (options: the OPTIONS table)"),
    }
    exit(2);
}
