//! `--gen`: the generator screen from console arguments and `GEN ...?` replies.
use crate::raw_record;
use crate::render;
use crate::screens::{path_err, write_565, write_png};
use std::path::Path;

/// What the fw console makes of one input line (`console::Console`, the parser the unit runs),
/// given to `then`.
fn console_line<R>(line: &str, then: impl FnOnce(console::Action) -> R) -> R {
    let mut c = console::Console::new();
    for b in line.bytes() {
        let _ = c.feed(b);
    }
    then(c.feed(b'\n'))
}

/// `GEN=<args>` (comma separated, `OFF` = GEN OFF) as the console line `GEN <args with spaces>`:
/// the fw console parser itself
/// (`console::Console`, every form of its `GEN` command: fractional Hz, `BITS<p>`, `SYM=` / `DUTY=`
/// / `RISE=` / `FALL=`, same
/// ranges and refusals) and its `console::args::gen_args` result (the one the fw console_gen uses).
/// `Ok(None)` = `GEN OFF`.
fn gen_of_args(args: &str) -> Result<Option<scope_core::gen::Gen>, String> {
    use console::{Action, DeviceCmd};
    console_line(&format!("GEN {}", args.replace(',', " ")), |action| match action {
        Action::Device(DeviceCmd::Gen(g)) => Ok(g),
        _ => Err(format!(
            "GEN={args}: the console refuses it (GEN <SIN|SQU|RAMP|PULS|ARB0..15|FILE1..8|BITS<p>> \
                <Hz> <mVpp> [<offset mV> [<ohm>|HZ]] [SYM=|DUTY=|RISE=|FALL=..] | OFF)"
        )),
    })
}

/// Console `GEN` command as the GEN screen takes it (`GenUi::take`: the screen shows what the
/// console set); see `gen_of_args`.
fn gen_console(
    s: &mut ui::gen_screen::GenSettings,
    g: &mut ui::gen_screen::GenUi,
    args: &str,
) -> Result<(), String> {
    let gen = gen_of_args(args)?;
    g.take(s, gen.as_ref());
    Ok(())
}

/// The console `GENUI?` reply (console reply/keys.rs gen_ui) as the state it printed.
fn genui_of_reply(reply: &str) -> Result<ui::gen_screen::GenUiState, String> {
    use ui::gen_screen::GenNote;
    let bad = |what: &str| format!("GENUI reply {reply:?}: {what}");
    let r = reply.trim_end().strip_prefix("GENUI ").ok_or_else(|| bad("no GENUI word"))?;
    let (head, note) = r.split_once(" nt ").ok_or_else(|| bad("no nt"))?;
    let w: Vec<&str> = head.split(' ').collect();
    let [ks, sel, ka, alt, kc, sc, kd, dg, kmd, md] = w[..] else { return Err(bad("word count")) };
    if [ks, ka, kc, kd, kmd] != ["sel", "alt", "sc", "dg", "md"] {
        return Err(bad("field names"));
    }
    let num = |t: &str, what: &str| t.parse::<u8>().map_err(|_| bad(what));
    let mut digit = [0i8; scope_core::gen_settings::FIELDS];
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
    let text = if note == "-" { "" } else { note };
    let note = GenNote::ALL.into_iter().find(|n| n.text() == text).ok_or_else(|| bad("nt"))?;
    Ok(ui::gen_screen::GenUiState {
        sel: num(sel, "sel")?,
        alt: num(alt, "alt")?,
        scroll: num(sc, "sc")?,
        digit,
        mdig,
        note,
    })
}

