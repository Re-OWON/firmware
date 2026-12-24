#![no_std]
//! Debug / rescue console on the CDC ACM (USB serial) port: one ASCII command per line (CR or LF),
//! one reply line each. This crate only parses commands into `Action`s and formats reply lines
//! (`Line`); the fw performs the actions: `console_dispatch` (fw/src/console_cmd/mod.rs, one match
//! over the `Action` domain, one handler per domain; the reply text is built here). Host tests (cwd
//! `mcu/`): `cargo test -p console --target x86_64-unknown-linux-gnu`. "Shadow" below = the MCU's
//! own analysis of a record (trace spans, measurements, FFT; interface v3 has no FPGA trace render,
//! measure engine or FFT; fpgamap/src/shadow/ and fpgamap/src/take.rs hold it). Grammar: every
//! command is documented once, on its variant of `Action` / the domain enums below (argument forms,
//! reply formats, refusals); `ID?` and `STAT?` have no variant (`Action::Reply`). Index by domain
//! (rows of the one keyword table parse/table.rs; fw handler fw/src/console_cmd/<domain>.rs):
//!   Device  ID? STAT? FLAG? ARM DISARM REBOOT BAT? BAT FORCE KEY? UP? CRASH? HANG DMM? DMMUI?
//!       DMMPWR GENZ GEN GEN? GEN MOD GEN TRIG BL
//!   Probe   FPGA? DMA? DSET XR REG? REG
//!   Loop    LOOP? LOOP BINS? LOOP STEPS? LOOP NS? LOOP SUMS? LOOP SWEEP? LOOP BANDS? LOOP EV? LOOP
//!       CLEAR
//!   Screen  XE SCREEN FRAME? SCREENSHOT SHOT? XW PIX? NOTE? FOCUS? GENUI? REF? CALIB?
//!   Keys    KEY KEY .. HOLD ACQ MEAS? FFT FFT? FFT 1 SETUP? SETUP2? SETUP3? SLOT? SLOT CLR
//!   Selfcal SCAL CLEAR SCAL? SCAL SET SCAL HALF? SCAL GAIN SCAL TRIM FE? PHASE? PHASE PHASE SCAN
//!   PHASE LOG?
//!   Shadow  SHADOW SHADOW FFT SHADOW LOOP SHADOW LOOP END SHADOW LOOP? DECODE? MASK? ETS? SHADOW
//!       DEFER SHADOW SPREAD <us> SHADOW CHAIN SHADOW DEPTH SHADOW? SHADOWM?
//!   Record  RTAKE? RDUMP?
//!   Pages   SHADOWF? SHADOWR? SHADOWS? SHADOWC?
//!   Flash   SREAD? S1ID? S1CRC? S1E S1W RELOAD
//!   Scpi    SCPI
//! Modules: parse.rs (the grammar interpreter `parse_line`) and parse/table.rs (one row per command
//! form), args.rs (number and argument parsing), gate.rs (busy / hold rules), tx.rs
//! (`TxQueue` / `ScpiReply`, the CDC transmit queue, kept in this crate on purpose);
//! `Console` and the command types stay here. Feature debug-cmds (default on; the rule and the
//! rescue set every build keeps: console/Cargo.toml): off = only the rescue set parses, every other
//! line is `ERR unknown command` (the command types stay; no parser makes them). Feature debug-deep
//! (default on; implies debug-cmds; the list and the rule: console/Cargo.toml): the words no host
//! tool or script names; off = an `ERR` line.
#![cfg_attr(not(feature = "debug-cmds"), allow(dead_code))]

use scope_core::fft::{Fft, Mode, Source, Window};
use scope_core::shadow_args::{ShadowFft, ShadowLoop};

use core::fmt::Write;

mod resetcause;

/// A console literal as a named static `LIT` (`&'static [u8]`). Its rodata section carries the
/// static's path, so the mcu/fw/memory.x cold block (`.rodata.*_7console5parse*`,
/// `.rodata.*_7console4args*`, `.rodata.*_7console5reply*`, `.rodata.*11console_cmd*`: use it in
/// those modules) places it in the cold flash zone; a plain literal is anonymous rodata
/// (`.rodata..Lanon.*`, no module in its name under fat LTO) and lands in the fast-flash hot zone.
/// The grammar runs once per received line, never per pass. A reply that is one fixed text is
/// `reply_lit(lit!(b".."))` (reply::*, fw console_cmd via `console::lit!`); `reply(&str)` is for
/// built text.
#[macro_export]
macro_rules! lit {
    ($s:literal) => {{
        static LIT: [u8; $s.len()] = *$s;
        &LIT as &'static [u8]
    }};
}
mod args;
mod gate;
mod parse;
pub mod reply;
mod tx;

use args::*;
pub use args::{BusWriteTest, GenArgs, GenModCmd, XW_MAX_FRAMES, XwMode};
pub use gate::{
    holds_pass, image_refusal, readback_claim, screenshot_busy, screenshot_refused,
    shadow_readback_claim,
};
use parse::*;
pub use tx::{ScpiReply, TxQueue};

pub const VERSION: &str = "0.1";
/// `HANG`: the no-kick spin bound, ms (> the ~19 s FWDGT period; < the 35.8 s DWT wrap at 120 MHz: one u32 cycle span).
pub const HANG_MS: u32 = 25_000;

/// Smallest `SHADOW SPREAD` value (us): shorter than the slowest non-compute step the loop pass limits would break.
pub const SHADOW_SPREAD_MIN_US: u32 = 3_000;

/// Room for the longest accepted line: `S1W <8 hex addr> <256 hex digits>` is 269 B (a 256-byte
/// SCPI program message `SCPI <msg>` is 261 B), 288 B leaves a margin. The buffer lives in main's
/// stack frame: S1W carries half a page per line.
const LINE_MAX: usize = 288;

/// Largest S1W payload (bytes per line, inside one 256-byte page).
pub const S1W_MAX: usize = 128;

const SCPI_PREFIX: &[u8] = b"SCPI ";

/// One parsed console line: nothing, a finished reply, or a command of one domain (the fw main loop has ONE match over
/// the domain, one handler per domain: fw console_cmd/).
pub enum Action<'a> {
    None,
    /// `ID?` -> `ID Re:OWON HDS307S <version>`
    /// `STAT?` -> `STAT written <n> skipped <n> errors <n> spi <jedec hex>|err-id-<hex>|err-init
    /// set .. seq .. w .. e .. ..`
    ///     (mass storage blocks since start; SPI0 flash init result; settings store, table and
    ///     session fields: the
    ///     whole line in reply/device.rs `stat`)
    Reply(Reply<'a>),
    /// Device, power and generator commands (fw console_cmd/device.rs).
    Device(DeviceCmd),
    /// Bus probes: FPGA image state, DMA paths, register read / write, DSET, XR (fw console_cmd/probe.rs).
    Probe(ProbeCmd),
    /// Main-loop pass statistics, LOOP? family (fw console_cmd/loop_stat.rs).
    Loop(LoopCmd),
    /// Screen: test screens, screenshots, read-back compares, bus write test, note / focus / REF queries (fw console_cmd/screen.rs).
    Screen(ScreenCmd),
    /// Keys and acquisition control: KEY, ACQ, measurements, FFT, setup query (fw console_cmd/keys.rs).
    Keys(KeyCmd),
    /// Self-calibration and phase (fw console_cmd/selfcal.rs).
    Selfcal(SelfcalCmd),
    /// Shadow acquisition and its loop (fw console_cmd/shadow.rs).
    Shadow(ShadowCmd),
    /// Held-record re-takes and dumps (fw console_cmd/record.rs).
    Record(RecordCmd),
    /// Span / seen / raw / FFT pages of the shown shadow run (fw console_cmd/pages.rs).
    Pages(PageCmd),
    /// Flash chips and the FPGA image: SREAD?, SPI1, RELOAD (fw console_cmd/flash.rs).
    Flash(FlashCmd),
    /// A console SCPI line (fw console_cmd/scpi.rs).
    Scpi(ScpiCmd),
}

