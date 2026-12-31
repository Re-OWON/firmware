//! The arbitrary-wave file reader and load job (files::arb) on the RAM drive; the table each load
//! leaves = the FPGA table model (gen_ptr -> address 0, gen_jump one-shot, gen_data at the address
//! then address + 1 mod 1024) compared with scope_core::gen::point over an in-memory copy of the
//! expected samples.
extern crate std;
use super::{Ram, file, ram, without};
use crate::arb::{ArbLoad, ArbPass, Link, Start, Take, samples_of};
use crate::arb_text::{Dec, Parser};
use crate::{FileName, FileResult, LEND_DEADLINE_MS, SECTOR};
use fat::Volume;
use fpgamap::gen;
use fpgamap::regs::addr;
use scope_core::gen::{Gen, GenCal, Load, POINTS, TABLE_LEN, point};
use std::{format, string::String, vec, vec::Vec};

use crate::test_drive::record::TABLE;
const STAIR: &[u8] = include_bytes!("../../../testdata/arb_staircase.csv");
const STAIR_POINTS: &str = include_str!("../../../testdata/arb_staircase_points.txt");

type Bus = fpga_model::RegFile;

fn cal() -> GenCal {
    GenCal::parse(TABLE).unwrap()
}

/// The built-in table of `g` uploaded in one go (`gen::Upload`; fpgamap's tests hold it against the
/// points in address order); the output on.
fn render_table(b: &mut Bus, cal: &GenCal, g: &Gen) -> scope_core::gen::GenRegs {
    let (mut upload, mut at) = (gen::Upload::new(), 0);
    upload.start(b);
    while at < TABLE_LEN {
        at = upload.render(b, g, at, || false);
    }
    upload.finish(b, cal, g, true, &mut gen::Applied::default())
}

fn gen() -> Gen {
    Gen { load: Load::HighZ, ..Gen::default() }
}

/// The FPGA table after `writes` (generator block: next_index + 1 in POINT_BITS = 10 bits).
fn table_of(writes: &[(u8, u16)]) -> Vec<Option<(u16, u8)>> {
    let (mut t, mut at, mut jump) = (vec![None; POINTS], 0usize, 0u8);
    for &(reg, v) in writes {
        match reg {
            addr::CMD_GEN_RESTART => at = 0,
            addr::GEN_JUMP => jump = v as u8,
            addr::GEN_DATA => {
                t[at] = Some((v, jump));
                (at, jump) = ((at + 1) % POINTS, 0);
            }
            _ => {}
        }
    }
    t
}

/// Independent mapping (the clause, exact integers): sample i = (v[floor(i N / 8192)] - min) x
/// 16383 / (max - min).
fn reference(vals: &[i64]) -> Vec<u16> {
    let n = vals.len() as i128;
    let (lo, hi) =
        (i128::from(*vals.iter().min().unwrap()), i128::from(*vals.iter().max().unwrap()));
    (0..TABLE_LEN as i128)
        .map(|i| {
            ((i128::from(vals[(i * n / TABLE_LEN as i128) as usize]) - lo) * 16383 / (hi - lo))
                as u16
        })
        .collect()
}

/// The expected table of samples `s`: scope_core::gen::point over the in-memory copy.
fn points(s: &[u16]) -> Vec<Option<(u16, u8)>> {
    (0..POINTS).map(|k| Some(point(|i| s[i], k))).collect()
}

fn mem_samples(text: &[u8]) -> Result<Vec<u16>, FileResult> {
    let mut out = vec![0u16; TABLE_LEN];
    let mut next = 0;
    samples_of(text, |i, c| {
        assert_eq!(i, next, "samples in order");
        out[i] = c;
        next += 1;
    })?;
    assert_eq!(next, TABLE_LEN);
    Ok(out)
}

/// `bytes` as root file `name` (replacing it).
fn put(d: &mut Ram, name: &str, bytes: &[u8]) {
    without(d, name);
    let v = Volume::mount(d).unwrap();
    let mut s = [0u8; fat::SECTOR];
    let e = v.create_len(d, &mut s, "", name, bytes.len().max(1) as u32).unwrap();
    if bytes.is_empty() {
        v.shrink_file(d, &mut s, "", &e, 0).unwrap();
    }
    for (c, chunk) in bytes.chunks(fat::SECTOR).enumerate() {
        let mut b = [0u8; fat::SECTOR];
        b[..chunk.len()].copy_from_slice(chunk);
        v.write_block(d, "", &e, c as u32, &b).unwrap();
    }
    assert_eq!(file(d, name).unwrap(), bytes);
}

fn lines(vals: &[i64], end: &str) -> Vec<u8> {
    vals.iter().map(|v| format!("{v}{end}")).collect::<String>().into_bytes()
}

/// Start slot `slot` and poll every `step_ms` until it ends (finish on Ready); `each` = the drive
/// script per pass.
fn load(
    d: &mut Ram,
    b: &mut Bus,
    slot: u8,
    step_ms: u32,
    mut each: impl FnMut(&mut Ram, u32),
) -> (Result<(), FileResult>, u32) {
    let mut job = ArbLoad::new();
    assert_eq!(job.start(d, slot, false), Start::Started);
    assert!(job.active());
    assert_eq!(job.start(d, slot, false), Start::Busy, "a second start while one runs");
    let mut ms = 0;
    for pass in 0..100_000u32 {
        each(d, pass);
        match job.poll(d, b, ms) {
            ArbPass::Pending => {}
            ArbPass::Ready => {
                assert!(
                    job.finish(b, &cal(), &gen(), true, &mut gen::Applied::default()).is_some()
                );
                assert!(!job.active());
                return (Ok(()), ms);
            }
            ArbPass::Failed(note) => {
                assert!(!job.active());
                return (Err(note), ms);
            }
        }
        ms += step_ms;
    }
    panic!("the load never ended");
}

