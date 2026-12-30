# console: CDC service console grammar

Parsing only (one ASCII command per line -> `console::Action`) and reply text (`src/reply/`). The commands and their replies
are the table below; the fw handlers are in `mcu/fw/src/console_cmd/`.

## Modules

- `args`: argument parsing (the number parser, names, hex, the argument types of GEN, SHADOW FFT, SCAL SET)
- `command`: the commands, one enum per domain
- `gate`: whether a console read-back may run now
- `line`: the reply line buffer and the fixed reply texts
- `link`: the terminal state of the CDC port
- `loop_stat`: the main-loop time histogram of `LOOP?`
- `parse`: the grammar interpreter and its row table
- `reply`: the reply formatters, one file per command domain
- `resetcause`: the reset cause of the app start, decoded for `UP?`

## Reply lines

A reply is a text line or a raw record, `%<TAG> <token> <token> ...`; both end with CR LF. A line cut at its capacity
(`LINE_CAP`) ends with `~`, and the token before the `~` is not whole.

| Token of a record | Written as |
|---|---|
| word | signed hex, 32 bit: `-` and the magnitude when bit 31 is set, lowercase, no leading zeros (0xFFFFFFFF = `-1`) |
| 64-bit value | two words: low, high |
| string | the bytes; a name without a space |
| text | its length in bytes as a word, then a space and the bytes; may hold spaces |

A script of the authors' toolchain (not published) turns a record into its text line; `mcu/host/src/raw_record.rs` does it for the host render.

A value that is not there is never told by a number that a present value could have:

| Place | No value |
|---|---|
| a text line; a string or text field of a record | `-` |
| words of a record at a fixed place | a flag of the same record before the value is 0 (a word of its own, or a bit of a flags word) and the value's words are 0, a text is empty |
| words of a record that are left out | the flag is 0 and nothing stands for the value: the next field follows at once |

The doc of the function in `src/reply/` that writes a tag shows which of the two it is: `0 | 1 <words>` and `[ .. ]` are left
out, `<set> <words>` stays in place.

## Commands and replies

One row per command, in the order of the grammar (`src/parse/table.rs`, which holds the limits and the usage text of a refused
argument). A line that no row takes gets `ERR unknown command`. The reply is written here as the text a reader sees: where a
`%TAG` stands in front, the unit sends that record and the host tools print the text. A file and a name (`device.rs` `stat`)
stand for a long reply: the doc of that function in `src/reply/` lists its fields. `ERR` replies that only name a wrong
argument are left out. `<ch>` is 1 or 2.

The command language of the scope is SCPI, on the serial port as on USBTMC. Two kinds of lines on the serial port are not
SCPI: the update lines (the rescue set), whose `RAMLOAD` lines are shared with the rescue program, which has no SCPI; and
the test commands (`debug-cmds`), which act on the hardware directly.

A line whose first byte is `*` or `:` is no command of the table: in every build it goes whole, as one program message, to the
SCPI engine that USBTMC uses too. The reply is the response message: nothing without a query or for an unknown header, an
empty line for a known query that failed; errors are read by `:SYSTem:ERRor?`. While USBTMC reads a screen record the answer is `ERR SCPI busy (USBTMC read in progress)`.

Every build (rescue set):