/// Device, power and generator commands (fw console_cmd/device.rs).
pub enum DeviceCmd {
    /// `ARM` -> `ARMED` | `ERR low battery <mV> mV < 3500` | `ERR battery unreadable` | `ERR ...`: updata_flag = 1
    ///     (the bootloader flashes 1:/REOWON.UPP at the next boot); refused below
    ///     app::low_battery::FLASH_MIN_READING_MV (reading with `BAT FORCE` applied; nothing written)
    /// `DISARM` -> `DISARMED` | `ERR ...` (never refused on the battery)
    Arm(bool),
    /// `FLAG?`: main replies with the status page words (flash read stays out of the parser).
    ///
    /// `FLAG?` -> `FLAG <word 2> CRC <word 0> GATE <word 3>`
    Flag,
    /// `REBOOT` -> `REBOOTING`, USB detach, system reset (the patched bootloader keeps the power on; the bootloader
    ///     runs)
    Reboot,
    /// `BAT?` -> `BAT mV <n> raw <n> vref <n> (<min>..<max>) vdda <n> ext <0|1>` | `BAT err ...` (adc.rs; ext 1 =
    ///     external power)
    Battery,
    /// `BAT FORCE <mV>` / `BAT FORCE OFF` (low-battery test): RAM-only battery reading that replaces the ADC in the
    /// status slot and the low-battery decision (None = the ADC again).
    BatteryForce(Option<u32>),
    /// `KEY?` -> `KEY word <hex> code <n|?> presses <n> last <n>` (keypad.rs; word 3ff = idle)
    Keys,
    /// `UP?` -> `UP ms <n> reset <cause>` (uptime.rs: ms since the app start, DWT extended to 64 bit; recovery
    ///     cause = the RCU_RSTSCK flags read once at the start of main, before the hardware flags are cleared
    ///     (RSTFC), as `+`-joined names in the order por (power-on / brown-out), pin (NRST), sw, fwdgt, wwdgt, lp,
    ///     e.g. `UP ms 402417 reset pin+fwdgt`; `-` = no flag set (the bootloader may have cleared them before the
    ///     app). The kept boot cause is reported on every `UP?` (it does not turn into `-` after the first read; the
    ///     flags in hardware are cleared at boot, so the next reset shows only its own cause). The prefix `UP ms <n>`
    ///     is unchanged; host parsers must not anchor at the line end (resetcause.rs). Then ` dbg
    ///     <0|1>`:
    ///     1 = a debugger is attached (DHCSR C_DEBUGEN) or was used since power-on (DBGMCU_CR FWDGT_HOLD, reset only at
    ///     power-on), read live (fw fault.rs `debugger_seen`); `HANG` runs only at `dbg 0`. E.g. `UP ms 812 reset fwdgt dbg 0`
    Uptime,
    /// `CRASH?` -> the last crash record of this power-on, read without erasing it:
    ///     `CRASH panic <hex>..` (up to 5 calls, innermost first),
    ///     `CRASH <HFLT|IRQ?> [irq <n>] pc <hex> lr <hex> cfsr <hex>` (`irq` only for `IRQ?`),
    ///     `CRASH none` = no valid record.
    ///     The record lives in preserved RAM: it survives a reset and is lost at power-off.
    ///     Resolve a panic with the release ELF of the build that `ID?` names:
    ///     `arm-none-eabi-addr2line -ifCpe hds307s-fw <hex>..`; the first function outside `core`
    ///     panicked. The `core` name is no proof of the kind (equal functions are merged: a division
    ///     by zero reads `panic_already_borrowed`); line `?` = several panics of that function share
    ///     one call. `0xfffffff6` or `0xffffffe6` = an interrupt came in there.
    Crash,
    /// `HANG` (debug set; watchdog test) -> `HANG no kick <HANG_MS> ms` |
    ///     `ERR HANG debugger attached (C_DEBUGEN)` | `ERR HANG debugger used since power-on (FWDGT_HOLD)` |
    ///     `ERR mass storage transfer in progress`. Accepted: ~50 ms later (the reply goes out first) the main loop
    ///     writes a pending settings save, then spins `HANG_MS` without a watchdog reload (DWT cycle-counted; an
    ///     iteration cap ends the spin should the counter stop). FWDGT running (~19 s) = its reset comes first: the
    ///     patched bootloader re-raises the power hold, the app boots, `UP?` names `fwdgt`. The bound passed = FWDGT
    ///     not running: the loop resumes and sends `HANG SURVIVED`. Refused while a debugger is attached or was used
    ///     since power-on (a held FWDGT never fires: the hang would only stall the unit; fw fault.rs crash rule); both
    ///     are checked again when the spin starts (refusal line then, no spin). Never more than `HANG_MS` without the
    ///     power key: the key works again after the reset or after the bound.
    Hang,
    /// `DMM?`: multimeter link state + the last raw frames.
    DmmRead,
    /// `DMMUI?`: the DMM screen's local view state, hold flag and note line (`DMMUI hold <0|1> note "<text>"`).
    DmmUi,
    /// `DMMPWR <0|1>`: DMM power line (FPGA aux register bit 0).
    DmmPwr(bool),
    /// `BL <duty>`: backlight PWM duty 0..1000 (FPGA register 0xAD).
    ///
    /// `BL <d>` -> `BL <d>`
    Backlight(u16),
    /// `SLEEPTEST <delay s 0..600>`: after the delay six 60 s states alone (awake, ADC sleep, awake, DAC sleep, awake, both:
    /// FPGA row 0xB9 = 0, 1, 0, 2, 0, 3) for an inline USB meter; a key aborts (app::sleeptest).
    ///
    /// `SLEEPTEST <s>` -> `SLEEPTEST <s>`, or `ERR SLEEPTEST needs this firmware's FPGA image, none running` / `ERR SLEEPTEST running`
    SleepTest(u16),
    /// `GENZ <counts>`: generator zero trim (signed counts on the 0x56 band ref, gen off and the gen-on offset line), applied
    /// at once and stored in NSETUP.BIN (the regress wire loop keeps the generator on CH1/CH2).
    GenTrim(i16),
    /// Generator on with a setting (None = off): a test stimulus written to the FPGA generator only. The instrument's
    /// generator setting (GEN menu, SCPI :FUNCtion*, saved setup) stays as it was, so :FUNCtion? answers the menu setting,
    /// and the next menu/SCPI generator change drives the output again.
    Gen(Option<GenArgs>),
    /// `GEN?`: the generator state as the GEN screen holds it (what the last GEN, menu key or SCPI set; the fw answers
    /// `reply::device::gen_query`): `GEN shape <SIN|SQU|RAMP|PULS|ARB0..15|FILE1..8|BITS0..4> out <on|off> hz <Hz> mvpp <mV> offset <mV>
    /// load <ohm|HZ>` plus the shape parameters the screen holds: ` sym <permille>` (RAMP) or ` duty <permille> rise <ns> fall <ns>`
    /// (PULS). `<Hz>` is exact: whole Hz, or with 1..6 decimals (trailing zeros left out). The values are the ones
    /// `GEN <shape> <Hz> <mVpp> <offset> <ohm|HZ> [SYM=<permille>] [DUTY=<permille> RISE=<ns> FALL=<ns>]` takes (the parameters
    /// only for their own shape), so a reader sets the state back with them and `GEN?` then answers the same text.
    /// `BITS<p>` is reported as `shape BITS<p>` (decode test pattern p; the Types UART / LIN / CAN are BITS0 / BITS1 /
    /// BITS3). The square duty is fixed at 50 % on the screen (no parameter).
    GenQuery,
    /// `GEN MOD?` (None) / `GEN MOD OFF|SWEEP|AM|FM|BURST ...` (Some): the instrument's generator modulation setting
    /// (as SCPI:FUNCtion:MODulation, unlike `Gen` it is the instrument setting; the fw answers
    /// `reply::device::gen_mod`).
    GenMod(Option<GenModCmd>),
    /// `GEN TRIG`: one manual burst trigger (as `*TRG`; Burst mode with the manual start only).
    GenTrig,
}