/// A load of `text` as ARB3.CSV that must succeed with table = point() over `expect`.
fn loads_to(text: &[u8], expect: &[u16]) {
    let (mut d, mut b) = (ram(), Bus::default());
    put(&mut d, "ARB3.CSV", text);
    let (r, _) = load(&mut d, &mut b, 3, 10, |_, _| {});
    assert_eq!(r, Ok(()));
    let w = b.writes();
    assert_eq!(
        w[..3],
        [(addr::GEN_ON, 0), (addr::GEN_OUTPUT, 0), (addr::CMD_GEN_APPLY, 1)],
        "output off while loading"
    );
    assert_eq!(
        w[w.len() - 3..],
        [(addr::GEN_OUTPUT, 1), (addr::GEN_ON, 1), (addr::CMD_GEN_APPLY, 1)],
        "the new table plays"
    );
    assert_eq!(
        w.iter().filter(|&&(x, _)| x == addr::GEN_DATA).count(),
        POINTS + 1,
        "placeholder + 1024 points"
    );
    assert_eq!(table_of(&w), points(expect), "all 1024 stored points and jump flags");
    assert_eq!(mem_samples(text).unwrap(), expect, "the in-memory reader agrees");
}

#[test]
fn arb_load_size() {
    let n = core::mem::size_of::<ArbLoad>();
    std::println!("ArbLoad {n} B");
    // 108 B + the preview: the parser keeps a `,` and a `;` reading of the line (read byte by byte)
    assert!(n <= 108 + core::mem::size_of::<scope_core::gen::TablePreview>());
}

#[test]
fn arb_n_2_1000_8192_65536_through_the_drive() {
    loads_to(b"-3\r\n5\r\n", &reference(&[-3, 5]));
    for n in [1000usize, 8192, 65536] {
        let vals: Vec<i64> = (0..n as i64).map(|i| (i * 7919) % 10007 - 5000).collect();
        loads_to(&lines(&vals, "\r\n"), &reference(&vals));
    }
}

#[test]
fn arb_staircase_equals_the_oracle_points() {
    let (mut d, mut b) = (ram(), Bus::default());
    put(&mut d, "ARB1.CSV", STAIR);
    assert_eq!(load(&mut d, &mut b, 1, 10, |_, _| {}).0, Ok(()));
    let t = table_of(&b.writes());
    let got: Vec<String> = t
        .iter()
        .enumerate()
        .map(|(k, p)| format!("{k} {} {}", p.unwrap().0, p.unwrap().1))
        .collect();
    let want: Vec<&str> = STAIR_POINTS.lines().filter(|l| !l.is_empty()).collect();
    assert_eq!(want.len(), POINTS);
    for k in 0..POINTS {
        assert_eq!(got[k], want[k], "line {k}");
    }
    // the dump for the host oracle script (`--check <file>`)
    let path = std::env::temp_dir().join("arb_staircase_rust_points.txt");
    std::fs::write(&path, got.join("\n") + "\n").unwrap();
    std::println!("dumped {}", path.display());
    let mut vals = vec![0i64; 500];
    vals.extend([30; 300]);
    vals.extend([100; 200]);
    assert_eq!(mem_samples(STAIR).unwrap(), reference(&vals));
}

#[test]
fn arb_number_forms_lines_and_fields() {
    let want = reference(&[0, 30, 100, -20]);
    for text in [
        &b"0\n30\n100\n-20\n"[..],
        b"0\r\n30\r\n100\r\n-20",         // CRLF, no end on the last line
        b"+0\n3e1\n1.0E+2\n-2e1\n",       // sign, exponent
        b"-0\n.3E2\n100.\n-.2e+2\n",      // fraction forms
        b"0.000\n0.0030\n1e-2\n-0.002\n", // all x 1e-4: the same table
        b"  0\n\t30 \n100V\n-20 mV\n",    // blanks, text after the number
        b"Header,x\n\nindex,CH1\n,5\n# 7\n0\n30\n100\n-20\n", // lines not starting with a number
        // last numeric field; '5e' = 5 then text: field x not numeric
        b"1,0\n2,99,30\n3,100,abc\n4,-20V,\n5e,x\n",
        b"0\n30\n100\n-20e\n", // 'e' without digits: the mantissa
        b"0\n000000000030.00000000000\n100\n-20\n", // leading / trailing zeros past 9 digits
    ] {
        let got = mem_samples(text);
        if text.starts_with(b"1,0") {
            // the last line '5e,x': first field numeric, 'x' is not: 5 counts -> 5 values
            assert_eq!(got.unwrap(), reference(&[0, 30, 100, -20, 5]));
            continue;
        }
        assert_eq!(got.unwrap(), want, "{}", String::from_utf8_lossy(text));
    }
    // 9 significant digits kept: 1234567891 and 1234567899 read equal
    assert_eq!(mem_samples(b"1234567891\n1234567899\n"), Err(FileResult::BadFile));
    assert_eq!(mem_samples(b"1.5e300\n-2.5e-300\n").unwrap(), reference(&[1, 0]));
}

/// The values of `text` in pass 1, read in chunks of `cut` bytes.
fn values(text: &[u8], cut: usize) -> Vec<Dec> {
    values_by(Parser::new(), text, cut)
}