/// The console `GEN MOD?` reply (console reply/device.rs gen_mod: the record `%GENMOD <mode> <hex
/// words>` as the fw sends it, or its text
/// `GEN MOD <mode> ..` as the PC tools rebuild it, `raw_record`) as the `GEN MOD <mode>..` set
/// command it reads back
/// (`GEN MOD SWEEP stop 5000 time 2500 LOG` = `GEN MOD SWEEP 5000 2500 LOG`), parsed by the fw
/// console parser itself.
pub(crate) fn genmod_of_reply(reply: &str) -> Result<console::GenModCmd, String> {
    use console::{Action, DeviceCmd};
    let bad = |what: &str| format!("GENMOD reply {reply:?}: {what}");
    let text = raw_record::text_of_operand(reply).map_err(|e| format!("GENMOD reply: {e}"))?;
    let reply = text.as_str();
    let w: Vec<&str> = reply.split_whitespace().collect();
    let [g, m, mode, rest @ ..] = &w[..] else { return Err(bad("word count")) };
    if [*g, *m] != ["GEN", "MOD"] {
        return Err(bad("not a GEN MOD? reply"));
    }
    // `<key> <value>` pairs (stop/time, depth/rate, dev/rate, cycles/period); a sweep's LIN|LOG
    // stands alone: keep the values
    let mut vals: Vec<&str> = rest.iter().skip(1).step_by(2).copied().collect();
    if *mode == "SWEEP" {
        vals.extend(rest.get(4).copied());
    }
    let args = vals.join(" ");
    let line =
        if *mode == "OFF" { "GEN MOD OFF".to_string() } else { format!("GEN MOD {mode} {args}") };
    console_line(&line, |action| match action {
        Action::Device(DeviceCmd::GenMod(Some(cmd))) => Ok(cmd),
        _ => Err(bad(&format!("the console refuses {line:?}"))),
    })
}

/// The console `NOTE?` reply (console reply/keys.rs note: `NOTE <tag|-> <text|->`) as the note slot
/// it printed; None = no note.
/// The reply has no tone: the notes on the GEN page are refusals (limit notes, scope key note),
/// white hints.
fn note_of_reply(reply: &str) -> Result<Option<ui::note::Note>, String> {
    let bad = |what: &str| format!("NOTE reply {reply:?}: {what}");
    let r = reply.trim_end().strip_prefix("NOTE ").ok_or_else(|| bad("no NOTE word"))?;
    let (_tag, text) = r.split_once(' ').ok_or_else(|| bad("no text field"))?;
    Ok((text != "-").then(|| ui::note::Note::showing(text, ui::note::Tone::Hint)))
}

/// The read-back modulation on the GEN settings: the fw's own mapping (`GenModCmd::apply`), then
/// the burst period as
/// the unit holds it (the reply is what it holds; re-clamping against the carrier here would redraw
/// a value the unit does not show).
fn apply_genmod(s: &mut ui::gen_screen::GenSettings, cmd: console::GenModCmd) {
    let mut m = *s.modulation();
    cmd.apply(&mut m, s.f_uhz());
    if let console::GenModCmd::Burst { period_us: Some(us), .. } = cmd {
        // the lower limit at the highest carrier (MAX_UHZ) is at or below the unit's own one, so
        // the held value passes unchanged
        m.set_burst_period_us(us, scope_core::gen::MAX_UHZ);
    }
    s.set_modulation(m);
}