/// Bus probes: FPGA image state, DMA paths, register read / write, DSET, XR (fw console_cmd/probe.rs).
pub enum ProbeCmd {
    /// `FPGA?` -> `FPGA 49 <hex> id <hex4> map_rev <n> build <hex4|-> expect <hex4> <n> <match|mismatch|missing> image_kind
    ///     <hex|->` (BUNDLE 0x49 'design up', the loaded image's 0xBE id, map_rev 0x04 and build 0x06 (v3 id
    ///     only, else map_rev 0 / build -), the (id, map_rev) this app expects and the image state: match = scope
    ///     functions run; mismatch / missing (0x49 != 1) = refused, console + mass storage + S1* + ARM alive; the
    ///     image kind read at the image load)
    FpgaRead,
    /// `DMA?` -> `DMA 49 n 64 ones <n> first <hex> ... gray <0|1> image_kind <hex|-> row92 <1|0|->` | `DMA err ...` (dma.rs: 64 DMA reads of FPGA register 0x49)
    DmaRead,
    /// `DSET <0|6..10>`: EXMC write data setup now (table row `dset`): 6..10 = that setting, 0 =
    /// the
    /// boot init value again (10: 00005091/00000914); reply `DSET <d> bus <SNCTL0>/<SNWTCFG0>` (read back).
    ///
    /// `DSET <0|6..10>` -> `DSET <d> bus <SNCTL0>/<SNWTCFG0>`
    WriteDset(u8),
    /// `XR <n>` (1..=XR_MAX_READS): bus read test, n CPU reads alternating 0xBE / 0x06 (table row
    /// `busread`)
    /// at the bus timing set now; reply `XR n <n> wrong <w> be <hex4> b06 <hex4> us <us> bus <ctl>/<wt> [first <i> <got>]`
    /// (expected = the first read of each register).
    ///
    /// `XR <n>` -> `XR n <n> wrong <w> be <hex4> b06 <hex4> us <us> bus <ctl>/<wt> [first <i> <got>]`
    BusReadTest(u32),
    /// `REG? <r>`: one FPGA register read (decimal r; FIFO/stream registers pop on read).
    RegRead(u8),
    /// `REG <r> <v>`: one FPGA register write (decimal r and v).
    RegWrite(u8, u16),
}

/// Main-loop pass statistics, LOOP? family (fw console_cmd/loop_stat.rs).
pub enum LoopCmd {
    /// `LOOP?` / `LOOP CLEAR`
    ///
    /// `LOOP?` -> `LOOP n <n> p99 <us|open> max <us> ex <n> exmax <us> stack free <bytes> of <bytes>` ( app diag.rs:
    ///     main-loop pass times since the start / LOOP CLEAR; ex = passes with save, self-cal, SPI1 erase/write or
    ///     FPGA reload, not binned; stack free = never-written bytes above the MPU guard; ... `ep0 zlp <n> setup <n>
    ///     out <n>` = USBD interrupt EP0 counters since boot: status ZLPs acked in the interrupt, SETUPs, OUT packets
    ///     without the SETUP flag and count != 0; usbd Ep0Counters; `over5ms <n>` = passes of 5000 us or more since
    ///     the start / LOOP CLEAR (app LoopStat::over5ms; the loop-time gate is over5ms / n <= 1
    ///     %); `ev <u>/<o>` = FPGA events 0x0F error bits
    ///     counted since boot (LOOP CLEAR keeps them): <u> FIFO underrun, <o> stream overrun; each
    ///     up to 99999; fpgamap::events, v3 image only; then ` by <h>:<n> ...` = the underrun sightings by read-out
    ///     holder at the poll (scr csv shot ref shd shl con scan dec, none = nobody held; nonzero only, `by -` = none
    ///     seen; each up to 99; holders that coexist each count))
    LoopStat,
    /// `LOOP BINS?` -> `BINS <12 x n>` (pass counts below 100, 250, 500 us, 1, 2, 5, 10, 20, 30, 50, 100 ms, rest;
    ///     a line of its own, split from LOOP? to stay within LINE_CAP)
    LoopBins,
    /// `LOOP STEPS?`: slowest shadow poll per step tag (shadow.rs step_tag), for the per-pass time budget
    ///
    /// `LOOP STEPS?` -> `STEPS <20 x us>` (slowest shadow poll per step tag, fw shadow.rs step_tag; 18 = deferred FFT
    ///     compute, 19 = trace span upload); LOOP NS? -> `NS <20 x n>` (passes per tag since LOOP CLEAR; split from
    ///     LOOP STEPS?, whose worst case 451 B exceeds LINE_CAP)
    LoopSteps,
    /// `LOOP NS?`: shadow passes per step tag since LOOP CLEAR (split from LOOP STEPS?: 20 + 20 u32 = 451 B > LINE_CAP)
    LoopNs,
    /// `LOOP SUMS?` -> `SUMS <20 x ms> | rd <ms> cons <ms>` (shadow step time summed per step tag since LOOP CLEAR;
    ///     rd / cons = Measure pops: FIFO read time vs Levels/Timing consumer time; split from LOOP STEPS? for the
    ///     LINE_CAP)
    LoopSums,
    /// `LOOP STAGES?` -> `STAGES <name> <us>/<n> ...` (host text; raw record `%STAGES <us> <n>` per stage): the main-loop
    ///     pass split by stage (fw main.rs `main_pass`, app::diag::Stage order: power keys timed meas events tasks upoll
    ///     cons usvc shadow ures menu files draw), summed us (capped at u32::MAX) + calls since LOOP CLEAR; worst
    ///     case 14 x 2 x 8 hex digits = 261 B < LINE_CAP
    LoopStages,
    /// `LOOP SWEEP?` -> `SWEEP maxsw <us> slowest <us> band <i> <us> text <us> calls <n> glyphs <n> deferred <n> full <n> wall <us>`
    ///     (deferred = total passes that waited with a band pending, all bands and sweeps (the cap of 8 in a row is per
    ///     band: up to 30 x 8 a sweep), full = sweeps completed with all 30 bands, wall = first
    ///     pending pass to the end of the last such sweep, all three since LOOP CLEAR; text / calls /
    ///     glyphs = the drawn `Frame::text` work of the slowest band,; maxsw = sweep time of the slowest
    ///     pass, the one LOOP? 'max' and 'maxsh' describe; slowest = the slowest sweep time of any pass; both since
    ///     LOOP CLEAR, which also resets LOOP? 'band max'; split from LOOP?: at its line cap)
    LoopSweep,
    /// `LOOP BANDS?`: the cost of each of the 30 bands in the last sweep that drew it (LOOP SWEEP? names only the slowest)
    ///
    /// `LOOP BANDS?` -> `BANDS <30 x us>` (band 0 first; per band the draw time + the wait for the previous push of its
    ///     last drawn pass, ui Sweep::band_us of the shown page, clamped to 1..65535; 0 = not drawn yet since boot or
    ///     since the page was shown; a band the last sweep did not redraw keeps its older cost; LOOP CLEAR does not reset it)
    LoopBands,
    /// `LOOP EV?`: the record-done sightings of the events register poll
    ///
    /// `LOOP EV?` -> `EV rec <n>` (n = passes since boot that read events bit 0 'record done' set, u32 wrapping;
    ///     the main-loop poll clears that bit within one pass, so the host judges 'a record finished' by n rising
    ///     between two reads, never by bit 0 of `REG? 15`; LOOP CLEAR keeps it; own query: the `LOOP?` line is full)
    LoopEv,
    /// `LOOP READY?`: the READY wait of the shadow run takes, the run's first take apart from its re-windows
    ///
    /// `LOOP READY?` -> `READY first us <sum> n <n> max <us> rewin us <sum> n <n> max <us>` (per take kind: the summed wait
    ///     in us from the take write (CMD_TAKE = first, CMD_REWINDOW = later takes of the same run) to the READY seen,
    ///     the number of waits and the longest; a timed-out wait is not counted; mean = sum / n; LOOP CLEAR resets them)
    LoopReady,
    /// `LOOP CLEAR` -> `LOOP CLEARED` (histogram only; the stack high-water stays: the paint is set once at reset)
    LoopClear,
}