/// The values `p` reads in `text`, in chunks of `cut` bytes.
fn values_by(mut p: Parser, text: &[u8], cut: usize) -> Vec<Dec> {
    let mut v = Vec::new();
    for (i, part) in text.chunks(cut).enumerate() {
        p.run(part, (i + 1) * cut >= text.len(), |line| {
            v.push(line.value);
            true
        });
    }
    v
}

/// Each `text` has the values of its `same_as`, cut into chunks of every length.
fn lines_read_as(cases: &[(&[u8], &[u8])]) {
    lines_read_by(Parser::new(), cases);
}

/// `lines_read_as` for the lines as `p` reads them.
fn lines_read_by(p: Parser, cases: &[(&[u8], &[u8])]) {
    for (text, same_as) in cases {
        let want = values(same_as, same_as.len());
        for cut in 1..=text.len() {
            assert_eq!(
                values_by(p, text, cut),
                want,
                "{}, chunks of {cut}",
                String::from_utf8_lossy(text)
            );
        }
    }
}

/// A line that holds a `;` is a `;`-separated one: `,` and `.` are both the decimal point, the last
/// numeric field counts; a line without `;` is read as a comma line. Every chunk cut (the `;` may
/// come after a `,`) gives the same values.
#[test]
fn arb_semicolon_lines_use_the_decimal_comma() {
    lines_read_as(&[
        (&b"0;0.5\n"[..], &b"0.5\n"[..]),
        (b"0;0,5\n", b"0.5\n"),
        (b"1;-1,5e-3\n", b"-1.5e-3\n"),
        (b"0,5;0,7\n", b"0.7\n"),
        (b"0,5;0,7", b"0.7\n"),            // the file ends inside the line
        (b"Time;Volt\n0;0,5\n", b"0.5\n"), // a header line with `;` is skipped
        (b"x;1,5\n2;3,5\n", b"3.5\n"),     // the first field is no number: the line is skipped
        (b"1;2,5;3,25\r\n", b"3.25\n"),
        (b"0,5\n", b"5\n"), // no `;`: the last comma field
        (b"1,2,3\n", b"3\n"),
        (b"0.5\n1,0.25\n", b"0.5\n0.25\n"),
        (b"0;0,5 3\n", b"0.5\n"), // blanks do not end a field of a `;` line
    ]);
    // through the drive: a German spreadsheet's staircase (index; value with a decimal comma)
    let vals: Vec<i64> = (0..1000).map(|i| (i / 100) * 10).collect();
    let text: String = vals.iter().enumerate().map(|(i, v)| format!("{i};{v},0\n")).collect();
    loads_to(text.as_bytes(), &reference(&vals));
}

/// A file with a tab or spaces between its columns plays the value, not the index (a ramp).
#[test]
fn arb_blanks_before_a_number_separate_fields() {
    lines_read_as(&[
        (&b"0\t0.5\n"[..], &b"0.5\n"[..]),
        (b"0 0.5\n", b"0.5\n"),
        (b"  0 \t  -.5e1  \r\n", b"-5\n"),
        (b"0\t+3\t-2", b"-2\n"), // the file ends inside the line
        (b"\xEF\xBB\xBF0\t0.5\n", b"0.5\n"),
        (b"0, 0.5\n1 , 0.7\n", b"0.5\n0.7\n"),
        (b"0\tabc\t0.5\n", b"0.5\n"),
        (b"Time 1\tCH 2\n0\t0.5\n", b"0.5\n"), // a header line with numbers is skipped
        // text after a number is no field
        (b"0,-1.23 V\n", b"-1.23\n"),
        (b"0,-1.23V\n", b"-1.23\n"),
        (b"0 s\t-1.23 V\n", b"-1.23\n"),
        (b"0.5 -\n0.7 .\n", b"0.5\n0.7\n"),
    ]);
    let vals: Vec<i64> = (0..1000).map(|i| (i * 7919) % 1007 - 500).collect();
    for sep in ["\t", "  "] {
        let text: String =
            vals.iter().enumerate().map(|(i, v)| format!("{i}{sep}{v}e-3\r\n")).collect();
        loads_to(text.as_bytes(), &reference(&vals));
    }
}

