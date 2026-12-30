# fpgamap

The FPGA side of the app: the sequences over `regs::Bus`. Tests: `src/tests.rs`, per module and
`tests/`; test data: `mcu/README.md`. Host tests (cwd `mcu/`): `cargo test -p fpgamap --target
x86_64-unknown-linux-gnu` (unit tests in `src/tests.rs` and the modules, recorded unit vectors in
`tests/unit_vectors.rs`).

## Modules

The list equals `src/lib.rs`. A module that writes the bus for a `scope-core` module of the same
name (acq, fe, window, take, spans, refwave, gen; `start` for `scope_core::setup`) holds only the
bus part; the model and the pure analysis stay in `scope-core`. Nothing of `scope-core` is
re-exported here; `regs`, `Bus` and `Burst` are.

- `acq`: acquisition setup writes (channels, rate, record shape, trigger) in the record contract's
  order
- `acquire`: the acquisition owner: image gate of a start, the start sequence with the capture
  phase, RUN/STOP state with the screenshot hold, record generation, trigger readings
- `adc_side`: the ADC of the board the firmware is built for (`HDS_BOARD`, default `hds307s`; a
  board without a line there does not compile). `lvds`: the start of the LVDS ADC of the boards
  `hds2102_ls` and `hds2202_ls`, one step per poll, and the watch over its link; `lvds/words.rs`: its set-up words;
  `lvds/clock_chip.rs`: the clock chip of `hds2202_ls` that makes the sample clock.
- `events`: the FPGA events register, read once per pass, cleared, the error events counted
- `fe`: front-end writes (coupling, attenuator, bandwidth limit, gain, DMM auxiliary row)
- `gen`: generator bus sequences: table upload `Upload`, `apply` / `retune` / `stop`, the modulation
  writes `mod_hw` / `mod_trigger`
- `glass`: the register side of the overlay frame: palette, band upload, backlight, progress word,
  pixel read-back, screenshot `shot` / `shot_stream`, `compose`, `trace_compare`, `frame_dump`, the
  `BandFrame` trait that `ui::Frame` implements (see "The glass" below); `panel_setup`: the frames
  that set up the LCD's controller after every image load
- `start_image`: the rule at the start of the app: fingerprint of slot A against the one the FPGA loaded
- `image`: which FPGA image is loaded, the SPI1 layout, the reload trigger (see "Image reload")
- `lock`: what the app does when an FPGA PLL lost its lock (one reload, then tell the user)
- `phase`: the capture phase of the ADC clock: the scan, the check of a stored phase, the choice
- `refwave`: reference waveform upload and show
- `screen_wait`: the suspended screen read-out of an SCPI `CHn?` query
- `span_port`: test model of the compositor's trace port (test builds, feature `span-port-model`)
- `spans`: span upload (`FrameUpload`) to the compositor and the display math lanes
- `spi1bus`: the SPI1 bus gate (quiet bus) before any configuration flash write
- `start`: start / stop / pan / resume of the recorder, held-record rules
- `stats_regs`: the FPGA statistics rows (reciprocal counter, extremes of the level block) behind the `Bus`
- `take`: the take plan's bus writes and the read of the written part of a record
- `take_run`: the take-run step machine, generic over `Bus + Burst` (see "The take run")
- `window`: window and render writes, screen take
- the `WriteRegs` trait writes a `scope-core` value that is written whole to the bus

## Image reload

Slot A (SPI1 offset 0) is the one image the power-on configuration loads; the app
reloads it at its start when an update changed it (`start_image`), at most once. Slot B (SLOT_B..SLOT_B_END) holds the restore image, reached through the jump record (docs/18) or on request
(console `RELOAD B`). Only the RAM loader writes the jump record at 0x0D0000. The reload (source
fpga/common/multiboot.py, `MultibootTrigger`): register 0xBE = key, 1 ms, 0xBE = 0 (the reboot line
is a low pulse: the release gives the edge); reg 0x49 leaves 1 within `LEAVE_MS` and is 1 again for
`STABLE` reads; the whole wait ends within `RETURN_MS`. The key picks the slot
(regmap_v3.RELOAD_SLOTS: `RELOAD_KEY` = offset 0, `RELOAD_KEY_B` = SLOT_B); an image without the
slot B key ignores it (`NoTrigger`). `Loadable::check` reads the header of the slot and the
span the RAM loader writes last (`HELD_AT`, `HELD_LEN`) first: without a bitstream there, or with that
span still erased (0xFF), nothing is written, because the FPGA would not get the image.