/// Screen: test screens, screenshots, read-back compares, bus write test, note / focus / REF queries (fw console_cmd/screen.rs).
pub enum ScreenCmd {
    /// `XE` (bus test: the error path recovers): the next band push reads a reserved address (DMA bus error).
    PushFault,
    /// `SCREEN <n>`: draw test screen n of `ui::screens::ALL`, write the palette, upload the frame.
    ///
    /// `SCREEN <n>` -> `SCREEN <n> <name> words <19200> us <upload time>`
    Screen(usize),
    /// `FRAME?`: the whole screen (overlay codes of all rows, the trace spans, progress + REF mask) as fpgamap::glass::frame_dump
    /// lines, written by one handler invocation.
    ///
    /// `FRAME?` -> the whole screen as lines (fpgamap::glass::frame_dump): 240 x `F <y> <320 hex codes>`, 12 x `S
    ///     <ch> <col0> <50 spans>`, then `FRAME end rows 240 sum <hex> progress <n|-> refs <mask hex> lanes <0|1>` |
    ///     `FRAME abort <row>` (host took no bytes 500 ms / 3 s summed); one handler pass (band sweep finished
    ///     first), no read-back, no flash; host: mcu/host `uirender --frame`, the unit-shot script; S
    ///     lines = the last trace frame written to the span port (XY and no setup = EMPTY; at most one LCD frame
    ///     ahead of the glass while a swap is pending); S lines are the span port content; visible only under key
    ///     pixels (not on DMM/GEN/test screens)
    Frame,
    /// `SCREENSHOT [FLASH]`: Screenshot(target usb|flash) of the FPGA read-back (usb = console stream, flash = BMP file).
    ///
    /// `SCREENSHOT [FLASH]` -> Screenshot(target usb|flash) of the FPGA read-back of the glass (regs 0x60..0x65,
    ///     fpgamap::glass::readback), like SHOT? /
    ///     PIX?; both targets `ERR SCREENSHOT busy` for FLASH while Shot is refused (a Shot save or a CSV save runs),
    ///     for USB only while a Shot save runs (screenshot_busy, checked before the target): SCREENSHOT = usb: 240 x
    ///     `P <y> <pairs cccc rr: RGB565 colour + run 01..ff>`, then `SHOT end rows 240 sum <hex>` | `SHOT abort
    ///     <row> host|ready|stale` (host took no bytes 500 ms / 3 s summed | 0x64 never ready | a window's ready 0
    ///     not seen); one handler pass (band sweep finished first, screen frozen), no flash write
    ///     (fpgamap::glass::shot_stream; host: mcu/host `uirender --shot`, the unit-shot script `--shot`); SCREENSHOT
    ///     FLASH = flash: the Save > File > Image path (IMAGE<File no.>.BMP, fpgamap::glass::shot) -> `SCREENSHOT
    ///     flash IMAGE<n>.BMP`, later the `SAVE ...` line of the finished save; on the scope screen a running
    ///     recorder is stopped for the read-back (acquire::shot_hold, both targets: one record over all windows) and
    ///     resumed at the end; the DMM and GEN screens leave it running
    Screenshot(ShotTarget),
    /// `SHOT? [pace]`: capture the LCD composite (0x60..0x65) and compare it with the overlay frame;
    /// pace = extra microseconds between two 0x63 reads (read-pace diagnosis).
    ///
    /// `SHOT? [us] (us <= 10)` -> `SHOT match <n> mismatch <n> key <n> timeouts <n> prev <n> next <n>
    ///     [first x y got exp]` (display.rs: LCD read-back of regs 0x60..0x65, every non-key overlay
    ///     pixel vs its code's RGB565; key pixels = FPGA layers, not judged; us = wait between two 0x63 reads;
    ///     prev/next = mismatches equal to the left/right neighbour's colour); `ERR SHOT? busy` while a flash screenshot save or a CSV save
    ///     holds the read-out (readback_claim)
    Shot(u32),
    /// `XW <dset> <frames> [<seed>] [N|D]` (bus write timing test; D = DMA push, see XwMode):
    /// `frames` random overlay frames (codes 0..15) uploaded at the write data setup `dset` HCLK
    /// (EXMC extended mode: reads keep the SNTCFG0 word, in mode A), each read back by the SHOT?
    /// compare at the normal write timing of the boot init; N = every overlay word followed by a
    /// write to an unmapped single-bit neighbour of 0x01. `ERR XW busy` while a flash screenshot or
    /// CSV save holds the read-out (readback_claim).
    BusWriteTest(BusWriteTest),
    /// `PIX? <p>`: 16 raw 0x63 words from pixel p (row-major) of a fresh capture (read-back diagnosis).
    ///
    /// `PIX? <p>` -> `PIX <p> <16 x hex RGB565>` (raw read-back words from pixel p, same capture sequence; ` timeout`
    ///     if 0x64 stayed 0); `ERR PIX? busy` while a flash screenshot or CSV save holds the read-out
    ///     (readback_claim)
    Pixels(u32),
    /// `NOTE?`: the note line, read-only: `NOTE <tag or -> <text or ->` (tag = `ui::note::Note::tag`, text = `text`); the note the page now up draws (the shared line, the DMM session note or the GEN output note of that page, `-` tag; fw `pass::notes::shown_note`).
    NoteQuery,
    /// `FOCUS?`: what the arrows act on: `FOCUS CH1|CH2|HOR|TRIG|CURSOR|FFT`, read-only.
    FocusQuery,
    /// `GENUI?`: the GEN page's own state (selected row, alternate fields, window, digit cursors, output note), read-only:
    /// `GENUI sel <n> alt <n> sc <n> dg <d,..> md <hh,hh,hh,hh> nt <note|->` (reply::keys::gen_ui). a host render
    /// (uirender --gen `GENUI=`) draws the page the unit shows.
    GenUiQuery,
    /// `REF?`: the reference waveform state (shown mask + the stored slots of NREF.BIN), 8.x-REF.
    ///
    /// `REF?` -> `REF mask <hex> R1 <slot> R2 <slot> R3 <slot> R4 <slot>`, slot = `-` (empty) or `CH<s> range <r> tb
    ///     <t> probe <p> crc <hex>` (8.x-REF the shown mask the fw wrote to ref_show, per slot what NREF.BIN
    ///     holds: source, V/div index, time/div index, probe option, CRC-32 of the 300 words); on a failure the line
    ///     ends ` ERR <why>` after the slots read so far: `REF mask <hex> [R<n> <slot>]... ERR <why>`, why = `no
    ///     drive` (no store) / `drive busy` / `read error` / `line` (reply full). No REF write command: the keys go
    ///     through KEY.
    RefQuery,
    /// `CALIB?` -> `CALIB no copy|copy equal|copy differs|copy damaged[: <why>]` or `CALIB ERR: <why>`: SYSTEM/CALIB.BIN,
    ///     the copy of the factory calibration, read against the internal flash (files::calib); read-only.
    CalibQuery,
}