/// A file with decimal commas plays its values, not the digits after the comma, also with whole
/// values between them and with an index in a column of its own; an index before a `,` stays one.
#[test]
fn arb_decimal_comma_without_a_semicolon() {
    lines_read_by(
        Parser::with_decimal_comma(true),
        &[
            (&b"0,5\n1\n-0,3 \r\n"[..], &b"0.5\n1\n-0.3\n"[..]),
            (b"0\t0,5\n1\t-0,3", b"0.5\n-0.3\n"),
            (b"0,5\t \t0,7\n0 s\t1,25\r\n", b"0.7\n1.25\n"),
            (b"0\t1\n0\t0.5\n", b"1\n0.5\n"),
            (b"1,5E-3\n-1,5e3 \r\n0\t2,5E+2\n1,5E1 7", b"1.5e-3\n-1.5e3\n2.5e2\n7\n"),
        ],
    );
    for (text, vals) in [
        (&b"0,5\n0,7\n-0,3\n"[..], &[5i64, 7, -3][..]),
        (b"-0,3\r\n0,5 \r\n1,25", &[-30, 50, 125]),
        (b"\xEF\xBB\xBFVolt\n,5\n1,5\n\n-2,5\n", &[15, -25]), // skipped lines do not count
        (b"3,5\n2,5\n1,5\n", &[35, 25, 15]),
        // the integers are an index, whatever its start
        (b"0,5\n1,7\n2,3\n", &[5, 7, 3]),
        (b"-1,5\n0,7\n1,3\n", &[5, 7, 3]),
        (b"999998,5\n999999,7\n1000000,3\n", &[5, 7, 3]),
        // whole values, as a spreadsheet writes 1,0; without them these integers rise by 1
        (b"0,5\n1\n0,7\n", &[5, 10, 7]),
        (b"0\n0,5\n1\n1,5\n2\n", &[0, 5, 10, 15, 20]),
        (b"0,5\n1,5\n2\n", &[5, 15, 20]),
        (b"3\n1\n2\n", &[3, 1, 2]),
        // an index in a column of its own, also where the values' integers rise by 1
        (b"0\t0,5\n1\t-0,3\n2\t1\n", &[5, -3, 10]),
        (b"0\t0,5\n1\t1,5\n2\t2,5\n", &[5, 15, 25]),
        (b"0\t0.5\n1\t-0.3\n", &[5, -3]),
        // with an exponent, and then no index line
        (b"0,5\n1,5\n2,5E-1\n", &[50, 150, 25]),
        (b"0,5E-1 \r\n1,7e-1\r\n2,3E-1\r\n", &[5, 17, 23]),
        // a `,` before a blank separates, and with it every `,` of the file
        (b"0, 0.5\n1, -0.3\n", &[5, -3]),
        (b"0, 0,5\n1, 0,7\n", &[5, 7]),
        // one value line of another form, also the last one: the `,` separates
        (b"4,5\n4,7\n4,-3\n", &[5, 7, -3]),
        (b"4,5\n4,7\n4, 3\n", &[5, 7, 3]),
        (b"4,5\n4,7\n4,3 V\n", &[5, 7, 3]),
        (b"4,5\n4,7\n4,3E0 V\n", &[5, 7, 3]),
        (b"4,5\n4,7\n4,3E-\n", &[5, 7, 3]),
        (b"0.1,5\n4,7\n4,3\n", &[5, 7, 3]),
        (b"4,5\n4,7\n4,9,3\n", &[5, 7, 3]),
        (b"4,5\n4,7\n4,3\nend;\n", &[5, 7, 3]), // a `;` in the file
    ] {
        let name = String::from_utf8_lossy(text);
        assert_eq!(mem_samples(text).unwrap(), reference(vals), "{name}");
    }
    // through the drive, the lines cut at the cluster ends
    let vals: Vec<i64> = (0..3000).map(|i| (i * 7919) % 3999 - 1999).collect();
    let decimal = |v: &i64| {
        let sign = if *v < 0 { "-" } else { "" };
        format!("{sign}{},{:03}\r\n", v.abs() / 1000, v.abs() % 1000)
    };
    loads_to(vals.iter().map(decimal).collect::<String>().as_bytes(), &reference(&vals));
    // as a spreadsheet writes them: no zeros at the end, whole values without the comma
    let short = |v: &i64| {
        let text = decimal(v);
        String::from(text.trim_end().trim_end_matches('0').trim_end_matches(','))
    };
    let vals: Vec<i64> = vals.iter().map(|v| v / 100 * 100).collect();
    let rows = vals.iter().map(|v| short(v) + "\r\n");
    loads_to(rows.collect::<String>().as_bytes(), &reference(&vals));
    let rows = vals.iter().enumerate().map(|(i, v)| format!("{i}\t{}\r\n", short(v)));
    loads_to(rows.collect::<String>().as_bytes(), &reference(&vals));
    let whole: Vec<i64> = vals.iter().map(|v| v.abs()).collect();
    let text: String = whole.iter().enumerate().map(|(i, v)| format!("{},{v}\n", i + 7)).collect();
    loads_to(text.as_bytes(), &reference(&whole));
}

/// A sine computed in a spreadsheet with decimal commas plays like the file with decimal points:
/// its zero crossing is written `1,22464679914735E-16`. In one column and beside a time column.
#[test]
fn arb_sine_of_a_spreadsheet_with_decimal_commas() {
    // 15 digits, no zeros at the end, small values with an exponent
    let cell = |v: f64| {
        let sci = format!("{v:.14e}");
        let (digits, exp) = sci.split_once('e').unwrap();
        let exp: i32 = exp.parse().unwrap();
        let trim = |s: &str| String::from(s.trim_end_matches('0').trim_end_matches('.'));
        if v == 0.0 {
            String::from("0")
        } else if exp < -4 {
            format!("{}E{exp:03}", trim(digits))
        } else {
            trim(&format!("{v:.*}", (14 - exp) as usize))
        }
    };
    for time in [false, true] {
        let row = |i: u32| {
            let v = cell((f64::from(i) / 500.0 * std::f64::consts::PI).sin());
            if time { format!("{}\t{v}\r\n", cell(f64::from(i) / 1000.0)) } else { v + "\r\n" }
        };
        let points: String = (0..1000).map(row).collect();
        let commas = points.replace('.', ",");
        assert!(commas.contains("1,22464679914735E-16\r\n"));
        loads_to(commas.as_bytes(), &mem_samples(points.as_bytes()).unwrap());
        // the lines around the zero crossing, cut everywhere
        let part = |text: &str| text.lines().skip(498).take(5).collect::<Vec<_>>().join("\r\n");
        lines_read_by(
            Parser::with_decimal_comma(true),
            &[(part(&commas).as_bytes(), part(&points).as_bytes())],
        );
    }
}