/// GEN screen check helper: the GEN screen after `keys` (Key names as on the console; `GEN=<args>`
/// = a console GEN
/// command, see `gen_console`; `GENUI=<reply>` = the read-back page state, see `genui_of_reply`;
/// `GENMOD=<reply>`, see `genmod_of_reply`; `NOTE=<reply>` = the note line, see `note_of_reply`)
/// from `GenUi::new()`. An operand the parsers refuse is an error.
pub(crate) fn gen_render(prefix: &str, keys: &[String]) -> Result<(), String> {
    let (mut s, mut g) = (ui::gen_screen::GenSettings::new(), ui::gen_screen::GenUi::new());
    let mut note = None;
    for k in keys {
        if let Some(args) = k.strip_prefix("GEN=") {
            gen_console(&mut s, &mut g, args)?;
            continue;
        }
        if let Some(reply) = k.strip_prefix("GENUI=") {
            g.set_state(&genui_of_reply(reply)?);
            continue;
        }
        if let Some(reply) = k.strip_prefix("GENMOD=") {
            apply_genmod(&mut s, genmod_of_reply(reply)?);
            continue;
        }
        if let Some(reply) = k.strip_prefix("NOTE=") {
            note = note_of_reply(reply)?;
            continue;
        }
        let key =
            ui::menu::Key::from_name(k.as_bytes()).ok_or_else(|| format!("unknown key {k}"))?;
        let _ = g.key(&mut s, key);
    }
    let f = render(|b| {
        ui::gen_screen::draw(b, &ui::gen_screen::view(&s, &g));
        if let Some(n) = &note {
            n.draw(b);
        }
    });
    let png = format!("{prefix}.png");
    write_png(&f, Path::new(&png), 1).map_err(path_err(Path::new(&png)))?;
    // The USB plug + battery are live power state no GEN read-back carries (USB
    // plug on external power = 107 px): 0 in the .565 like the key pixels
    let in_power = |x: usize, y: usize| ui::rects::POWER_ICONS.contains(x as i32, y as i32);
    let (keyed, _) = write_565(prefix, &f, in_power)?;
    println!("GEN on={} keyed={} {:?}", s.on, keyed, s.gen());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scope_cmd::focus_of_reply;
    use ui::code_rgb565;
    use ui::note::Message;
    use ui::{HEIGHT, WIDTH};

    #[test]
    fn genmod_reply_round_trips_and_draws() {
        use scope_core::gen_settings::{GenMod, ModMode};
        let reply = |m: &GenMod| {
            let mut l = console::Line::new();
            l.say(console::reply::device::gen_mod(m));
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
                m.set_f2_hz(900); // below the deviation limit at the 1 kHz carrier (RECHECK-MOD-LIMIT)
                m.set_rate_dhz(40);
            }),
            (ModMode::Burst, |m| {
                m.set_count(7, 1_000_000_000);
                m.set_manual(false);
                m.set_burst_period_us(123_456, 1_000_000_000);
            }),
            (ModMode::Burst, |m| m.set_manual(true)),
            // the unit's carrier is not in the reply: this period is below the 7-cycle limit at the
            // power-up carrier and above it at the highest one (the value the unit holds)
            (ModMode::Burst, |m| {
                m.set_count(7, scope_core::gen::MAX_UHZ);
                m.set_manual(false);
                m.set_burst_period_us(3_000, scope_core::gen::MAX_UHZ);
            }),
        ] {
            let mut m = GenMod::new();
            set(&mut m);
            m.set_mode(mode);
            let text = reply(&m);
            let mut s = ui::gen_screen::GenSettings::new();
            apply_genmod(&mut s, genmod_of_reply(&text).unwrap_or_else(|e| panic!("{e}")));
            let (a, b) = (*s.modulation(), m);
            assert_eq!((a.mode(), a.log(), a.manual()), (b.mode(), b.log(), b.manual()), "{text}");
            let shown = |g: &GenMod| match g.mode() {
                ModMode::Off => [0; 3],
                ModMode::Sweep => [g.f2_hz(), g.sweep_time_ms(), 0],
                ModMode::Am => [u32::from(g.depth()), g.rate_dhz(), 0],
                ModMode::Fm => [g.f2_hz(), g.rate_dhz(), 0],
                ModMode::Burst => {
                    [u32::from(g.count()), if g.manual() { 0 } else { g.burst_period_us() }, 0]
                }
            };
            assert_eq!(shown(&a), shown(&b), "{text}");
            // the page: with the read-back = the page of the modulation itself; without = the
            // power-up Off page
            let gu = ui::gen_screen::GenUi::new();
            s0.set_modulation(m);
            let own = render(|f| ui::gen_screen::draw(f, &ui::gen_screen::view(&s0, &gu)));
            let read = render(|f| ui::gen_screen::draw(f, &ui::gen_screen::view(&s, &gu)));
            assert!(
                (0..HEIGHT).all(|y| (0..WIDTH).all(|x| own.get(x, y) == read.get(x, y))),
                "{text}"
            );
            seen.push(read);
        }
        // the six pages differ pairwise at least from the Off page (the Mod row and the mode's
        // rows)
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

    /// The fw's `NOTE?` reply (console reply::keys::note) of every GEN limit note parses back to
    /// the note text, and the page drawn with
    /// it differs from the one without (the refused-limit note on the unit, none in the host render
    /// = the gap); `NOTE - -` = no note.
    #[test]
    fn note_reply_round_trips_and_draws() {
        let reply = |n: &ui::note::Note| {
            let mut l = console::Line::new();
            l.say(console::reply::keys::note(n.tag(), n.text()));
            String::from_utf8(l.as_bytes().to_vec()).unwrap()
        };
        let (s, g) = (ui::gen_screen::GenSettings::new(), ui::gen_screen::GenUi::new());
        let bare = render(|b| ui::gen_screen::draw(b, &ui::gen_screen::view(&s, &g)));
        let mut n = ui::note::Note::new();
        assert!(note_of_reply(&reply(&n)).unwrap().is_none());
        assert!(note_of_reply("NOTE - -").unwrap().is_none());
        for (i, message) in [
            Message::GenLimit { max_mv: 2500, ohm: Some(50) },
            Message::GenLimit { max_mv: 5000, ohm: None },
            Message::GenOffsetLimit { max_mv: 250 },
            Message::GenEdge,
            Message::GenFreqMax { max_uhz: 25_000_000_000_000, shape: "Sine" },
            Message::GenFreqMin,
        ]
        .into_iter()
        .enumerate()
        {
            let mut n = ui::note::Note::new();
            assert!(n.show(0, message));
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
        n.show(0, Message::GenLimit { max_mv: 2500, ohm: Some(50) });
        let want = "NOTE - Max 2.500Vpp at 50\u{3a9}";
        assert_eq!(reply(&n).trim_end(), want);
        assert!(note_of_reply("GENUI sel 0").is_err());
        assert!(note_of_reply("NOTE -").is_err());
    }

    /// The fw's `GENUI?` reply (console reply::keys::gen_ui) parses back to the state it printed
    /// (note with spaces, every
    /// field moved off its power-up value), and the `FOCUS?` names to the focus; a moved selection
    /// draws a different GEN page.
    #[test]
    fn genui_and_focus_replies_round_trip() {
        let reply = |st: &ui::gen_screen::GenUiState| {
            let mut l = console::Line::new();
            l.say(console::reply::keys::gen_ui(st));
            String::from_utf8(l.as_bytes().to_vec()).unwrap()
        };
        let mut st = ui::gen_screen::GenUi::new().state();
        assert_eq!(genui_of_reply(&reply(&st)).unwrap(), st);
        st.sel = 3;
        st.alt = 5;
        st.scroll = 1;
        st.digit[0] = -7;
        st.mdig = [0xab, 0, 0x10, 0xff];
        st.note = ui::gen_screen::GenNote::NoCal;
        assert_eq!(genui_of_reply(&reply(&st)).unwrap(), st);
        assert!(genui_of_reply("GENUI sel 3").is_err());
        assert!(genui_of_reply("FOCUS CH1").is_err());
        use scope_core::focus::Focus;
        for (n, f) in [
            ("CH1", Focus::Channel(scope_core::channel::ChannelId::Ch1)),
            ("CH2", Focus::Channel(scope_core::channel::ChannelId::Ch2)),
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
            gen_console(&mut s, &mut g, "PULS,1000,1000,0,HZ").unwrap();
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

    /// `uirender --gen` `GEN=<args>` yields what the fw console parser yields (the same
    /// `console::Console` line parse and
    /// `gen_args` result the fw console_gen uses): fractional Hz, the shape keywords, the
    /// defaults and the refusals.
    #[test]
    fn gen_console_args_are_the_console_parser() {
        use scope_core::gen::{Arb, Gen, Load, Shape};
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
        // refusals of console::args::gen_args: range, digits, keyword of another shape, positional
        // after a keyword, repeats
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
}