/// Keys and acquisition control: KEY, ACQ, measurements, FFT, setup query (fw console_cmd/keys.rs).
pub enum KeyCmd {
    /// `KEY <name>`: one menu key press (`scope_core::key::Key::NAMES`).
    ///
    /// `KEY <name>` -> `KEY <name> <event>` (ui::menu: one press of F1..F4, RETURN, CH1, ... by name, as a physical
    ///     key; the main screen + menu bar are redrawn on any event but `Ignored`, and after a key the app handled itself: `KEY RUNSTOP` -> `KEY RUNSTOP RunStop` (the run / stop toggle),
    ///     `KEY AUTO` -> `KEY AUTO Autoset` (autoset started); a key still replying `Ignored` (arrows, chords: they act on the focus) may redraw too; `KEY SHOT` = the Shot key: the
    ///     Save > File > Image save on every screen (scope, DMM, GEN, About open), reply `KEY SHOT Do(SaveImage)`,
    ///     then `SCREENSHOT flash IMAGE<n>.BMP` and the `SAVE ...` end line)
    Key(scope_core::key::Key),
    /// `KEY <name> HOLD <ms>`: the key held for ms (1..=10000) through the keyrep path of a physical key.
    ///
    /// `KEY <name> HOLD <ms> (1..10000)` -> `KEY <name> HOLD <ms> started|refused` (keys handler, fw
    ///     console_cmd/keys.rs) | `ERR HOLD <1..10000 ms>` (the key held for <ms>: the held-key repeat and step rule
    ///     of app keyrep.rs / fpgamap focus.rs step_mult, as a physical held key)
    KeyHold(scope_core::key::Key, u32),
    /// `ACQ [tb]`: start the acquisition with the default setup (timebase index tb, default 15 = 500 us/div); only on
    /// the clean-map FPGA image.
    Acquire(Option<u8>),
    /// `MEAS? <1|2>`: the channel's last measurement (the MCU take of the newest record + the FPGA counter,
    /// fpgamap::measure::report).
    Measure(u8),
    /// `FFT <0|1>`: MCU FFT view off / on with the default settings (fpgamap::fft::Fft, CH1, Hann, N 8192, 20 dB/div).
    Fft(bool),
    /// `FFT?`: main replies with `fft_query_reply` of the current FFT settings, sample rate and peak.
    FftQuery,
    /// `FFT 1 <RECT|HANN|FLAT> <src 1|2|3=Math|4=CH1+CH2> <size code 0..3 = 8192 >> code, 4 = 16K>
    /// <zoom
    /// 0..3> <start 0..8191> <N|A|M> <avg k 0..7> <linear 0|1> <marker 0|1> <ref 0..4095> <gain
    /// 0..131071>`: FFT view on with these settings (every fpgamap::fft::Fft field; the FFT view
    /// tests).
    FftView(Fft),
    /// `SETUP?`: the user setup and whether it is the running one: tb, per channel on/range/pos, trigger source/level,
    /// sweep (checks autoset on the device).
    SetupQuery,
    /// `SETUP2?`: the rest of the scope page's overlay state (FFT view, REF slots, Mask, Invert / Hold / Refresh).
    Setup2Query,
    /// `SETUP3?`: the detail of the held states `SETUP2?` flags (open menu path, segment readout, About / image panel, note line).
    Setup3Query,
    /// `SLOT?`: which of S1..S8 hold a saved setting, read-only (`reply::keys::slot_query`).
    SlotQuery,
    /// `SLOT CLR <1..8>`: that slot empty (0-based here), the others stay; never reached by a key.
    SlotClear(u8),
}

/// Self-calibration and phase (fw console_cmd/selfcal.rs).
pub enum SelfcalCmd {
    /// `SCAL CLEAR`: drop the stored Self-cal correction (back to the factory master).
    SelfCalClear,
    /// `SCAL?`: Self-cal state (run step / idle, menu note, last end with its step and measures, stored or not,
    /// then `busy=<0|1> prog=<done>/<total>`: busy 1 while a run is in flight, prog its steps done of 90; idle = the last run's);
    /// `SCAL? <1|2> <LO|HI|BW|AD|MI>`: that channel's correction in force, 16 ranges at that end or the 20 MHz limit cell
    /// (BW: added to both ends while the limit is on; DAC codes); AD: `<gain> <trim> 0 ..` = the other ADC half in
    /// one-channel mode, gain in 1/16384 of the own word (0 = not measured) and offset trim in codes.
    SelfCalQuery(Option<(u8, u8)>),
    /// `SCAL SET <1|2> <range 0..15> <LO|HI|BW|MI> <code>`: that cell of the correction in force set to `code` (DAC codes,
    /// signed), RAM only: never stored, lost at power-off, reboot, a Self-cal run or `SCAL CLEAR` (the mean per code at one end point). The fw refuses it during a run, outside the Self-cal ranges and beyond
    /// the run's own correction limit (fpgamap::selfcal::with_cell). ch / end are 0-based.
    SelfCalSet { ch: u8, range: u8, end: u8, code: i16 },
    /// `SCAL HALF? <1|2> <range 4..13>` (ch 0-based): measure-only probe of the ADC halves of that channel at that range
    /// (the halves step of a Self-cal run, selfcal::SelfCal::probe), nothing stored. The first call starts it, a
    /// call with the same arguments returns `run` until it ends, then the result (reply::selfcal::half). Refused
    /// while a Self-cal, another probe or an autoset runs.
    HalfProbe { ch: u8, range: u8 },
    /// `SCAL HALF? <1|2> <range 4..13> SWEEP` (ch 0-based): the halves at SWEEP_POINTS trace positions, nothing stored
    /// (selfcal::SelfCal::sweep). The first call starts it; a call with the same arguments returns `run` until the next
    /// position is measured, then that position once (reply::selfcal::sweep), the next one is measured after that reply:
    /// one position per line (29 positions of two values would not fit a line). The reply of the last position ends it.
    HalfSweep { ch: u8, range: u8 },
    /// `SCAL GAIN <1|2>` (ch 0-based): the gain ratio of the ADC halves from the unit's own generator on that channel
    /// (sine 1.003 MHz, output on; it is checked, never changed). The first call starts it, the same call returns `run`
    /// until it ends, then the result (reply::selfcal::gain); a measured one is stored with that reply and kept across
    /// Self-cal runs. Refused while a Self-cal, a probe, an autoset or a frequency sweep runs.
    HalfGain { ch: u8 },
    /// `SCAL TRIM <1|2>` (ch 0-based): the offset trim of the ADC halves of that channel from the Self-cal's own sweep at its
    /// range (`SCAL HALF? <ch> 10`, polled the same way: `run` until it ends, then the result once, reply::selfcal::trim); a
    /// measured one within the Self-cal's limit is stored with that reply and in force at once; the gain of the halves, the
    /// other channel and every cell stay. Needs a stored Self-cal; refused as `SCAL HALF?`.
    HalfTrim { ch: u8 },
    /// `FE?` -> `FE cpl=<c1>,<c2> atten=<>,<> gcode=<>,<> ofs=<>,<> gain=<A>,<B> adc_ofs=<A>,<B> clamp_hi=<A>,<B>
    ///     clamp_lo=<A>,<B> gnd=<A>,<B>` (decimal; the Fe words of the last front_end() write, the
    ///     start, from fw state, no FPGA read; per channel cpl = coupling_code, atten, gcode = gain_code, ofs =
    ///     offset; per ADC group A / B gain, adc_ofs, clamp_hi, clamp_lo, gnd = gnd_pos) | `FE ERR no write yet` (no
    ///     start since boot); the unit front-end script stores it per take in
    ///     `fpgamap/tests/vectors/fe_*.txt`, host test `fe_unit_vectors` (fpgamap/tests/unit_vectors.rs) re-computes
    ///     it
    FeQuery,
    /// `PHASE?`: ADC capture phase of the loaded FPGA configuration and how it was chosen, plus the last
    /// scan's trace: attempts, settle records, noready, void phase, scan ms. `PHASE <p> <how> [check <c>]
    /// [key <id>/<build>/<kind> stored match|mismatch|none] [att ...]`: the key (hex, regs 0xBE / 0x06 / 0x05) of the
    /// configuration the phase was chosen on and the stored phase at that choice (match = the stored phase of this key
    /// was used after its check, unless a forced scan; mismatch = stored for another key, scanned; none = none stored,
    /// or an id-only block of the earlier layout, scanned).
    PhaseQuery,
    /// `PHASE <0..63>`: apply that capture phase until the next configuration (unit diagnosis).
    PhaseSet(u8),
    /// `PHASE SCAN`: scan the capture phase again (a clean result replaces the stored phase),
    /// then restart the acquisition with the user setup.
    ///
    /// `PHASE SCAN` -> the `PHASE?` line after a new capture-phase scan and an acquisition restart with the user
    ///     setup | `ERR PHASE SCAN read-out busy` (a CSV save runs; an SCPI CHn? screen wait never meets a console
    ///     line: the CDC feed waits while an SCPI message is suspended, so the line runs after the read) | `ERR PHASE
    ///     SCAN busy` (a flash screenshot save runs) | `ERR PHASE SCAN held` (RUN/STOP stopped or a finished Single:
    ///     the restart would lose the held record; RUN first); a refusal changes nothing. The scan aborts a running
    ///     shadow run first (not counted failed, no retry delay)
    PhaseScan,
    /// `PHASE LOG? <page>`: the last scan's records, 12 per page (phase, negative samples per lane, ms), oldest first
    /// (per-lane data).
    PhaseLog(u8),
}