#[test]
fn arb_bad_counts_and_ranges() {
    for text in [&b""[..], b"5\n", b"header\nx\n", b"7\n7\n7.0\n70e-1\n"] {
        assert_eq!(
            mem_samples(text),
            Err(FileResult::BadFile),
            "{}",
            String::from_utf8_lossy(text)
        );
    }
    let vals: Vec<i64> = (0..65_537).map(|i| i % 3).collect();
    let text = lines(&vals, "\n");
    assert_eq!(mem_samples(&text), Err(FileResult::BadFile), "N > 65536");
    for (name_text, slot) in [(&b""[..], 2u8), (b"5\r\n", 3), (b"7\n7\n", 4), (&text[..], 5)] {
        let (mut d, mut b) = (ram(), Bus::default());
        put(&mut d, &format!("ARB{slot}.CSV"), name_text);
        let (r, _) = load(&mut d, &mut b, slot, 10, |_, _| {});
        assert_eq!(r, Err(FileResult::BadFile));
        assert!(
            b.writes().is_empty(),
            "a bad file leaves the running output alone: {:?}",
            b.writes()
        );
    }
}

/// The caller replays the previous shape only when the table is lost: not after a file that never
/// got past the count, but after a load that wrote table words, or one asked for while the table
/// was already lost. The preview of the file that still plays stays.
#[test]
fn arb_table_lost_only_after_a_table_write() {
    let (mut d, mut b, mut job) = (ram(), Bus::default(), ArbLoad::new());
    let end = |job: &mut ArbLoad, d: &mut Ram, b: &mut Bus| loop {
        let r = job.poll(d, b, 0);
        if r != ArbPass::Pending {
            return r;
        }
    };
    put(&mut d, "ARB1.CSV", STAIR);
    put(&mut d, "ARB2.CSV", b"5\r\n");
    assert_eq!(job.start(&mut d, 1, false), Start::Started);
    assert_eq!((end(&mut job, &mut d, &mut b), job.table_lost()), (ArbPass::Ready, true));
    job.finish(&mut b, &cal(), &gen(), true, &mut gen::Applied::default()).unwrap();
    let (n, shown) = (b.writes().len(), *job.preview());
    for lost in [false, true] {
        assert_eq!(job.start(&mut d, 2, lost), Start::Started);
        assert_eq!(end(&mut job, &mut d, &mut b), ArbPass::Failed(FileResult::BadFile));
        assert_eq!((job.table_lost(), b.writes().len()), (lost, n));
        assert!(*job.preview() == shown, "the preview of the file that plays");
    }
}

/// A UTF8 byte order mark at the file start is ignored (a spreadsheet's "CSV UTF8" file), in both
/// passes; EF BB BF anywhere else, or a cut one, is text like any other (the line starts with no
/// number: skipped).
#[test]
fn arb_leading_byte_order_mark_is_ignored() {
    const BOM: &[u8] = b"\xEF\xBB\xBF";
    let cat = |parts: &[&[u8]]| parts.concat();
    let count = |text: &[u8], cut: usize| values(text, cut).len();
    let with = cat(&[BOM, b"1.5\n2\n"]);
    for cut in 1..=with.len() {
        assert_eq!(count(&with, cut), 2, "BOM + two lines, chunks of {cut}");
    }
    assert_eq!(
        count(&cat(&[b"1.5\n", BOM, b"2\n3\n"]), 3),
        2,
        "a BOM after the first line stays text: that line is skipped"
    );
    assert_eq!(count(&cat(&[BOM, BOM, b"1.5\n2\n"]), 4), 1, "only the first BOM is ignored");
    assert_eq!(count(&cat(&[b"\xEF\xBB", b"1.5\n2\n"]), 4), 1, "a cut BOM is text");
    assert_eq!(count(&cat(&[b"x,", BOM, b"1.5\n2\n"]), 4), 1);
    // through the drive (pass 1 count / range and pass 2 table): the same table as without the mark
    let mut vals = vec![0i64; 500];
    vals.extend([30; 300]);
    vals.extend([100; 200]);
    loads_to(&cat(&[BOM, &lines(&vals, "\n")]), &reference(&vals));
    loads_to(&cat(&[BOM, b"Time,CH1\r\n", STAIR]), &reference(&vals));
    assert_eq!(
        mem_samples(&cat(&[BOM, b"0\n30\n100\n-20\n"])).unwrap(),
        reference(&[0, 30, 100, -20])
    );
}

#[test]
fn arb_line_cut_at_every_cluster_boundary() {
    let text: &[u8] =
        b"Time,CH1\r\n0.001,-1.25e-3V\r\n0.002,+.5\r\n3,7,abc\r\n12345.678e-2\n-0\r\n";
    let whole = values(text, text.len());
    assert_eq!(whole.len(), 5);
    for cut in 1..text.len() {
        assert_eq!(values(text, cut), whole, "chunks of {cut}");
    }
    // through the drive: a header that shifts every line across the 4096 B cluster ends
    let mut vals = vec![0i64; 500];
    vals.extend([30; 300]);
    vals.extend([100; 200]);
    for shift in [1usize, 2, 3, 4, 5, 4093, 4095] {
        let mut t = vec![b'#'; shift];
        t.extend_from_slice(b"\r\n");
        t.extend_from_slice(STAIR);
        loads_to(&t, &reference(&vals));
        let mut lf = vec![b'h'; shift];
        lf.push(b'\n');
        lf.extend(lines(&vals, "\n"));
        loads_to(&lf, &reference(&vals));
    }
}

/// The text crate::csv_text::Csv writes for `samples` (header + one 'index,volts' row each),
/// cluster by cluster.
fn csv_text(samples: &[i8]) -> Vec<u8> {
    let csv = crate::csv_text::Csv {
        ch: scope_core::channel::ChannelId::Ch1,
        freq_milli_hz: Some(1_000_000),
        period_ps: Some(1_000_000_000),
        pkpk_uv: Some(2_000_000),
        mean_uv: None,
        pos_uv: 0,
        probe: 10,
        amp: false,
        uv_per_code: 40_000,
        interval_ps: 4_000,
        samples,
    };
    super::text(&csv)
}