## The glass

Overlay pixel codes: 0 = colour key, 1 = white, 2 = black, 3..15 = palette registers 0xC0..0xCC.

Read-back (`readback`): after the 0x60 strobe the ready row (0x64) is never stale. The compositor's
shot_ready (= idle and not accept) is 0 from the clock after the write was decoded, at the latest
48 ns after NWE fell (6 clocks at 125 MHz: write sample 32-40 ns, command register one clock
later), until the capture is complete. The first read of 0x64 cannot sample the status earlier than
24 ns after NOE fell, and NOE falls only after the write has ended (NWE low 75 ns in this firmware,
41.7 ns in the fastest write the console can select): at least 99 ns (65.7 ns) after NWE fell, 6
(2) clocks later than the ready 0. So the reader needs no wait for a 0 first (fpga/scope/compose.py
and the FPGA facade `_read_mux`).

`FRAME?` lines (`frame_dump`; each ends CR LF, hex digits lower case):

- `F <y:3> <320 hex>`: screen row y (000..239), one hex digit per pixel code, x ascending; the byte
  view is the pixels (x, x + 1) as two digits, high nibble first (328 B per line, `ROW_MAX`).
- `S <ch> <col0:3> <50 x ttbb>`: plot columns col0..col0 + 49 of span lane ch (1|2; 3 = lane 2):
  per column top then bottom as two-digit hex of the i8 (two's complement; EMPTY = 80 7f); 6 lines
  per lane (`SPAN_MAX`), 18 S lines. They are the last trace frame written to the span port (XY and
  no setup = EMPTY; at most one LCD frame ahead of the glass while a swap is pending) and show only
  under key pixels (not on DMM / GEN / test screens).
- `FRAME end rows 240 sum <u32 hex> progress <0..100|-> refs <mask hex> lanes <0|1>`: sum = wrapping
  sum of every F payload nibble and every S payload byte (`line_sum`); progress = the progress-bar
  percent (0x7D; not in the picture), `-` = no bar; refs = the shown REF slot mask; lanes = 1 when
  the S lines are the whole last uploaded frame (`shown_valid` and `shown_lane2_valid`), 0 while a
  run fills them (the S lines are then partial: take `FRAME?` again).
- `FRAME abort <row>`: the host took no bytes (500 ms, 3 s summed); row = the F row being sent.

Other lines in the stream (replies queued before the dump) are not part of it; the host
`Collector` (crate `dump-collect`) skips them.

`SCREENSHOT` lines (`shot_stream`, same framing, no flash write):

- `P <y:3> <pairs>`: screen row y (000..239), x ascending: pairs `cccc` + `rr` without separators =
  RGB565 colour (4 digits) + run length 01..ff (2 digits; a longer run is split); the runs add up
  to 320.
- `SHOT end rows 240 sum <u32 hex>`: sum = wrapping sum of every P payload digit value.
- `SHOT abort <row> host|ready`: row = the P row being sent; host = the host took no bytes (500 ms,
  3 s summed, as `FRAME?`), ready = 0x64 stayed 0 (`READY_TIMEOUT_US`).

Composite model (`compose`; rules from fpga/scope/compose.py, graticule stage and layers stage):
overlay code not the key shows its palette colour; the key shows, in order, XY dot, CH1 span
(palette 2, 0xC2), CH2 span (palette 3, 0xC3; the FFT view is drawn in CH2), REF, graticule,
black. Graticule: frame cols 10 / 311 x rows 19..220 and rows 19 / 220 x cols 10..311 (0x4A69),
2-pixel frame ticks inside at 5-pixel pitch (cols 15..305, rows 24..214); grid lines every 25 (cols
35..285, rows 44..194), drawn as dots in palette 13 (0xCD) where a grid line meets a tick; centre
axes 3 px wide (cols 159..161 / rows 118..120) with tick dots in palette 13. Priority: frame (and
frame ticks) over axis tick / dot. REF: the record words of the slots (`crate::refwave`; the upload
converts them to the layer's signed words), one colour for all slots (palette 12 = 0xB9F7), every
column 0..299 (an empty word never hits), hit rule `scope_core::refwave::word_hit`.

Trace compare (`trace_compare`): plot column c = screen column 11 + c (c < 300); a span row y =
screen row 119 - y (y = -100 ..= 100 gives rows 19 ..= 219); the span covers bottom ..= top. Only
pixels where the overlay is the key are judged (the caller feeds exactly those). Expected = the
channel whose colour the composed picture shows there, else "no trace colour". A mismatch is `near`
when its row is within 1 of an edge (top / bottom) of a drawn span of either channel in that
column (the interpolated tolerance), else `far`. Optional `seen` (`with_seen`): the observed extent
per plot column and trace colour (top = highest, bottom = lowest row shown in that colour; EMPTY =
none). A CH2 row under the CH1 span shows CH1 there, so the CH2 extent is the visible part only.

Span port model (`span_port`, rules from fpga/scope/compose.py `_layer_writers`, the power-up
content in `elaborate`, the frame-start swap in `_scan`):

- span_ptr (0x68) latches {lane [11:9], column [8:0]}: lanes 0..2 = live traces, 3..6 = REF slots;
  a column > 299, the absent lane 7 or any of the bits [15:12] is a stream overrun (event [4], row
  0x68 of regmap_v3). The low 12 bits are still latched, so the words that follow land at that lane
  and column (lane 7: they are dropped, and lane 7 wraps to lane 0 after column 299, as `next_lane`
  computes it).
- each span_data (0x69) word goes to that lane at the column (a live lane: its back buffer, the one
  the LCD does not show), then column + 1 (9 bit), column 299 -> column 0 of the next lane
  (0 -> 1 -> 2 -> 0, 3 -> 4 -> 5 -> 6 -> 3).
- cmd_span_swap (0x6A) requests the swap (`filled` toggles) only while none is pending; pending =
  `filled` differs from `front` (status [6]) until `frame()` (an LCD frame start) takes it.
- both buffers of all live lanes and every REF slot start EMPTY (0x807F).

## The take run

`TakeRunner` analyses a record itself (the take plan): the held record (STOP / finished Single) or,
in the take loop (`app::take_loop`, run by the firmware pass for it, on by default), the newest
finished one. One step per main-loop pass, like `screen_wait::ScreenWait`: the display window as
written (a screen take reads the render's window), the shown lanes popped straight into `spans`
(no sample buffer), release.

- Console `SHADOW` starts one run; `SHADOW?` reads the composite back (`capture_compare` and
  `glass::trace_compare`) and replies the counts.
- Measure (the only measurement path: interface v3 has no FPGA measure engine): read 0 feeds
  Levels (the levels lane from its FFT read 0 pops: shared FFT pops); Timing runs from the read-0
  codes kept in the arena (`Step::Replay`, one-read measure: the arena free, no FFT;
  `scope_core::take::Plan::ram_lanes`), from the 8K FFT input codes in the arena before compute
  step 0 (the levels lane, `Plan::fft_codes_lane`) or a FIFO read 1. Each finished run publishes
  them (`latest_meas`, input of `scope_core::measure::Update`); `SHADOWM? <ch>` replies the raw
  numbers.
- FFT (`SHADOW FFT ..`, the only FFT path: no FPGA FFT block in v3): the FFT take's pops go into
  the 16 KB arena (`fft_mcu::Run::load`, 64-pop staging), each Compute step is one `fft_mcu` step;
  `SHADOWF? [p]` replies the spectrum (peak + 300 columns), judged host-side. The arena is the
  shared 16 KB RAM arena; its owner is `scope_core::take::arena_owner` (the run, a pending
  deferred FFT, a RAW result or free); while free it is borrowed for the shown REF words
  (`ref_arena`).
- `SHADOW DEPTH` sets the record depth (FFT N <= depth); the run reads the record at the display
  window the firmware wrote (`Window::at`). Results belong to one record: cleared at start, tied to
  the setup and the record generation (`acquire::record_gen`); a preempted run ends Failed; the FFT
  view config is echoed.
- The step machine lives here; the firmware keeps the DMA implementation (`FifoIo`) and the arena
  and `TakeRunBufs` statics.
