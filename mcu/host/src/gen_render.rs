//! `--gen`: the generator screen from keys, the `GENUI` line and the `NOTE?` reply.
use crate::render;
use crate::screens::{put_png, write_565};
use std::path::Path;

/// The `GENUI` line that the unit tools build from the scope's memory, as the state it names.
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

/// GEN screen check helper: the GEN screen after `keys` (Key names as on the console;
/// `GENUI=<reply>` = the read-back page state, see `genui_of_reply`; `NOTE=<reply>` = the note
/// line, see `note_of_reply`; `MODEL=<tag>`, `FREQ=<Hz>`) from `GenUi::new()`. An operand the
/// parsers refuse is an error.
pub(crate) fn gen_render(prefix: &str, keys: &[String]) -> Result<(), String> {
    let (mut s, mut g) = (ui::gen_screen::GenSettings::new(), ui::gen_screen::GenUi::new());
    let mut note = None;
    let mut generator = scope_core::model::TOP_GENERATOR;
    for k in keys {
        if let Some(tag) = k.strip_prefix("MODEL=") {
            generator = scope_core::model::Model::of_tag(tag.to_string().leak()).profile.generator;
            continue;
        }
        if let Some(hz) = k.strip_prefix("FREQ=") {
            let hz: u32 = hz.parse().map_err(|e| format!("{k}: {e}"))?;
            s.set(scope_core::gen_settings::Field::Freq, i64::from(hz) * 1_000_000);
            continue;
        }
        if let Some(reply) = k.strip_prefix("GENUI=") {
            g.set_state(&genui_of_reply(reply)?);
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
        let mut view = ui::gen_screen::view(&s, &g);
        view.out_of_spec = s.out_of_spec(generator);
        ui::gen_screen::draw(b, &view);
        if let Some(n) = &note {
            n.draw(b);
        }
    });
    let png = format!("{prefix}.png");
    put_png(&f, Path::new(&png))?;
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
            Message::GenLevelsChanged,
            Message::GenEdgesChanged,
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

    /// The `GENUI` line that the unit tools build from the scope's memory gives the state it names
    /// (every field moved off its power-up value, a note with spaces), and the `FOCUS?` names give
    /// the focus; a moved selection draws a different GEN page.
    #[test]
    fn genui_and_focus_replies_round_trip() {
        const POWER_UP: &str =
            "GENUI sel 0 alt 0 sc 0 dg 3,-3,0,-1,-1,-1,1,-4,1,-9,-9,0,1,0 md 23,12,13,30 nt -";
        const MOVED: &str = "GENUI sel 3 alt 5 sc 1 dg -7,-3,0,-1,-1,-1,1,-4,1,-9,-9,0,1,0 \
                             md ab,00,10,ff nt No gen cal";
        let mut st = ui::gen_screen::GenUi::new().state();
        assert_eq!(genui_of_reply(POWER_UP).unwrap(), st);
        st.sel = 3;
        st.alt = 5;
        st.scroll = 1;
        st.digit[0] = -7;
        st.mdig = [0xab, 0, 0x10, 0xff];
        st.note = ui::gen_screen::GenNote::NoCal;
        assert_eq!(genui_of_reply(MOVED).unwrap(), st);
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
            let (s, mut g) = (ui::gen_screen::GenSettings::new(), ui::gen_screen::GenUi::new());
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

    /// The note of a limit is the product rule `GenUi::limit_message` for every limit: the offset
    /// and frequency limits show, not the amplitude limit alone.
    #[test]
    fn every_limit_a_key_runs_into_has_its_note() {
        use ui::menu::Key::{Down, F1, F2, F4, Left, Up};
        for (keys, text) in [
            (&[F4, Up, Up][..], "Max 2.500Vpp at 50\u{3a9}"),
            (&[F4, F4, Left, Up], "Max offset 0.750V at this amplitude"),
            (&[Down], "Min 0.1Hz"),
            (&[F2, Down], "Max 30.000MHz for Sine"),
            (&[F2, F1, Down], "Max 6.000MHz for Square"),
            (&[F4, Down], "At limit"),
        ] {
            let (mut s, mut g) = (ui::gen_screen::GenSettings::new(), ui::gen_screen::GenUi::new());
            for k in keys {
                let _ = g.key(&mut s, *k);
            }
            let mut note = ui::note::Note::new();
            note.show(0, g.limit_message(&s).expect("a limit"));
            assert_eq!(note.text(), Some(text), "{keys:?}");
        }
    }
}