#[test]
fn arb_files_written_by_csv_text() {
    // display window (300 rows) and whole record (K64: 65536 rows; RecordExport = the same header +
    // Csv rows)
    for n in [300usize, 65_536] {
        let codes: Vec<i8> = (0..n).map(|i| (((i * 37) % 201) as i32 - 100) as i8).collect();
        let text = csv_text(&codes);
        assert!(text.starts_with(b"Channel"));
        // the rows print code x 0.04 V with 2 decimals: the values are code x 4 (x 0.01 V)
        let vals: Vec<i64> = codes.iter().map(|&c| i64::from(c) * 4).collect();
        loads_to(&text, &reference(&vals));
    }
}

#[test]
fn arb_job_missing_busy_gone() {
    let cal = cal();
    // Missing: no file / no drive / slot out of range: nothing written, idle
    let (mut d, mut b) = (ram(), Bus::default());
    without(&mut d, "ARB6.CSV");
    let mut job = ArbLoad::new();
    assert_eq!(job.start(&mut d, 6, false), Start::Missing);
    assert_eq!(job.start(&mut d, 0, false), Start::Missing);
    assert_eq!(job.start(&mut d, 9, false), Start::Missing);
    d.present = false;
    assert_eq!(job.start(&mut d, 6, false), Start::Missing);
    assert!(!job.active() && b.writes().is_empty());
    assert_eq!(job.poll(&mut d, &mut b, 0), ArbPass::Pending);
    assert!(b.writes().is_empty(), "a poll after a Missing start writes nothing either");
    // Busy: lends refused for LEND_DEADLINE_MS (the start's lookup refused too: the polls look up)
    let (mut d, mut b) = (ram(), Bus::default());
    put(&mut d, "ARB7.CSV", STAIR);
    d.refuse = true;
    let (r, ms) = load(&mut d, &mut b, 7, 100, |_, _| {});
    assert_eq!((r, ms), (Err(FileResult::Busy), LEND_DEADLINE_MS));
    // the host lets go before the deadline: the load goes on
    let (mut d, mut b) = (ram(), Bus::default());
    put(&mut d, "ARB7.CSV", STAIR);
    d.refuse = true;
    let (r, _) = load(&mut d, &mut b, 7, 100, |d, pass| d.refuse = pass < 20);
    assert_eq!(r, Ok(()));
    // the entry gone in pass 2 (table words written): Bad file; the caller re-applies the previous
    // shape (fw Acquire::set_gen -> the pass renders it), which leaves the previous table again
    let (mut d, mut b) = (ram(), Bus::default());
    let vals: Vec<i64> = (0..8192).map(|i| i % 1000).collect();
    put(&mut d, "ARB8.CSV", &lines(&vals, "\n"));
    let (r, _) = load(&mut d, &mut b, 8, 10, |d, pass| {
        if pass == 12 {
            without(d, "ARB8.CSV");
        }
    });
    assert_eq!(r, Err(FileResult::BadFile));
    assert!(b.writes().iter().any(|&(x, _)| x == addr::GEN_DATA), "pass 2 had begun");
    let before = gen();
    render_table(&mut b, &cal, &before);
    let s: Vec<u16> =
        (0..TABLE_LEN).map(|i| scope_core::gen::sample(before.shape, before.f_uhz, i)).collect();
    assert_eq!(table_of(&b.writes()), points(&s), "the previous shape's table again");
    // the file changed between the passes (other length): Bad file
    let (mut d, mut b) = (ram(), Bus::default());
    put(&mut d, "ARB8.CSV", STAIR);
    let (r, _) = load(&mut d, &mut b, 8, 10, |d, pass| {
        if pass == 1 {
            put(d, "ARB8.CSV", b"1\n2\n3\n");
        }
    });
    assert_eq!(r, Err(FileResult::BadFile));
    let _ = SECTOR;
}

/// The link the generator write leaves for the pass: a request, a re-render, the running mirror.
#[test]
fn arb_link_request_output_off_running() {
    let mut l = Link::new();
    assert_eq!(l.take(true), Take::default());
    // a file slot asked for: no abort when idle, abort when a load runs; the request is cleared by
    // take
    for slot in 1..=8u8 {
        l.request(slot);
        assert_eq!(l.take(false), Take { slot: Some(slot), ..Take::default() });
        l.request(slot);
        assert_eq!(l.take(true), Take { abort: true, slot: Some(slot), ..Take::default() });
        assert_eq!(l.take(true), Take::default());
    }
    // a built-in table / output off: aborts a running load, no slot; it supersedes an earlier
    // request of the same pass
    l.output_off();
    assert_eq!(l.take(true), Take { abort: true, slot: None, ..Take::default() });
    l.output_off();
    assert_eq!(l.take(false), Take::default());
    l.request(4);
    l.output_off();
    assert_eq!(l.take(true), Take { abort: true, slot: None, ..Take::default() });
    // A built-in table to feed: render flag, aborts a running load / render, superseded by a later
    // request or output-off write, cleared by take
    l.render();
    assert_eq!(l.take(false), Take { render: true, ..Take::default() });
    l.render();
    assert!(l.pending());
    assert_eq!(l.take(true), Take { abort: true, render: true, slot: None, stale: false });
    assert!(!l.pending());
    l.render();
    l.request(2);
    assert_eq!(
        l.take(false),
        Take { slot: Some(2), stale: true, ..Take::default() },
        "the render was never taken"
    );
    l.render();
    l.output_off();
    assert_eq!(l.take(true), Take { abort: true, ..Take::default() });
    l.request(2);
    l.render();
    assert_eq!(l.take(false), Take { render: true, ..Take::default() });
    // the later request wins over an earlier render
    l.output_off();
    l.request(6);
    assert_eq!(l.take(true), Take { abort: true, slot: Some(6), ..Take::default() });
    // the running mirror survives requests and takes
    assert!(!l.running());
    l.set_feed(gen::TableFeed::File);
    l.request(2);
    assert!(l.running());
    let _ = l.take(true);
    assert!(l.running());
    l.output_off();
    assert!(l.running());
    l.set_feed(gen::TableFeed::BuiltIn);
    assert!(!l.running());
}