| Command | What it does | Reply |
|---|---|---|
| `ID?` | names the firmware | `ID Re:OWON HDS307S <version>` |
| `STAT?` | mass storage counts since the start, SPI flash, settings store, display kind and the frames of its setup sent after the last FPGA image load | `device.rs` `stat` |
| `BAT?` | battery ADC reading; `ext 1` = external power | `%BAT` `BAT mV <n> raw <n> vref <n> (<min>..<max>) vdda <n> ext <0\|1>` or `BAT err <why>` |
| `UP?` | time since the start, all reset causes joined by `+` (`-` = none), `dbg 1` = a debugger is or was attached since power-on | `UP ms <n> reset <causes> dbg <0\|1>` |
| `CRASH?` | last crash record (see below); not erased | `CRASH none`, `CRASH panic <hex>..` or `CRASH <kind> [irq <n>] pc <hex> lr <hex> cfsr <hex>` |
| `REBOOT` | USB detach, system reset | `REBOOTING` or `ERR mass storage transfer in progress` |
| `FPGA?` | register 0x49 (1 = design up), the loaded image and the expected one; scope functions run only at `match`; `restore` = the restore image, `build` is its build word; a second line when only a power-on loads slot A | `%FPGA` `FPGA 49 <hex> id <hex4> map_rev <n> build <hex4\|-> expect <hex4> <n> <match\|mismatch\|missing\|restore> bus <ctl>/<wt> image_kind <hex\|->` |
| `S1ID?` | JEDEC id of the FPGA configuration flash | `%S1ID`, `ERR no image answers` (register 0x49 is not 1: the FPGA may be loading from this flash, which is not read) |
| `RELOAD`, `RELOAD A`, `RELOAD B` | the FPGA loads slot A or slot B (the failsafe copy); ends the held record, the acquisition starts again; the answer comes within `fpgamap::image::RETURN_MS` and the display setup (330 ms) | `%RELOAD` `RELOAD <A\|B> <image as FPGA?> ACQ <outcome>`, `RELOAD failed no trigger` (nothing loaded), `RELOAD failed slot <A\|B> empty` (no bitstream in that slot: nothing done, the acquisition goes on), `RELOAD failed slot <A\|B> incomplete` (the write of that slot did not end: the same), `RELOAD failed no image answers` (FPGA dead until a power cycle), `ERR RELOAD <why>` (nothing done) |
| `S1CRC? <addr> <len>` | CRC32 of an SPI1 range, hex numbers | `%S1CRC`, `ERR no image answers` (as `S1ID?`) |
| `RAMLOAD <bytes>` | start taking a RAM-loader image of this many bytes into the staging buffer; the acquisition stops while a take runs and its on-screen trace freezes; a take drops after 5 s with no line | `RAMLOAD ok`, `ERR RAMLOAD <why>` |
| `RAMLOADW <off> <hex bytes>` | the next line of the image: 1 to 128 bytes at byte offset `off` (hex), which must equal the bytes taken so far | `RAMLOADW ok`, `ERR RAMLOADW <why>` (not started, wrong offset, past the end) |
| `RAMLOADX` | drop the image being taken; the scope then restarts. Without a take: nothing | `RAMLOADX ok` |
| `RAMLOADGO` | the image is whole: check its header, link address, length, entry and CRC, the battery floor and that no task runs (`busy`: a drive transfer, a data log, a file save, an arbitrary-wave load, a Self-cal), write a pending settings change, then start it | `ERR RAMLOADGO <why>` (`ERR low battery ..` as the flash commands), then the scope restarts; `ERR RAMLOADGO not started` without a take (no restart); on a pass no answer: the app detaches from USB and the loader appears as USB device 5345:1236 |

From the first `RAMLOAD` on the staging buffer, which is the acquisition memory, belongs to the take, and the scope never returns to the acquisition: the take ends in the loader or, on `RAMLOADX`, the 5 s time-out or a refused `RAMLOADGO`, in a restart as `REBOOT` (files and settings flushed; a running drive transfer is waited for; `RAMLOAD` meanwhile: `ERR RAMLOAD restarting`). During the take the glass keeps its last frame, keys (but the power key), USBTMC and file saves rest, and every console command but the `RAMLOAD*` ones is refused with `ERR taking image`.

Test commands, in builds with `debug-cmds` only:

| Command | What it does | Reply |
|---|---|---|
| `BAT FORCE <mV>`, `BAT FORCE OFF` | this reading in place of the ADC, for the status slot and the low-battery decision; lost at reset | `BAT FORCE <mV>`, 0 = the ADC again |
| `KEY?` | keypad word (3ff = idle), key code, presses | `%KEYW` `KEY word <hex3> code <n\|?> presses <n> last <n>` |
| `LED?` | the light of the Run/Stop key: the driven level of its pin (0 = green, 1 = red), its mode field (2 = push-pull output, 2 MHz), and the time from the entry of `main` to the first red | `LED level <0\|1> mode <n> red <us> us` |
| `HANG` | watchdog test: the main loop spins without a kick, the reset comes first unless the watchdog is stopped; refused with a debugger | `HANG no kick <ms> ms`, later `HANG SURVIVED` when no reset came; `ERR HANG <why>` or `ERR mass storage transfer in progress` |
| `DMM?` | multimeter link and last raw frames | `%DMM` `device.rs` `dmm` |
| `DMMUI?` | hold flag and note line of the DMM screen | `DMMUI hold <0\|1> note "<text>"` |
| `DMMPWR <0\|1>` | multimeter power line | `DMMPWR OK` or `ERR DMMPWR link closed` |
| `GENZ <counts>` | generator zero trim, in force at once and stored | `%GENZ` `GENZ <counts> ref <n>` or `GENZ <counts> no master` |
| `GEN OFF`, `GEN <shape> <Hz> <mVpp> [<offset mV> [<ohm>\|HZ]] [SYM=..] [DUTY=.. RISE=.. FALL=..]` | sets the generator and the GEN screen; `SYM` belongs to RAMP, the other three to PULS | `GEN on band <hex4> ref <n> gain <n> phase <hex12>`, `GEN off`, `GEN no master`, `GEN not clean image <hex4>`, `GEN busy` |
| `GEN?` | the generator state; its values are the arguments of `GEN` | `%GEN` `device.rs` `gen_query` |
| `GEN MOD?`, `GEN MOD OFF`, `GEN MOD SWEEP ..`, `GEN MOD AM ..`, `GEN MOD FM ..`, `GEN MOD BURST ..` | reads / sets the modulation, as SCPI `:FUNCtion:MODulation` | `%GENMOD` `device.rs` `gen_mod`, or `ERR GEN MOD refused ..` |
| `GEN TRIG` | one burst, as `*TRG`; Burst with the manual start only | `GEN TRIG OK` or `ERR GEN TRIG needs BURST MANUAL, output on` |
| `BL <duty>` | backlight, 0 to 1000 | `BL <duty>` |
| `REG? <r>`, `REG <r> <v>` | one FPGA register read / write, decimal; a FIFO register pops at a read; no write to 252, the display's serial bus | `%REG` `REG <r> <v>` |
| `MEM? <hex addr> <hex len>` | 1 to 90 (hex) bytes of the MCU's RAM or program flash, read in one main-loop pass; the bounds are the `_chip_` symbols of `mcu/fw/memory.x`; the stack guard at the RAM base is refused, a read there would fault | `MEM <hex addr> <hex len> <hex bytes>`; `ERR MEM range` for any other range or length |
| `LOOP?` | pass times, stack reserve, sweep, USB and FPGA event counts | `%LOOP` `loop_stat.rs` `loop_status` |
| `LOOP BINS?` | passes below 100, 250, 500 us, 1, 2, 5, 10, 20, 30, 50, 100 ms and the rest | `%BINS` `BINS <12 x n>` |
| `LOOP STEPS?`, `LOOP NS?` | slowest take-run poll in us / passes, per step tag; 18 = deferred FFT compute, 19 = span upload, 20 = decode read | `%STEPS` `STEPS <21 x us>`, `%NS` `NS <21 x n>` |
| `LOOP SUMS?` | summed time per step tag; `rd` / `cons` = FIFO reads / their consumers of the measure step | `%SUMS` `SUMS <21 x ms> \| rd <ms> cons <ms>` |
| `LOOP SWEEP?` | band sweeps of the screen | `%SWEEP` `loop_stat.rs` `sweep` |
| `LOOP BANDS?` | cost of each band at its last draw, 0 = not drawn on this page; `LOOP CLEAR` keeps it | `%BANDS` `BANDS <30 x us>` |
| `LOOP EV?` | passes that saw 'record done'. The loop clears that event bit: a record finished when n rises between two reads. `LOOP CLEAR` keeps it | `%EV` `EV rec <n>` |
| `LOOP READY?` | waits from a take write to READY, the first take of a run apart from its re-windows; a timed-out wait is not counted | `%READY` `READY first us <sum> n <n> max <us> rewin us <sum> n <n> max <us>` |
| `LOOP CLEAR` | starts the statistics again; the stack reserve stays | `LOOP CLEARED` |
| `XE` | the next band push reads a reserved address: the DMA error path must recover | `XE armed: the next band push reads a reserved address` |
| `SCREEN <n>` | draws a test screen until the next live redraw | `%SCREEN` `SCREEN <n> <name> words <n> us <us>` |
| `NOTE?` | note line of the page that is up | `NOTE <tag\|-> <text\|->` |
| `FOCUS?` | what the arrow keys act on | `FOCUS <CH1\|CH2\|HOR\|TRIG\|CURSOR\|FFT>` |
| `GENUI?` | the GEN page's own state, for `uirender --gen` | `keys.rs` `gen_ui` |
| `REF?` | shown REF waveforms, stored slots | `refs.rs` `query` |
| `CALIB?` | `SYSTEM/CALIB.BIN` against the factory calibration record in the internal flash (the bytes behind the record do not count) | `CALIB <state>[: <why>]` |
| `SHOT?`, `SHOT? <us>` | compares the glass with the drawn frame, key pixels left out; us = wait between two reads | `%SHOT` `screen.rs` `shot`, or `ERR SHOT? busy` |
| `FRAME?` | the drawn screen, no read-back; for `uirender --frame` | the lines of `fpgamap/src/glass/frame_dump.rs`, or `FRAME abort <row>` when the host takes no bytes |
| `SCREENSHOT` | the read-back of the glass; for `uirender --shot`; a running recorder pauses | the lines of `fpgamap/src/glass/shot_stream.rs`, `SHOT abort <row> <host\|ready\|stale>`, `ERR SCREENSHOT busy`, or `ERR SCREENSHOT screen not complete, retry` |
| `SCREENSHOT FLASH` | Save > File > Image | `SCREENSHOT flash IMAGE<n>.BMP`, later the `SAVE` line; `ERR SCREENSHOT busy`, or `ERR SCREENSHOT screen not complete, retry` |
| `PIX? <p>` | 16 pixels of the read-back from pixel p, row by row | `%PIX` `PIX <p> <16 x hex RGB565>[ timeout]`, or `ERR PIX? busy` |
| `KEY <name>` | one press of a panel key | `KEY <name> <event>`; an event `Ignored` may still have moved the focus target |
| `KEY <name> HOLD <ms>` | a held panel key, 1 to 10000 ms, with its repeats | `KEY <name> HOLD <ms> <started\|refused>` |
| `ACQ`, `ACQ <tb>` | starts the acquisition with the user setup, with another timebase index when given | `ACQ started tb <n>` or `ACQ ERR <why>` |
| `MEAS? <ch>` | last measurement of the channel and the counter | the report of `fpgamap::measure::report`, or `MEAS ERR <why>` |
| `FFT?` | what the FFT label shows | `FFT off` or `FFT hz_per_div <Hz> start_hz <Hz> stop_hz <Hz> peak_hz <Hz\|-> peak_db <dB\|->` |
| `FFT 0`, `FFT 1` | FFT view off / on with the default settings | `FFT off`, `FFT on` |
| `FFT 1 <RECT\|HANN\|FLAT> <src> <size> <zoom> <start> <N\|A\|M> <k> <lin> <marker> <ref> <gain>` | FFT view with these settings; src 1, 2, 3 = Math, 4 = CH1+CH2; size 0 to 3 = 8192 >> size points, 4 = 16384 | `FFT on view` |
| `SETUP?`, `SETUP2?`, `SETUP3?`, `SETUP ALL?` | the state one page is drawn from; only `ALL` gives the three lines of one pass | `%SETUP`, `%SETUP2`, `%SETUP3`: `keys.rs` `setup`, `Setup2`, `Setup3` |
| `AUTO?` | the last look of the AUTO key: its number in the press, the ms since the key and since its start, what followed, and what it was taken with and showed (extremes in codes, frequency in mHz) | `AUTO <pass> ms <since key> wait <ms> <next\|Signal\|NoFrequency\|Nothing\|refused> r <r1>/<r2> ch1 <min>/<max> <mHz\|-> ch2 ..`, `ch<n> -` = off or no reading, `AUTO -` = none yet |
| `SLOT?` | setting slots S1..S8: used, empty, unreadable | `SLOT <8 x U\|E\|?>` |
| `SLOT CLR <1..8>` | empties one slot | `SLOT CLR <n> <ok\|err>` |
| `SCAL?` | state and trace of the run | `%SCAL` `selfcal.rs` `query` |
| `SCAL? <ch> <LO\|HI\|BW\|AD\|MI>` | the correction in force over the ranges: end points, 20 MHz limit, ADC halves, mean per code | `%SCALC` `selfcal.rs` `end_codes` |
| `SCAL SET <ch> <range> <LO\|HI\|BW\|MI> <code>` | one cell of the correction in force, in RAM only | `%SCALSET` `selfcal.rs` `set` |
| `SCAL GAIN <ch>` | gain ratio of the ADC halves from the own generator (sine 1.003 MHz, output on); called again until the result, which is stored | `%SCALGAIN` `selfcal.rs` `gain`, or `ERR SCAL GAIN: <why>` |
| `FE?` | words of the last front-end write | `%FE` `selfcal.rs` `fe` |
| `PHASE?` | capture phase, how it was chosen, last scan | `%PHASE` `selfcal.rs` `phase` |
| `PHASE SCAN` | scans again, then restarts the acquisition; a clean result is stored; refused while a held record would be lost | the `PHASE?` line, `%PHERR` `PHASE ERR <why>`, or `ERR PHASE SCAN <why>` (nothing done) |
| `PHASE LOG? <page>` | records of the last scan, 12 per page, page 0..3 | `%PLOG` `selfcal.rs` `plog` |
| `PHASE <0..63>` | this phase until the next FPGA configuration | the `PHASE?` line, or `ERR PHASE no scope image` |
| `SHADOW`, `SHADOW FFT <8\|16> <1\|2> <RECT\|HANN\|FLAT> [RAW]` | one take run on the held record, with the FFT; `RAW` keeps the input codes and computes nothing. Send `SHADOW LOOP 0` first: the loop starts its next run at once | `SHADOW started` or `ERR SHADOW <why>` |
| `SHADOW DEPTH <0\|8192\|16384>` | record depth in samples, 0 = the menu's; restarts the acquisition | `SHADOW DEPTH <samples> started <0\|1>` or `ERR SHADOW DEPTH read-out busy` |
| `SHADOW LOOP 0`, `SHADOW LOOP 1`, `SHADOW LOOP FFT <8\|16> <1\|2> <RECT\|HANN\|FLAT>` | take runs back to back, on from boot: they give the traces and the measurements | `SHADOW LOOP <on\|off>` |
| `SHADOW LOOP END` | the run in flight finishes, then the loop is off | `SHADOW LOOP end` |
| `SHADOW LOOP?` | counters of the loop; `waiting` = takes without a trigger event, not failed ones | `%SLOOP` `take_run.rs` `loop_status` |
| `DECODE?` | the decode job and its first entries | `%DECODE` `held.rs` `decode_status` |
| `MASK?` | Hold mode, Mask counts | `%MASK` `held.rs` `mask_status` |
| `ETS?` | ETS bins, fed and rejected records | `%ETS` `held.rs` `ets_status` |
| `SHADOW?` | the last run; a finished one is compared with the glass | `SHADOW <idle\|running\|waiting\|stale>`, `SHADOW failed <why>`, or `%SHCMP` `take_run.rs` `compare` |
| `SHADOWM? <ch>` | raw measure results of the newest finished run | `%SHM` `take_run.rs` `meas`, or `SHADOWM <ch> -` |
| `SHADOWM? <ch> stats <0\|1>` | statistics of the chosen measure types, three per page; Measure Source Math answers to either `<ch>` | `%SHMS` `take_run.rs` `meas_stats` |
| `RDUMP? <ch> H`, `RDUMP? <ch> W`, `RDUMP? <ch> R <p>`, `RDUMP? <ch> D <p>` | a new take of the held record per call: header, written part, 128 codes of the record / of the display window | `record.rs` `dump_header`, `dump_written`, `dump_page`, or `ERR RDUMP <why>` |
| `RTAKE? <1\|2\|12> <reps>` | 1 to 4 takes of the whole record; `same` = takes equal to the first | `record.rs` `rtake`, or `ERR RTAKE <why>` |
| `SREAD? <sector> <page>` | 128 bytes of the USB drive's flash. The CRC32 stands last: a cut line fails it | `SREAD s <sector> p <page> n 128 <hex> crc <hex8>` or `ERR SREAD <why>` |
| `SHADOWF?`, `SHADOWF? <p>` | FFT summary of the newest finished FFT run; page p: 30 columns, 1 code = 1/64 octave of power | `pages.rs` `fft_summary`; `SHADOWF <p> <30 x code>`; `SHADOWF -` |
| `SHADOWS? <p>` | trace spans the MCU computed, 10 plot columns per page; -128/127 = not drawn | `SHADOWS gen <g> <p> <top>/<bottom>,<top>/<bottom> ..` or `SHADOWS -` |
| `SHADOWR? <p>` | 128 FFT input codes of the last `RAW` run | `SHADOWR gen <g> <p> <hex>` or `SHADOWR -` |
| `SHADOWC? <p>` | as `SHADOWS?`: the spans the last `SHADOW?` read from the glass | `SHADOWC gen <g> <p> ..` or `SHADOWC -` |