/// Shadow acquisition and its loop (fw console_cmd/shadow.rs).
pub enum ShadowCmd {
    /// `SHADOW [FFT ..]`: start a shadow run on the held record (fw shadow.rs), with the FFT shadow when given.
    ///
    /// `SHADOW [FFT <8|16> <1|2> <RECT|HANN|FLAT> [RAW]]` -> `SHADOW started` | `ERR SHADOW <why>` (own spans +
    ///     measure of the held record, one plan step per pass; FFT = also the MCU FFT shadow: N 8K/16K, source
    ///     CH1/CH2, window; RAW = the FFT take without the compute steps: the record's codes stay for SHADOWR?, no
    ///     spectrum; with SHADOW LOOP on (the boot default) the loop starts its next run in the pass this one ends,
    ///     so SHADOW? answers that run (`running`): a tool sends SHADOW LOOP 0 first; SHADOWM? keeps the newest
    ///     result)
    ShadowStart(Option<ShadowFft>),
    /// `SHADOW LOOP <0|1>` / `SHADOW LOOP FFT ..`: back-to-back shadow runs, RUN or held.
    ///
    /// `SHADOW LOOP <0|1> | SHADOW LOOP FFT <8|16> <1|2> <RECT|HANN|FLAT>` -> `SHADOW LOOP on|off` (the main loop
    ///     restarts the shadow run (spans + measure [+ FFT]) whenever one ends, RUN or held; on (no FFT) from boot:
    ///     its measure results are the MEAS? / screen measurements (off = none); no new run starts while the DMM or
    ///     GEN screen is shown unless a Self-cal runs (app loophold.rs); LOOP? limits + `SHADOW LOOP?` =
    ///     `SHADOW LOOP on|off runs <ok> failed <n> ms <since on> rate10 <ok runs per 10 s> last <why|-> sweep us
    ///     <us> fft <ok runs with the FFT take> gapmax <ms> gap60 <n> up <n> drop <n> owed <0|1> waiting <n>`; up /
    ///     drop = trace frames uploaded to the compositor's span port / dropped (every finished run
    ///     of the loop or of console SHADOW; while a swap is pending a frame is dropped only when a newer run starts
    ///     first or the acquisition setup is gone; otherwise retried each pass), owed 1 = a finished frame not
    ///     uploaded yet; waiting = loop runs whose take got no record within the READY deadline in Normal sweep (no
    ///     trigger event: not counted in `failed`, `last` unchanged); results of a RUN-mode run are
    ///     not compared (no held record))
    ShadowLoop(ShadowLoop),
    /// `SHADOW LOOP END`: no new loop run; the run in flight finishes (not aborted), then the loop is off.
    ///
    /// `SHADOW LOOP END` -> `SHADOW LOOP end`
    ShadowLoopEnd,
    /// `SHADOW LOOP?`: loop counters (runs ok / failed, ms since on, runs per 10 s, last failure, sweep us).
    ShadowLoopQuery,
    /// `DECODE?` -> `DECODE on|off held <0|1> done <0|1> n <entries> err <entries with a parity / framing fault> baud
    ///     <b> input CH1|CH2 first <hex bytes of the first <= 16 entries, 2 digits each, '-' if none>` (the held-record UART decode job, its reads on the shadow runs; held = the shown
    ///     record is held (STOP / finished Single), done = the job finished the shown window; n / err / first = its
    ///     list (<= 64 entries), 0 / '-' until done)
    DecodeQuery,
    /// `MASK?`: the Hold mode, the Mask pass/fail counts and On fail.
    MaskQuery,
    /// `ETS?`: the Acquisition ETS state, filled bins / total, fed and rejected records, the residue histogram
    /// (`reply::ets_status`).
    EtsQuery,
    /// `SHADOW DEFER <0|1|2>`: A/B switch of the FFT compute scheduling: 0 = no defer, 1 = defer + a compute step every
    /// pass while the pacer wants the next FFT, 2 = defer + every pass only when overdue (default); deferred: the next
    /// run starts over the pending compute, its FFT pops wait for it.
    ///
    /// `SHADOW DEFER <0|1|2>` -> `SHADOW DEFER <0|1|2>`
    ShadowDefer(u8),
    /// `SHADOW SPREAD <us>` -> `SHADOW SPREAD <us>` (run-step time between two deferred FFT compute steps, default
    ///     4500; the value 3000..=99999 sets it; a bare `SHADOW SPREAD` is an unknown command)
    ShadowSpread(u32),
    /// `SHADOW CHAIN [0|1]` -> `SHADOW CHAIN <0|1>` (A/B switch: 1 = a plan FFT compute step chains one
    ///     further one in its pass when it fits, app::shadow_loop::compute_again, default; 0 = one per pass; without
    ///     a value it reads it)
    ShadowChain(Option<bool>),
    /// `SHADOW DEPTH <0|8192|16384>`: shadow record depth override (0 = the menu's depth), the
    /// acquisition restarts with it (fw shadow::set_depth, menu_choices).
    ///
    /// `SHADOW DEPTH <0|8192|16384>` -> `SHADOW DEPTH <samples> started <0|1>` (record depth
    /// override for the FFT
    ///     and record-take tests, 0 = the menu's; restarts the acquisition;
    ///     results below belong to one record generation)
    ShadowDepth(u16),
    /// `SHADOW?`: state of the last shadow run; finished = composite read-back vs own spans (fpgamap::glass::trace_compare).
    ///
    /// `SHADOW?` -> `SHADOW idle|running|stale|waiting|failed <why>` or `SHADOW gen <g> <mode> start <n> len <n>
    ///     match <n> missing <ch1> <ch2> extra <ch1> <ch2> near <n> far <n> overlay <mismatch> timeouts <n> [first x
    ///     y got exp]`
    ShadowQuery,
    /// `SHADOWM? <1|2>`: measure results of the last run, raw numbers (fw shadow.rs).
    ///
    /// `SHADOWM? <1|2>` -> `SHADOWM <ch> gen <g> n <n> min <c> max <c> top <c> base <c> sum <s> sq <s> edges <n>
    ///     <first> <last> high|low|rt|ft <sum> <count>` (times in 1/256 steps; `-` = no result; `SHADOWM <ch> -` = no
    ///     finished run of this record; the newest finished run, also while a loop run is Running: RUN = a new record
    ///     per loop run, held = the same record)
    ShadowMeas(u8),
    /// `SHADOWM? <1|2> stats <0|1>` -> `SHADOWM <ch> stats <p> <k>:<cur>/<mean>/<min>/<max>/<n>...` (the
    ///     statistics over the finished runs of the Auto measure Source, per chosen type k = 0..11 in menu order,
    ///     three types per page p; cur / mean / min / max in uV at the BNC, ps or mHz, `-` = none yet, n = runs
    ///     counted; `SHADOWM <ch> stats <p> -` = no chosen type on this page, or <ch> is not the Source)
    ShadowMeasStats(u8, u8),
}

/// Held-record re-takes and dumps (fw console_cmd/record.rs).
pub enum RecordCmd {
    /// `RTAKE? <1|2|12> <reps>`: plain record takes for the take tests (fw shadow::record_takes):
    /// lanes A/B, 1..=4 takes.
    ///
    /// `RTAKE? <1|2|12> <reps 1..4>` -> `RTAKE depth <d> reps <r> us <longest take> [L<ch> n <n>
    /// crc <hex> same <k>
    ///     min <c> max <c> jumps <j>]...` (plain takes of the whole held record, lanes drained in
    ///     turn; same = takes with take 0's CRC + count; blocking, loop-exempt) | `ERR RTAKE <why>`
    RecordTakes { lanes: [bool; 2], reps: u8 },
    /// `RDUMP? <1|2> H | R <p> | D <p>` (vectors for host tests): a re-take of the held record per query. H = depth,
    /// display window, CRC of the record take (R, full depth from the record start) and of the display take (D, the
    /// shadow's display pops); R/D <p> = codes 128p..128p+127 of that take.
    ///
    /// `RDUMP? <1|2> H` -> `RDUMP H L<ch> depth <d> mode <pass|zip N|interp N> start <s> len <n> crcR <hex> crcD
    ///     <hex>`; RDUMP? <1|2> R|D <p> -> `RDUMP R|D <p> <hex, 2 digits per code, <= 128 codes>` (held record, a re-
    ///     take per query: R = full depth from the record start, D = the display window; vectors for host tests);
    ///     `RDUMP? <1|2> W` -> `RDUMP L<ch> W lo <lo> hi <hi> part <whole|cut|roll>` (the
    ///     record take's written samples [lo, hi) of 0..depth, `start::Partial::samples`; a deep record cut by a stop
    ///     request holds stale store bytes outside them)
    RecordDump { lane: u8, what: Dump },
}

