//! The console grammar as one keyword table: every command line form in first-match order, packed at compile
//! time into the one named static `GRAMMAR` (its rodata section carries `console::parse`, so mcu/fw/memory.x places it
//! in the cold block with the other console literals; the `Row` list itself is a `const` and never reaches the image).
//! The interpreter is `parse::parse_line`; what a row's command does is its arm in `parse::build` (by `code`).
//! Order = the former domain parser order (Device, Device debug, Probe, Loop, Screen, Scpi, Keys, Selfcal, Shadow,
//! Record, Flash, Pages); a row under `#[cfg]` is in the grammar of that build only (console/Cargo.toml features).
//!
//! Packed row: `kind, code, key length, key bytes`; a non-EXACT row adds `error length, error bytes` (the reply
//! `<error>\r\n` of a refused argument); a DEC / HEX row adds the inclusive range `lo` (u16 LE), `hi` (24 bit LE).

/// The line equals the key.
pub(crate) const EXACT: u8 = 0;
/// The line starts with the key; `build` reads the argument (the rest of the line).
pub(crate) const REST: u8 = 1;
/// The line starts with the key; the rest is one decimal number in `lo..=hi` (else the row's error).
pub(crate) const DEC: u8 = 2;
/// As DEC, the number in hex (1..=8 digits, no prefix).
pub(crate) const HEX: u8 = 3;
/// The line starts with the key: always the row's error (`SCREENSHOT <junk>`, `FRAME?<junk>`).
pub(crate) const ERR: u8 = 4;