## The crash record

`CRASH?` reads a record in RAM that survives a reset and is lost at power-off. A panic lists up to five calls, innermost first.
Resolve them with the release ELF of the build that `ID?` names: `arm-none-eabi-addr2line -ifCpe hds307s-fw <hex>..`. The first
function outside `core` panicked. The `core` name does not prove the kind, because equal functions are merged (a division by zero
can read `panic_already_borrowed`); line `?` = several panics of that function share one call. `0xfffffff6` or `0xffffffe6` =
an interrupt came in there.

## A reply that was lost

The CDC transmit queue holds 1024 bytes (`fw/src/cdc_tx.rs`). A console reply line that does not fit is dropped whole. The
next reply that fits is led by the text line `ERR reply lost`: the host that sent many lines without reading knows its
answers stopped before this one. The line is told once per loss; a terminal that opens (below) starts without it.

## A terminal that opens

When the host sets DTR on the CDC port (`Console::link`, called by `console_dispatch` once per pass) the half line a closed
terminal left is dropped and the replies still queued are dropped: the first line of a new terminal gets its own answer
only. A bus reset clears DTR, so the next open is again a start. A host that never sets DTR sees no change.

## Builds (features, Cargo.toml)

| Build | Feature set | Grammar |
|---|---|---|
| rescue | `hds307s-fw --no-default-features` | rescue set only: ID? STAT? BAT? UP? CRASH? REBOOT FPGA? S1ID? S1CRC? RELOAD [A\|B] RAMLOAD RAMLOADW RAMLOADX RAMLOADGO, and SCPI lines |
| default image | `debug-cmds` (fw default) | every command |

Every test command stays in the default image. The build without them is for a flash that is short; a test command then
answers an `ERR` line.

Host tests: `cargo test -p console --target x86_64-unknown-linux-gnu` (default), `--no-default-features`
(rescue set, src/tests_rescue.rs; part of `toolchain/check/code_gate.sh --full`).