/// Span / seen / raw / FFT pages of the shown shadow run (fw console_cmd/pages.rs).
pub enum PageCmd {
    /// `SHADOWF? [p]` -> `SHADOWF -` (no finished FFT run of this record; the summary is the newest
    /// finished FFT run,
    ///     also while a loop run is Running) or `SHADOWF gen <g> n <N> src <ch> win <w> peak <bin>
    ///     <code> view start <s> zoom <z> mode <m> k <k> lin <l> ref <r> gain <g> fstart <clamped
    ///     start> marker <col|-> | view -`; with p (0..=9; of the shown finished run only):
    ///     `SHADOWF <p> <30 column codes 30p..30p+29>`; codes in power-code units (1 code = 1/64
    ///     octave of power); with a view, SHADOWS? CH2 = the FFT trace spans
    ShadowFft(Option<u8>),
    /// `SHADOWR? <p>` -> `SHADOWR -` (no finished RAW run of this record) or `SHADOWR gen <g> <p> <hex>` (FFT input
    ///     codes 128p..128p+127 of the last RAW run, p 0..=63 (8K) / 0..=127 (16K), two hex digits per i8 code; input
    ///     of the host f64 reference)
    ShadowRaw(u8),
    /// `SHADOWS? <p>` -> `SHADOWS -` (no finished run of this record) or `SHADOWS gen <g> <p> <t1>/<b1>,<t2>/<b2>
    ///     ...` (own spans of plot columns 10p..10p+9, p 0..=29, code rows, -128/127 = undrawn; diagnosis of the
    ///     second lane)
    ShadowSpans(u8),
    /// `SHADOWC? <p>` -> `SHADOWC -` (no SHADOW? compare of this record yet) or `SHADOWC gen <g> <p>
    ///     <t1>/<b1>,<t2>/<b2> ...` (composite extents seen by the last SHADOW? compare, same columns + format as
    ///     SHADOWS?; diagnosis)
    ShadowSeen(u8),
}

/// Flash chips and the FPGA image: SREAD?, SPI1, RELOAD (fw console_cmd/flash.rs).
pub enum FlashCmd {
    /// `SREAD? <sector 0..2047> <page 0..31>` -> `SREAD s <sector> p <page> n 128 <256 hex> crc <8
    /// hex>` (read only:
    ///     128 B of the SPI0 flash = the USB drive, bytes sector * 4096 + page * 128 ..; crc =
    ///     CRC-32 (zlib) of those 128 B, at the END so a cut line fails it; `ERR SREAD ..` while a
    ///     drive transfer runs or the drive is off; host d9_deep copies the partition with it: MBR
    ///     sector 0 first)
    SectorRead { sector: u16, page: u8 },
    /// `S1ID?`: JEDEC ID of the FPGA configuration flash (SPI1).
    Spi1Id,
    /// `S1CRC? <addr> <len>` (hex): CRC-32 (zlib) of an SPI1 range (any address: read only).
    Spi1Crc(u32, u32),
    /// `S1E <addr>` (hex): erase the 64 KiB SPI1 block (any block, fpgamap::image::erase_ok).
    ///
    /// `S1E <addr>` -> `S1E ok` | `S1E ERR low battery <mV> mV < 3500` | `S1E ERR battery unreadable` (no SPI1
    ///     access) | `S1E ERR <flash error>` (any 64 KiB block of SPI1, fpgamap::image::erase_ok); S1W has no battery
    ///     check (the image write is gated at its erases; pages in slot A [0, 0C0000) or slot B [100000, 200000)
    ///     only); both refuse before any SPI1 access with `S1E|S1W ERR bus busy 49 <hex4> ready <k>/20 <bus stats>`
    ///     unless reg 0x49 == 1 for 20 reads or a 50 ms sample is quiet (PB12 high, no PB13 edge) (recovery review
    /// Fpgamap::spi1bus)
    Spi1Erase(u32),
    /// `S1W <addr> <hex bytes>`: program 1..S1W_MAX bytes inside one page (slot A or slot B, fpgamap::image::program_ok);
    /// data = `Console::payload()`.
    Spi1Write(u32),
    /// `RELOAD` / `RELOAD A` (false): reload the FPGA through the loaded image's trigger (the
    /// bundle image: offset 0); `RELOAD B` (true): the slot B key (for A/B tests). BUNDLE: see the
    /// FPGA multiboot notes in docs/.
    ///
    /// `RELOAD [A|B]` -> `RELOAD <A|B> id <hex4> map_rev <n> build <hex4|-> expect <hex4> <n>
    ///     <match|mismatch|missing> ACQ started|refused|ERR calibration record` | `RELOAD failed no
    ///     trigger` (the loaded image ignored the key: nothing reloaded) | `RELOAD failed no image
    ///     answers` (FPGA dead until a power cycle; console, mass storage and S1* stay) | `ERR
    ///     RELOAD read-out busy` | `ERR RELOAD busy` (as above; a refusal writes no register).
    ///     BUNDLE RELOAD = the loaded image's own trigger (the bundle image reloads offset 0);
    ///     RELOAD B = the slot B key (for A/B tests; no image implements it yet -> `RELOAD failed
    ///     no trigger`). Bounded: the reply comes within fpgamap::image::RETURN_MS (4 s). RELOAD
    ///     under STOP runs: the FPGA reload ends the held record and the acquisition restarts
    ///     running. Aborts a shadow run first. Gate table (app/src/scangate.rs `scan_gate`;
    ///     fw/src/pass/shadow.rs `scan_gate_now`; reasons in the order read-out, shot, held; the
    ///     shadow loop is no input): PHASE SCAN refuses on screen_wait|csv, shot, held; RELOAD on
    ///     screen_wait|csv, shot; the Self-cal Done rescan skips on screen_wait|csv|shot
    ///     (correction stored, stored phase kept) and goes over a held record
    Reload(bool),
}

/// A console SCPI line (fw console_cmd/scpi.rs).
pub enum ScpiCmd {
    /// `SCPI <msg>`: the message is `Console::scpi_message()`.
    ///
    /// `SCPI <m>` -> program message <m> through the SCPI engine (instrument.rs, shared with USBTMC); the reply is
    ///     the SCPI response message ('\n' terminated), nothing when <m> has no query (errors: `SCPI :SYST:ERR?`)
    Line,
}

/// Reply line capacity incl. "\r\n", the one place that states it. The longest reply is `LOOP?`
/// with every field at its
/// maximum and the `ev` field: 327 B (tests.rs `replies_fit_a_line`); a larger `Line` pushes the
/// stack frames of its users over the 1 KB frame gate of the build checks. A longer reply is
/// split into several queries.
pub const LINE_CAP: usize = 336;

/// RDUMP? page size (codes) and the last page of the deepest record (64K single, deep-depth).
pub const DUMP_PAGE: usize = 128;

pub const DUMP_PAGES_MAX: u32 = 65536 / DUMP_PAGE as u32 - 1;

/// SREAD? geometry (= spi_flash SECTOR_SIZE / CAPACITY, checked by a const assert in the fw): 2048 sectors of 4096 B, 32 pages of 128 B.
pub const SREAD_SECTORS: u32 = 2048;

pub const SREAD_PAGE: usize = 128;

pub const SREAD_PAGES: u32 = 4096 / SREAD_PAGE as u32;

/// What `RDUMP?` returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dump {
    Header,
    /// `W`: the written part of the held record (TAKE_LEN / TAKE_START / TAKE_REF of a record take, `start::Partial`).
    Written,
    Record(u16),
    Display(u16),
}

/// Ends a reply cut at LINE_CAP: `~` glued to the last token (a cut number never parses) + the line end, so the
/// host never waits for a "\r\n" that did not fit (SCAL? idle with a long trace, 320 B and no line end).
pub const CUT_TAIL: &[u8] = b"~\r\n";