/// The command codes of the grammar (`parse::build` has one arm per code); declared once, numbered in order.
macro_rules! codes {
    ($($name:ident)*) => {
        #[allow(non_camel_case_types, clippy::upper_case_acronyms, dead_code)]
        #[repr(u8)]
        enum Code { $($name,)* }
        $( #[allow(dead_code)] pub(crate) const $name: u8 = Code::$name as u8; )*
    };
}

codes! {
    ID STAT FLAG BAT UP ARM DISARM REBOOT
    BAT_FORCE_OFF BAT_FORCE KEYS HANG DMM DMMUI DMMTX DMMPAT DMMPWR GENZ GEN_OFF GEN_Q GEN_MOD_Q GEN_TRIG GEN_MOD GEN BL SLEEPTEST
    FPGA DMA REG_Q REG DSET XR
    LOOP_STAT LOOP_BINS LOOP_STEPS LOOP_NS LOOP_SUMS LOOP_STAGES LOOP_SWEEP LOOP_BANDS LOOP_EV LOOP_READY LOOP_CLEAR
    XE SCREEN NOTE FOCUS GENUI REF SHOT FRAME SCREENSHOT SCREENSHOT_FLASH PIX XW SHOT_PACE
    SCPI
    KEY ACQ ACQ_N MEAS FFT_Q FFT_0 FFT_1 FFT_VIEW SETUP SETUP2 SETUP3 SLOT SLOT_CLR
    SCAL_CLEAR SCAL_Q SCAL_Q_CELL SCAL_SET SCAL_HALF SCAL_GAIN SCAL_TRIM FE PHASE_Q PHASE_SCAN PHASE_LOG PHASE
    SHADOW SHADOW_DEFER SHADOW_SPREAD SHADOW_SPREAD_N SHADOW_CHAIN SHADOW_CHAIN_N SHADOW_DEPTH SHADOW_LOOP_0 SHADOW_LOOP_1 SHADOW_LOOP_END
    SHADOW_LOOP_Q DECODE MASK ETS SHADOW_LOOP_FFT SHADOW_FFT SHADOW_Q SHADOWM
    RDUMP RTAKE
    SREAD S1ID RELOAD_A RELOAD_B S1CRC S1BUS S1E S1W
    SHADOWF SHADOWF_N SHADOWS SHADOWR SHADOWC
}

/// One grammar row before packing.
pub(crate) struct Row {
    kind: u8,
    code: u8,
    key: &'static [u8],
    err: &'static [u8],
    lo: u32,
    hi: u32,
}

const fn exact(key: &'static [u8], code: u8) -> Row {
    Row { kind: EXACT, code, key, err: b"", lo: 0, hi: 0 }
}
const fn rest(key: &'static [u8], code: u8, err: &'static [u8]) -> Row {
    Row { kind: REST, code, key, err, lo: 0, hi: 0 }
}
const fn dec(key: &'static [u8], code: u8, lo: u32, hi: u32, err: &'static [u8]) -> Row {
    Row { kind: DEC, code, key, err, lo, hi }
}
#[allow(dead_code)] // DMMTX only (debug-deep)
const fn hex(key: &'static [u8], code: u8, lo: u32, hi: u32, err: &'static [u8]) -> Row {
    Row { kind: HEX, code, key, err, lo, hi }
}
const fn err(key: &'static [u8], err: &'static [u8]) -> Row {
    Row { kind: ERR, code: 0, key, err, lo: 0, hi: 0 }
}

const ROWS: &[Row] = &[
    // Device (rescue set)
    exact(b"ID?", ID),
    exact(b"FLAG?", FLAG),
    exact(b"STAT?", STAT),
    exact(b"BAT?", BAT),
    exact(b"UP?", UP),
    exact(b"ARM", ARM),
    exact(b"DISARM", DISARM),
    exact(b"REBOOT", REBOOT),
    // Device (debug set)
    #[cfg(feature = "debug-cmds")]
    exact(b"BAT FORCE OFF", BAT_FORCE_OFF),
    #[cfg(feature = "debug-cmds")]
    dec(b"BAT FORCE ", BAT_FORCE, 1, 5000, b"ERR BAT FORCE <1..5000 mV>|OFF"),
    #[cfg(feature = "debug-deep")]
    exact(b"KEY?", KEYS),
    #[cfg(feature = "debug-cmds")]
    exact(b"HANG", HANG),
    #[cfg(feature = "debug-cmds")]
    exact(b"DMM?", DMM),
    #[cfg(feature = "debug-cmds")]
    exact(b"DMMUI?", DMMUI),
    #[cfg(feature = "debug-deep")]
    hex(b"DMMTX ", DMMTX, 0, 0xFF, b"ERR DMMTX <hex byte 0..FF>"),
    #[cfg(feature = "debug-deep")]
    dec(b"DMMPAT ", DMMPAT, 0, 7, b"ERR DMMPAT <0..7>"),
    #[cfg(feature = "debug-cmds")]
    dec(b"DMMPWR ", DMMPWR, 0, 1, b"ERR DMMPWR <0|1>"),
    #[cfg(feature = "debug-cmds")]
    rest(b"GENZ ", GENZ, b"ERR GENZ <-4096..4096>"),
    #[cfg(feature = "debug-cmds")]
    exact(b"GEN OFF", GEN_OFF),
    #[cfg(feature = "debug-cmds")]
    exact(b"GEN?", GEN_Q),
    #[cfg(feature = "debug-cmds")]
    exact(b"GEN MOD?", GEN_MOD_Q),
    #[cfg(feature = "debug-deep")]
    exact(b"GEN TRIG", GEN_TRIG),
    // `GEN MOD` alone or `GEN MOD <args>` (any other `GEN MOD..` goes on to `GEN `)
    #[cfg(feature = "debug-cmds")]
    rest(b"GEN MOD", GEN_MOD, b"ERR GEN MOD? | GEN MOD OFF | GEN MOD SWEEP <stop Hz> <time ms> [LIN|LOG] | GEN MOD AM <depth 0.1%> <rate 0.1Hz> | \
GEN MOD FM <dev Hz> <rate 0.1Hz> | GEN MOD BURST <cycles> <period us|MANUAL> | GEN TRIG"),
    #[cfg(feature = "debug-cmds")]
    rest(b"GEN ", GEN, b"ERR GEN OFF | GEN <SIN|SQU|RAMP|PULS|ARB0..15|FILE1..8> <Hz[.dddddd]> <mVpp> [<offset mV> [<ohm>|HZ]] [SYM=<permille>] [DUTY=<permille> RISE=<ns> FALL=<ns>]"),
    #[cfg(feature = "debug-deep")]
    dec(b"BL ", BL, 0, 1000, b"ERR duty 0..1000"),
    // The sleep-current test for an inline USB meter (app::sleeptest)
    #[cfg(feature = "debug-cmds")]
    dec(b"SLEEPTEST ", SLEEPTEST, 0, 600, b"ERR SLEEPTEST <delay s 0..600>"),
    // Probe
    exact(b"FPGA?", FPGA),
    #[cfg(feature = "debug-cmds")]
    exact(b"DMA?", DMA),
    #[cfg(feature = "debug-cmds")]
    dec(b"REG? ", REG_Q, 0, 255, b"ERR register 0..255"),
    #[cfg(feature = "debug-cmds")]
    rest(b"REG ", REG, b"ERR REG <0..255> <0..65535>"),
    // DSET takes 0 or 6..=10 (`build` refuses 1..=5)
    #[cfg(feature = "debug-deep")]
    dec(b"DSET ", DSET, 0, 10, b"ERR DSET <0|6..10>"),
    #[cfg(feature = "debug-deep")]
    dec(b"XR ", XR, 1, crate::XR_MAX_READS, b"ERR XR <1..250000>"),
    // Loop
    #[cfg(feature = "debug-cmds")]
    exact(b"LOOP?", LOOP_STAT),
    #[cfg(feature = "debug-cmds")]
    exact(b"LOOP BINS?", LOOP_BINS),
    #[cfg(feature = "debug-cmds")]
    exact(b"LOOP STEPS?", LOOP_STEPS),
    #[cfg(feature = "debug-cmds")]
    exact(b"LOOP NS?", LOOP_NS),
    #[cfg(feature = "debug-cmds")]
    exact(b"LOOP SUMS?", LOOP_SUMS),
    #[cfg(feature = "debug-cmds")]
    exact(b"LOOP STAGES?", LOOP_STAGES),
    #[cfg(feature = "debug-cmds")]
    exact(b"LOOP SWEEP?", LOOP_SWEEP),
    #[cfg(feature = "debug-deep")]
    exact(b"LOOP BANDS?", LOOP_BANDS),
    #[cfg(feature = "debug-cmds")]
    exact(b"LOOP EV?", LOOP_EV),
    #[cfg(feature = "debug-cmds")]
    exact(b"LOOP READY?", LOOP_READY),
    #[cfg(feature = "debug-cmds")]
    exact(b"LOOP CLEAR", LOOP_CLEAR),
    // Screen
    #[cfg(feature = "debug-cmds")]
    exact(b"XE", XE),
    #[cfg(feature = "debug-cmds")]
    dec(b"SCREEN ", SCREEN, 0, ui::screens::ALL.len() as u32 - 1, b"ERR screen number"),
    #[cfg(feature = "debug-cmds")]
    exact(b"NOTE?", NOTE),
    #[cfg(feature = "debug-cmds")]
    exact(b"FOCUS?", FOCUS),
    #[cfg(feature = "debug-cmds")]
    exact(b"GENUI?", GENUI),
    #[cfg(feature = "debug-cmds")]
    exact(b"REF?", REF),
    #[cfg(feature = "debug-cmds")]
    exact(b"SHOT?", SHOT),
    #[cfg(feature = "debug-cmds")]
    exact(b"FRAME?", FRAME),
    #[cfg(feature = "debug-cmds")]
    exact(b"SCREENSHOT", SCREENSHOT),
    #[cfg(feature = "debug-deep")]
    exact(b"SCREENSHOT FLASH", SCREENSHOT_FLASH),
    #[cfg(feature = "debug-deep")]
    err(b"SCREENSHOT", b"ERR SCREENSHOT [FLASH]"),
    #[cfg(all(feature = "debug-cmds", not(feature = "debug-deep")))]
    err(b"SCREENSHOT", b"ERR SCREENSHOT takes no argument"),
    #[cfg(feature = "debug-cmds")]
    err(b"FRAME?", b"ERR FRAME? takes no argument"),
    #[cfg(feature = "debug-cmds")]
    dec(b"PIX? ", PIX, 0, (ui::WIDTH * ui::HEIGHT) as u32 - 16, b"ERR pixel 0..76784"),
    #[cfg(feature = "debug-cmds")]
    rest(b"XW ", XW, b"ERR XW <dset 4..10> <frames 1..2> [<seed>] [N|D]"),
    #[cfg(feature = "debug-deep")]
    dec(b"SHOT? ", SHOT_PACE, 0, fpgamap::glass::display::MAX_PACE_US, b"ERR pace 0..10 us"),
    // Scpi (`SCPI <msg>`: the message is `Console::scpi_message`)
    #[cfg(feature = "debug-cmds")]
    rest(b"SCPI ", SCPI, b""),
    // Keys
    #[cfg(feature = "debug-cmds")]
    rest(b"KEY ", KEY, b"ERR HOLD <1..10000 ms>"),
    #[cfg(feature = "debug-cmds")]
    exact(b"ACQ", ACQ),
    #[cfg(feature = "debug-cmds")]
    dec(b"ACQ ", ACQ_N, 0, 34, b"ERR timebase 0..34"),
    #[cfg(feature = "debug-cmds")]
    rest(b"MEAS? ", MEAS, b"ERR channel 1..2"),
    #[cfg(feature = "debug-cmds")]
    exact(b"FFT?", FFT_Q),
    #[cfg(feature = "debug-cmds")]
    exact(b"FFT 0", FFT_0),
    #[cfg(feature = "debug-cmds")]
    exact(b"FFT 1", FFT_1),
    #[cfg(feature = "debug-cmds")]
    rest(b"FFT 1 ", FFT_VIEW, b"ERR FFT 1 <RECT|HANN|FLAT> <1|2|3> <ss> <zoom> <start> <N|A|M> <k> <lin> <mark> <ref> <gain>"),
    #[cfg(feature = "debug-cmds")]
    exact(b"SETUP?", SETUP),
    #[cfg(feature = "debug-cmds")]
    exact(b"SETUP2?", SETUP2),
    #[cfg(feature = "debug-cmds")]
    exact(b"SETUP3?", SETUP3),
    #[cfg(feature = "debug-cmds")]
    exact(b"SLOT?", SLOT),
    #[cfg(feature = "debug-cmds")]
    dec(b"SLOT CLR ", SLOT_CLR, 1, 8, b"ERR SLOT CLR 1..8"),
    // Selfcal
    #[cfg(feature = "debug-deep")]
    exact(b"SCAL CLEAR", SCAL_CLEAR),
    #[cfg(feature = "debug-cmds")]
    exact(b"SCAL?", SCAL_Q),
    #[cfg(feature = "debug-cmds")]
    rest(b"SCAL? ", SCAL_Q_CELL, b"ERR SCAL? <1|2> <LO|HI|BW|AD|MI>"),
    #[cfg(feature = "debug-cmds")]
    rest(b"SCAL SET ", SCAL_SET, b"ERR SCAL SET <1|2> <range 0..15> <LO|HI|BW|MI> <code -4096..4096>"),
    #[cfg(feature = "debug-cmds")]
    rest(b"SCAL HALF? ", SCAL_HALF, b"ERR SCAL HALF? <1|2> <range 4..13> [SWEEP]"),
    #[cfg(feature = "debug-cmds")]
    dec(b"SCAL GAIN ", SCAL_GAIN, 1, 2, b"ERR SCAL GAIN <1|2>"),
    #[cfg(feature = "debug-cmds")]
    dec(b"SCAL TRIM ", SCAL_TRIM, 1, 2, b"ERR SCAL TRIM <1|2>"),
    #[cfg(feature = "debug-cmds")]
    exact(b"FE?", FE),
    #[cfg(feature = "debug-cmds")]
    exact(b"PHASE?", PHASE_Q),
    #[cfg(feature = "debug-cmds")]
    exact(b"PHASE SCAN", PHASE_SCAN),
    #[cfg(feature = "debug-deep")]
    dec(b"PHASE LOG? ", PHASE_LOG, 0, 21, b"ERR page 0..21"),
    #[cfg(feature = "debug-cmds")]
    dec(b"PHASE ", PHASE, 0, 63, b"ERR PHASE <0..63>|SCAN"),
    // Shadow
    #[cfg(feature = "debug-cmds")]
    exact(b"SHADOW", SHADOW),
    #[cfg(feature = "debug-deep")]
    rest(b"SHADOW DEFER", SHADOW_DEFER, b"ERR SHADOW DEFER <0|1|2>"),
    #[cfg(feature = "debug-deep")]
    exact(b"SHADOW SPREAD", SHADOW_SPREAD),
    #[cfg(feature = "debug-deep")]
    dec(b"SHADOW SPREAD ", SHADOW_SPREAD_N, crate::SHADOW_SPREAD_MIN_US, 99_999, b"ERR SHADOW SPREAD [3000..99999]"),
    #[cfg(feature = "debug-deep")]
    exact(b"SHADOW CHAIN", SHADOW_CHAIN),
    #[cfg(feature = "debug-deep")]
    dec(b"SHADOW CHAIN ", SHADOW_CHAIN_N, 0, 1, b"ERR SHADOW CHAIN [0|1]"),
    // SHADOW DEPTH takes 0, 8192 or 16384 (`build` refuses the rest of the range)
    #[cfg(feature = "debug-cmds")]
    dec(b"SHADOW DEPTH ", SHADOW_DEPTH, 0, 16384, b"ERR SHADOW DEPTH <0|8192|16384>"),
    #[cfg(feature = "debug-cmds")]
    exact(b"SHADOW LOOP 0", SHADOW_LOOP_0),
    #[cfg(feature = "debug-cmds")]
    exact(b"SHADOW LOOP 1", SHADOW_LOOP_1),
    #[cfg(feature = "debug-cmds")]
    exact(b"SHADOW LOOP END", SHADOW_LOOP_END),
    #[cfg(feature = "debug-cmds")]
    exact(b"SHADOW LOOP?", SHADOW_LOOP_Q),
    #[cfg(feature = "debug-cmds")]
    exact(b"DECODE?", DECODE),
    #[cfg(feature = "debug-cmds")]
    exact(b"MASK?", MASK),
    #[cfg(feature = "debug-cmds")]
    exact(b"ETS?", ETS),
    #[cfg(feature = "debug-cmds")]
    rest(b"SHADOW LOOP FFT ", SHADOW_LOOP_FFT, b"ERR SHADOW LOOP FFT <8|16> <1|2> <RECT|HANN|FLAT>"),
    #[cfg(feature = "debug-cmds")]
    rest(b"SHADOW FFT ", SHADOW_FFT, b"ERR SHADOW FFT <8|16> <1|2> <RECT|HANN|FLAT> [RAW]"),
    #[cfg(feature = "debug-cmds")]
    exact(b"SHADOW?", SHADOW_Q),
    // `SHADOWM? <ch>` / `SHADOWM? <ch> stats <0|1>`; any other argument goes on (to `ERR unknown command`)
    #[cfg(feature = "debug-cmds")]
    rest(b"SHADOWM? ", SHADOWM, b""),
    // Record
    #[cfg(feature = "debug-cmds")]
    rest(b"RDUMP? ", RDUMP, b"ERR RDUMP? <1|2> H|W|R <p>|D <p>"),
    #[cfg(feature = "debug-cmds")]
    rest(b"RTAKE? ", RTAKE, b"ERR RTAKE? <1|2|12> <1..4>"),
    // Flash
    #[cfg(feature = "debug-cmds")]
    rest(b"SREAD? ", SREAD, b"ERR SREAD? <0..2047> <0..31>"),
    exact(b"S1ID?", S1ID),
    exact(b"RELOAD", RELOAD_A),
    exact(b"RELOAD A", RELOAD_A),
    exact(b"RELOAD B", RELOAD_B),
    rest(b"S1CRC? ", S1CRC, b"ERR S1CRC? <hex addr> <hex len>"),
    #[cfg(feature = "debug-deep")]
    dec(b"S1BUS? ", S1BUS, 1, 2000, b"ERR S1BUS? <ms 1..2000>"),
    rest(b"S1E ", S1E, b"ERR S1E <hex addr>"),
    rest(b"S1W ", S1W, b"ERR S1W <hex addr> <2..256 hex digits>"),
    // Pages
    #[cfg(feature = "debug-cmds")]
    exact(b"SHADOWF?", SHADOWF),
    #[cfg(feature = "debug-cmds")]
    dec(b"SHADOWF? ", SHADOWF_N, 0, 9, b"ERR page 0..9"),
    #[cfg(feature = "debug-cmds")]
    dec(b"SHADOWS? ", SHADOWS, 0, 29, b"ERR page 0..29"),
    #[cfg(feature = "debug-cmds")]
    dec(b"SHADOWR? ", SHADOWR, 0, 127, b"ERR page 0..127"),
    #[cfg(feature = "debug-cmds")]
    dec(b"SHADOWC? ", SHADOWC, 0, 29, b"ERR page 0..29"),
];

/// Packed size of `rows`; a key or error over 255 bytes fails the build.
const fn packed_len(rows: &[Row]) -> usize {
    let mut n = 0;
    let mut i = 0;
    while i < rows.len() {
        let r = &rows[i];
        assert!(r.key.len() < 256 && r.err.len() < 256 && r.lo < 1 << 16 && r.hi < 1 << 24);
        n += 3 + r.key.len();
        if r.kind != EXACT {
            n += 1 + r.err.len();
        }
        if r.kind == DEC || r.kind == HEX {
            n += 5;
        }
        i += 1;
    }
    n
}

const fn put(out: &mut [u8], at: usize, s: &[u8]) -> usize {
    let mut i = 0;
    while i < s.len() {
        out[at + i] = s[i];
        i += 1;
    }
    at + s.len()
}

const fn pack<const N: usize>(rows: &[Row]) -> [u8; N] {
    let mut out = [0u8; N];
    let mut at = 0;
    let mut i = 0;
    while i < rows.len() {
        let r = &rows[i];
        at = put(&mut out, at, &[r.kind, r.code, r.key.len() as u8]);
        at = put(&mut out, at, r.key);
        if r.kind != EXACT {
            at = put(&mut out, at, &[r.err.len() as u8]);
            at = put(&mut out, at, r.err);
        }
        if r.kind == DEC || r.kind == HEX {
            let (lo, hi) = (r.lo.to_le_bytes(), r.hi.to_le_bytes());
            at = put(&mut out, at, &[lo[0], lo[1], hi[0], hi[1], hi[2]]);
        }
        i += 1;
    }
    assert!(at == N);
    out
}

/// The packed grammar (format: module doc).
pub(crate) static GRAMMAR: [u8; packed_len(ROWS)] = pack(ROWS);