/// Two Type changes before one files pass (a panel key in `pass_keys`, then console KEY lines in
/// `console_dispatch`, which runs every buffered line in one pass). ARB1 then ARB2 from built-in
/// 15: the second request overwrites the first (only slot 2 is taken), the app's revert lands on
/// ARB1, which the table never got: the take says stale, so the fw replays (requests ARB1, marked
/// `replayed`); ARB1 missing too = the revert of the revert (built-in 0) replays again (a render),
/// so the row never shows a Type the table does not hold.
#[test]
fn arb_link_two_requests_before_one_take_are_stale() {
    let mut l = Link::new();
    // one key per pass: never stale
    l.request(1);
    assert_eq!(l.take(false), Take { slot: Some(1), ..Take::default() });
    // two keys before one pass: only the last slot, stale (the fw replays the revert)
    l.request(1);
    l.request(2);
    assert_eq!(l.take(false), Take { slot: Some(2), stale: true, ..Take::default() });
    // the fw replay: set_gen(ARB1) = a request, then `replayed`; its failure replays too
    l.request(1);
    l.replayed();
    assert_eq!(l.take(false), Take { slot: Some(1), stale: true, ..Take::default() });
    // the replay of the revert of the revert: built-in 0 = output off + render; no slot, nothing
    // stale
    l.output_off();
    l.render();
    assert_eq!(l.take(false), Take { render: true, ..Take::default() });
    // a built-in Type key (render) then ARB3 in the same pass: the render was never taken
    l.output_off();
    l.render();
    l.request(3);
    assert_eq!(l.take(false), Take { slot: Some(3), stale: true, ..Take::default() });
    // stale survives an output-off write between the two, cleared by take
    l.request(1);
    l.output_off();
    l.request(2);
    assert_eq!(l.take(true), Take { abort: true, slot: Some(2), stale: true, ..Take::default() });
    assert_eq!(l.take(false), Take::default());
    // `replayed` without a pending slot (the replay wrote the output off): nothing
    l.output_off();
    l.replayed();
    assert_eq!(l.take(false), Take::default());
}

/// Rule 6: a re-render request during a load aborts it first; afterwards a whole table plays: the
/// built-in shape that was asked for (a built-in render writes all 1024 points again), or the newly
/// requested file after its own load.
#[test]
fn arb_abort_then_a_whole_table_plays() {
    let cal = cal();
    let vals: Vec<i64> = (0..8192).map(|i| i % 1000).collect();
    // `n` points written of the first file (pass 2 begun, not finished), the load aborted by the
    // pass that took the link
    let partial = |d: &mut Ram, b: &mut Bus| {
        let mut job = ArbLoad::new();
        assert_eq!(job.start(d, 1, false), Start::Started);
        let mut ms = 0;
        loop {
            assert_eq!(job.poll(d, b, ms), ArbPass::Pending);
            let n = b.writes().iter().filter(|&&(x, _)| x == addr::GEN_DATA).count();
            if n > 100 {
                break;
            }
            ms += 10;
        }
        assert!(job.active());
        job
    };
    // (a) a built-in shape: the write (Acquire::set_gen) first, then the pass aborts; no write
    // after the abort
    let (mut d, mut b) = (ram(), Bus::default());
    put(&mut d, "ARB1.CSV", &lines(&vals, "\n"));
    let mut job = partial(&mut d, &mut b);
    let mut link = Link::new();
    let want = gen();
    render_table(&mut b, &cal, &want);
    link.output_off();
    let t = link.take(job.active());
    assert_eq!(t, Take { abort: true, slot: None, ..Take::default() });
    job.abort();
    assert!(!job.active());
    let n = b.writes().len();
    assert_eq!(job.poll(&mut d, &mut b, 99), ArbPass::Pending);
    assert_eq!(b.writes().len(), n, "no write after the abort");
    let s: Vec<u16> =
        (0..TABLE_LEN).map(|i| scope_core::gen::sample(want.shape, want.f_uhz, i)).collect();
    assert_eq!(table_of(&b.writes()), points(&s), "the requested built-in table plays whole");
    assert_eq!(
        b.writes()[b.writes().len() - 3..],
        [(addr::GEN_OUTPUT, 1), (addr::GEN_ON, 1), (addr::CMD_GEN_APPLY, 1)]
    );
    // (b) another file slot: abort, start the new load, it ends with its own whole table
    let (mut d, mut b) = (ram(), Bus::default());
    put(&mut d, "ARB1.CSV", &lines(&vals, "\n"));
    put(&mut d, "ARB2.CSV", STAIR);
    let mut job = partial(&mut d, &mut b);
    let mut link = Link::new();
    link.request(2);
    let t = link.take(job.active());
    assert_eq!(t, Take { abort: true, slot: Some(2), ..Take::default() });
    job.abort();
    assert_eq!(job.start(&mut d, t.slot.unwrap(), false), Start::Started);
    assert_eq!(job.name(), FileName::Arb(1));
    let mut ms = 0;
    loop {
        match job.poll(&mut d, &mut b, ms) {
            ArbPass::Pending => ms += 10,
            ArbPass::Ready => break,
            ArbPass::Failed(n) => panic!("{n:?}"),
        }
    }
    assert!(job.finish(&mut b, &cal, &gen(), true, &mut gen::Applied::default()).is_some());
    assert_eq!(
        table_of(&b.writes()),
        points(&mem_samples(STAIR).unwrap()),
        "the second file's table, whole"
    );
    // (c) the file is missing at the request: the start refuses, nothing is written, the previous
    // shape was never touched
    let (mut d, mut b) = (ram(), Bus::default());
    without(&mut d, "ARB5.CSV");
    let mut job = ArbLoad::new();
    let mut link = Link::new();
    link.request(5);
    let t = link.take(job.active());
    assert_eq!(t, Take { abort: false, slot: Some(5), ..Take::default() });
    assert_eq!(job.start(&mut d, 5, false), Start::Missing);
    assert_eq!(job.poll(&mut d, &mut b, 0), ArbPass::Pending);
    assert!(b.writes().is_empty() && !job.active());
}