/// One reply line (fixed capacity, no allocation). Content up to LINE_CAP; a write past it ends the
/// line with CUT_TAIL (over the last content bytes if needed) and every later write is refused. The
/// array is LINE_CAP bytes: its size is the stack frame of every function that holds a `Line`.
pub struct Line {
    /// Written up to `len` (no zero-fill: a reply line is built per command, its unwritten tail is never read).
    bytes: [core::mem::MaybeUninit<u8>; LINE_CAP],
    len: usize,
    cut: bool,
}

impl Line {
    pub fn new() -> Self {
        Line { bytes: [core::mem::MaybeUninit::uninit(); LINE_CAP], len: 0, cut: false }
    }
    /// Ends the line with CUT_TAIL (out of line: the hot write! sites stay small, fast-flash budget).
    #[cold]
    #[inline(never)]
    fn cut_here(&mut self) -> core::fmt::Result {
        let at = self.len.min(LINE_CAP - CUT_TAIL.len());
        self.write_at(at, CUT_TAIL);
        self.len = at + CUT_TAIL.len();
        self.cut = true;
        Err(core::fmt::Error)
    }
    /// True when a write did not fit (the line ends with CUT_TAIL).
    pub fn is_cut(&self) -> bool {
        self.cut
    }
    pub fn as_bytes(&self) -> &[u8] {
        // SAFETY: bytes[..len] were all written (`write_at` is the only writer, len never passes its end).
        unsafe { core::slice::from_raw_parts(self.bytes.as_ptr().cast::<u8>(), self.len) }
    }
    /// Writes `s` at `at` (`at + s.len() <= LINE_CAP`, checked by the slice index).
    fn write_at(&mut self, at: usize, s: &[u8]) {
        for (d, &b) in self.bytes[at..at + s.len()].iter_mut().zip(s) {
            d.write(b);
        }
    }
    /// Writes the reply `r` at the end of the line.
    #[inline(always)] // the code of a reply stays under its own `console::reply` name (cold: memory.x)
    pub fn say(&mut self, r: impl ReplyText) {
        r.write(self);
    }
    /// Appends bytes (the `Write` rules: a write past LINE_CAP ends the line with CUT_TAIL, later writes refused).
    pub(crate) fn put(&mut self, s: &[u8]) -> core::fmt::Result {
        if self.cut {
            return Err(core::fmt::Error);
        }
        let room = LINE_CAP - self.len;
        if s.len() > room {
            return self.cut_here();
        }
        self.write_at(self.len, s);
        self.len += s.len();
        Ok(())
    }
}

impl Default for Line {
    fn default() -> Self {
        Self::new()
    }
}

impl Write for Line {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.put(s.as_bytes())
    }
}

pub struct Console {
    line: [u8; LINE_MAX],
    len: usize,
    overflow: bool,
    /// Length of the last complete line (its bytes stay in `line` until the next byte arrives).
    last_len: usize,
}

impl Console {
    pub fn new() -> Self {
        Console { line: [0; LINE_MAX], len: 0, overflow: false, last_len: 0 }
    }

    /// Feed one received byte; a complete line returns the action. `stat` writes the `STAT?` reply
    /// (called when the reply is written).
    pub fn feed<'a>(&mut self, byte: u8, stat: &'a dyn Fn(&mut Line)) -> Action<'a> {
        if byte != b'\r' && byte != b'\n' {
            if self.len < LINE_MAX {
                self.line[self.len] = byte;
                self.len += 1;
            } else {
                self.overflow = true;
            }
            return Action::None;
        }
        let len = core::mem::replace(&mut self.len, 0);
        self.last_len = len;
        if core::mem::replace(&mut self.overflow, false) {
            return err_line_too_long();
        }
        let line = &self.line[..len];
        if line.is_empty() {
            return Action::None;
        }
        parse_line(line, stat)
    }
    /// The data bytes of the last `S1W` line (validated by the parser), decoded into `out`; returns the byte count.
    pub fn payload(&self, out: &mut [u8; S1W_MAX]) -> usize {
        let line = &self.line[..self.last_len];
        let Some(i) = line.get(4..).and_then(|r| r.iter().position(|&b| b == b' ')) else {
            return 0;
        };
        let digits = &line[4 + i + 1..];
        let n = (digits.len() / 2).min(out.len());
        for (k, o) in out[..n].iter_mut().enumerate() {
            *o = (nibble(digits[2 * k]) << 4) | nibble(digits[2 * k + 1]);
        }
        n
    }

    /// The program message of the `Action::Scpi(ScpiCmd::Line)` line just returned by `feed`.
    pub fn scpi_message(&self) -> &[u8] {
        &self.line[SCPI_PREFIX.len().min(self.last_len)..self.last_len]
    }
}

impl Default for Console {
    fn default() -> Self {
        Self::new()
    }
}

/// The `FFT?` reply: `FFT off`, or `FFT hz_per_div <Hz> start_hz <Hz> stop_hz <Hz> peak_hz <Hz|-> peak_db <dB|->` printed
/// by ui::fft_label::FftLabel::query, the same values the screen label and range text show.
/// `label` = `FftLabel::new(fft, Acq::rate_milli_sps, shown_peak(..))` (bin, dBFS code; no view = no peak).
pub fn fft_query_reply(label: Option<&ui::fft_label::FftLabel>) -> impl ReplyText + '_ {
    reply::line(move |out| {
        let _ = match label {
            Some(l) => l.query(out),
            None => out.write_str("FFT off"),
        };
    })
}

/// The reply line `text` (the text, then "\r\n").
pub fn reply(text: &str) -> Reply<'_> {
    reply_lit(text.as_bytes())
}

/// `reply` for a `lit!` byte literal.
pub fn reply_lit(text: &[u8]) -> Reply<'_> {
    Reply::Text(text)
}

/// A reply not written yet: the values it prints, no text. A reply builder returns one, only the
/// owner of the `Line` writes it (`Line::say`), so no line is passed or copied by value.
pub trait ReplyText {
    fn write(self, out: &mut Line);
}

impl<F: FnOnce(&mut Line)> ReplyText for F {
    #[inline(always)]
    fn write(self, out: &mut Line) {
        self(out);
    }
}

/// The reply of a line the parser answers itself, or of a fixed text.
#[derive(Clone, Copy)]
pub enum Reply<'a> {
    /// This text, then "\r\n".
    Text(&'a [u8]),
    /// `ID?`
    Id,
    /// `STAT?`: the `stat` writer given to `Console::feed`.
    Stat(&'a dyn Fn(&mut Line)),
}

impl ReplyText for Reply<'_> {
    #[inline(never)]
    fn write(self, out: &mut Line) {
        let _ = match self {
            Reply::Text(text) => out.put(text),
            Reply::Id => {
                out.put(lit!(b"ID Re:OWON HDS307S ")).and_then(|()| out.write_str(VERSION))
            }
            Reply::Stat(stat) => return stat(out),
        }
        .and_then(|()| out.put(lit!(b"\r\n")));
    }
}

#[cfg(test)]
impl Reply<'_> {
    /// The bytes sent.
    pub(crate) fn as_bytes(&self) -> reply::std::vec::Vec<u8> {
        let mut l = Line::new();
        l.say(*self);
        l.as_bytes().to_vec()
    }
}

/// Where a screenshot goes (console `SCREENSHOT [FLASH]`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ShotTarget {
    /// Streamed over this console (fpgamap::glass::shot_stream), no flash write.
    Usb,
    /// The BMP file of Save > File > Image (fpgamap::glass::shot).
    Flash,
}

/// Most reads per `XR` command: 250000 reads at ~0.15 us take ~37.5 ms, longer than one main-loop
/// pass (the host sends
/// 4 commands for 10^6 reads).
pub const XR_MAX_READS: u32 = 250_000;

#[cfg(all(test, feature = "debug-cmds"))]
mod tests;
#[cfg(all(test, feature = "debug-cmds", not(feature = "debug-deep")))]
mod tests_deep;
#[cfg(test)]
mod tests_garbage;
#[cfg(all(test, not(feature = "debug-cmds")))]
mod tests_rescue;
#[cfg(test)]
mod tests_words;