/// A finished load leaves the table's 150 preview columns and the slot in `ArbLoad::preview`; a
/// load that fails or is aborted leaves none.
#[test]
fn load_leaves_the_preview_table() {
    use scope_core::gen::PREVIEW_COLS;
    let (mut d, mut b) = (ram(), Bus::default());
    put(&mut d, "ARB3.CSV", STAIR);
    let mut job = ArbLoad::new();
    assert_eq!(job.start(&mut d, 3, false), Start::Started);
    assert_eq!(job.preview().slot(), 0);
    let mut ms = 0;
    while job.poll(&mut d, &mut b, ms) == ArbPass::Pending {
        ms += 10;
    }
    assert_eq!(job.preview().slot(), 3);
    let s = mem_samples(STAIR).unwrap();
    for c in 0..PREVIEW_COLS {
        let i = (c * TABLE_LEN).div_ceil(PREVIEW_COLS);
        assert_eq!(u16::from(job.preview().col(c)), s[i] >> 6, "column {c} = sample {i}");
    }
    // a built-in render that is superseded keeps the file preview (the GEN screen draws the
    // built-in from its setting; the next file request loads the file again)
    job.render_start(&mut b);
    job.abort();
    assert_eq!(job.preview().slot(), 3, "a render aborted: the preview stays");
    let mut job2 = ArbLoad::new();
    assert_eq!(job2.start(&mut d, 3, false), Start::Started);
    job2.abort();
    assert_eq!(job2.preview().slot(), 0, "aborted: no table");
    // the file gone in pass 2: failed, no table
    let (mut d, mut b) = (ram(), Bus::default());
    let vals: Vec<i64> = (0..8192).map(|i| i % 1000).collect();
    put(&mut d, "ARB8.CSV", &lines(&vals, "\n"));
    let mut job = ArbLoad::new();
    assert_eq!(job.start(&mut d, 8, false), Start::Started);
    let mut pass = 0;
    let r = loop {
        pass += 1;
        if pass == 12 {
            without(&mut d, "ARB8.CSV");
        }
        match job.poll(&mut d, &mut b, pass * 10) {
            ArbPass::Pending => {}
            r => break r,
        }
    };
    assert_eq!(r, ArbPass::Failed(FileResult::BadFile));
    assert_eq!(job.preview().slot(), 0);
}

/// A built-in table through the load job (`render_start` / `render_poll` / `finish`): one slice per
/// pass, active but not `loading` (settings edits do not wait), the table and registers
/// `render_table` leaves, and a restart (abort + render_start) writes the whole new table again.
#[test]
fn arb_render_over_passes_equals_the_upload_in_one_go() {
    let (cal, g) = (
        cal(),
        Gen {
            shape: scope_core::gen::Shape::Pulse { duty: 300, rise_ns: 40, fall_ns: 100 },
            ..gen()
        },
    );
    let mut want = Bus::default();
    let regs = render_table(&mut want, &cal, &g);
    let mut b = Bus::default();
    let mut job = ArbLoad::new();
    assert_eq!(job.render_poll(&mut b, &g, || false), ArbPass::Pending, "idle: nothing");
    // the time of a slice is up after 4 samples
    let slice = || {
        let mut samples = 0;
        move || {
            samples += 1;
            samples == 4
        }
    };
    job.render_start(&mut b);
    assert!(job.active() && job.rendering() && !job.loading());
    // a first attempt aborted half way (a new set_gen): the whole table is written again
    for _ in 0..40 {
        assert_eq!(job.render_poll(&mut b, &g, slice()), ArbPass::Pending);
    }
    job.abort();
    assert!(!job.active());
    job.render_start(&mut b);
    let (mut passes, mut worst) = (0, 0);
    loop {
        let n = b.writes().len();
        let r = job.render_poll(&mut b, &g, slice());
        worst = worst.max(b.writes().len() - n);
        passes += 1;
        if r == ArbPass::Ready {
            break;
        }
        assert_eq!(r, ArbPass::Pending);
    }
    assert!(passes >= TABLE_LEN / 8 / 4, "every point is a sample of its own: {passes}");
    assert!(worst <= 2 * 4, "a pass wrote {worst} words");
    assert_eq!(job.finish(&mut b, &cal, &g, true, &mut gen::Applied::default()), Some(regs));
    assert!(!job.active());
    assert_eq!(table_of(&b.writes()), table_of(&want.writes()));
    let w = b.writes();
    assert_eq!(w[w.len() - 8..], want.writes()[want.writes().len() - 8..], "settings, output on");
}
