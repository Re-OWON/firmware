# 41 - Host facade

Specifies the host facade: EXMC bus capture, the register decode of interface v3 (docs/46) into per-block settings
records, commands and write streams, the read mux (no 32-bit snapshot: cmd_stats_snap latches in stats), FIFO reads,
status and events.

- **Code:** `fpga/scope/facade.py` (decode table: `fpga/scope/regmap_v3.py`; bit packing: `regrecords.pack_words`).
- **Verification:** `fpga/scope/verify/facade/verify.sh` (`tb_v3.py` under the Amaranth simulator + the faults of `damages.tsv`
  that must fail + quick synthesis); system level `fpga/scope/verify/v3stim/`.
- **Behaviour it is modelled on:** the bus accessors of the original firmware, its boot wait and its EXMC timing (address
  setup 5, data phase 10 HCLK at 120 MHz). Pad order of the data lines D13 / D14, the converter clock pads, the reload trigger
  and the rows `fpga_ready`, `pll_lock_lost` (pad-layer rows) belong to the top (docs/43).
- Clock domain: `core` (one domain, the whole bus window). Rows: all of docs/46; names below.

## 1. Contract
| Item | Rule | Rows |
|---|---|---|
| write | `strh` to the EXMC base + row << 17: address 8 bit, data 16 bit; one write = one event | all W / S / T / P / E rows |
| multi-word write | low word first. A block takes all words together at its apply command or at the record start (APPLY rows), so the MCU writes the whole value before that. Only the trigger times and holdoff (`trig_time_*`, `trig_holdoff_*`) are used all the time: their low word waits, the write of the high word changes both in one clock (`regmap_v3.STAGED`) | `trig_time_lo`, `trig_holdoff_lo` |
| 32-bit read | no facade snapshot: `cmd_stats_snap` latches in stats (docs/37); the stats rows (the only 2-word read groups) read the block's snapshot, so the two words read in any order belong together | `cmd_stats_snap`, `events_*`, `ticks_*` |
| boot | the firmware waits for `fpga_ready` to read 1 (both PLLs locked, core reset released) before it writes a setting; the row is answered in the pad layer, not by the facade (docs/43) | `fpga_ready` |
| bus timing | §2 "Bus timing": every number of the MCU side and the limits of the facade | - |
| commands | one 1-clock event per write of an S row (`regmap_v3.COMMANDS` = the fields of `iface.Commands`, e.g. `cmd_stats_snap` -> `cmd.stats_snap`, `cmd_span_swap` -> `cmd.span_swap`); no stream word | `cmd` |
| write streams | the T / P rows (overlay, span, REF, generator data and their pointers) and the W event `gen_jump`: one `wstream` word per write at the row's own address, no facade register (`regmap_v3.WSTREAM`) | - |
| APPLY | APPLY rows wait in a pending copy until an apply event (docs/46 §0) | `regmap_v3.APPLY` |
| trigger restart | a write to a W row of the trigger window gives the trigger one pulse, high in the first clock of the new value (docs/33 section 2): `thresholds_written` for `trig_hi_ch1/2` and `trig_lo_ch1/2`, `trigger_restart` for every other row; a write to a staged low word (`trig_time_lo`, `trig_holdoff_lo`) also pulses, although its value reaches the trigger with the write of the high word, which pulses again; no other write does (`cmd_force` and every row outside the trigger window give none) | trigger rows |
| front-end change | a write that gives a row of `FRONT_END_ROWS` (`fe_ch1/2`, `offset_ch1/2`, `gain_a/b`, `adc_ofs_a/b`) another value gives the trigger one pulse `front_end_changed`, high in the second clock of the new value (docs/33 section 2, Running mean); an equal value gives none | `front_end_changed` |
| FIFO reads | sample FIFOs, screenshot: the source's prefetched element, `pop` at the read end; read k = element k | `record_fifo`, `shot_fifo` (docs/31 §7) |
| address map | readable words = the R / Q / E rows of `regmap_v3` (block fields `STATUS_FIELDS`, FIFO ports, the facade's own words); every other address and every write-only register reads 0x0000 (docs/46 §0) | - |
| status / events | `status` and `events` (write 1 clears) per docs/46 §3; block-driven inputs: recorder `done_any` / `record_done` (full image), compose `span_pending` / `span_swap` / `stream_overrun` (top.py) | `status`, `events` |
| image | `map_rev`, `image_kind`, `build` from the `Facade(kind, build)` arguments (`regmap_v3.IMAGE_KINDS`, env `HDS_BUILD`) | `map_rev`, `image_kind`, `build` |
| reset | the strobes, write / read filters, valid bits, commands and events have the core reset. A settings register has none (it holds its value until its first write) except the rows in `RESET_SETTINGS` (`run`, `stop_req`, `gen_on`, `dmm_aux`, `buzzer`, `backlight`, `sleep`, `xy_on`): a wrong 1 in one of them would start something before the first write, or the facade compares the next write with it. Which register is held or read under a valid bit only: `noreset.py` (rule: docs/43) | - |
| power-up | settings registers 0 (no value of the original design is observable before the boot writes) | - |

## 2. New inside
- Strobe filter: `~ncs & ~nwe` and `~ncs & ~noe` each pass a 2-FF synchroniser in `core`; the strobe state (`we_active`,
  `rd_active`) changes only after two equal samples in a row. One stray sample inside or between two strobes gives no
  second start and no second end; next to an edge it moves that edge by at most 2 clocks. So one access is one read or
  one write.
- Write: address / data taken 1 clock after the filtered start; `wr` rises on the same edge; there is no
  strobe-end event, so a write does not depend on the NWE width beyond the limits below. Everything a write
  changes (settings, `cmd`, `wstream`, waiting rows, event clear) changes on the one edge at the end of the `wr` clock.
- Record start: a write to `cmd_arm`, `run` 0 -> 1 or `stop_req` 1 -> 0 puts the waiting APPLY rows, the new `run` / `stop_req`
  value and `cmd.record_start` in the same clock T. The recorder registers `record_start` (`restart_q`, T + 1). After
  `run` 0 -> 1 it may therefore start a record in T; `restart_q` abandons it in T + 1 and the record that counts starts in
  T + 2, the same as after an ARM write to an idle recorder. After a stop release it sees `stop_req` 0 in T + 1 and
  starts in T + 2.

### Bus timing
MCU side: GD32F30x user manual Rev 2.9, figures 21-6 to 21-9, tables 21-6 and 21-7, at HCLK 120 MHz (8.33 ns); register values
`mcu/fw/src/fpga_bus.rs`. Extended mode A (SNCTL0 0x5091).

| Access | Registers | Address before the strobe | Strobe low | After the strobe |
|---|---|---|---|---|
| read | SNTCFG0 0x00010B12 | 3 HCLK = 25 ns | NOE 14 HCLK = 117 ns; data taken after 12 HCLK = 100 ns | NE0 high 2 HCLK, so NOE high >= 5 HCLK = 41.7 ns |
| write | SNWTCFG0 0x00000914 | 5 HCLK = 41.7 ns | NWE 9 HCLK = 75 ns, data from about its fall (manual and data sheet give no largest delay) | NE0 low 1 HCLK more, then high 1 HCLK |

A read takes 17 HCLK = 142 ns + 2 HCLK bus latency.

FPGA side, in ns after the strobe falls at its register (a core clock edge comes 0-8 ns after it):

| Item | Time |
|---|---|
| write address / data taken | 32-40 |
| read address sampled | 8-16 and 16-24; the second sample is used, a FIFO pop needs both to name the FIFO |
| read start: `rd_addr`, `valid_q` | 24-32 |
| `rd_word` = `d_out` loaded | 40-48 |
| FIFO `pop` taken by the source, after NOE rises | 24-32 |

| Limit of the facade | Value | Firmware |
|---|---|---|
| read address stable | 7 ns after the NOE fall or earlier | 25 ns before |
| NOE high between two reads | 16 ns (the filter); 24 ns between two reads of one FIFO (the screenshot source shows the next word 3 clocks after `pop`) | 41.7 ns; 25 ns from the address setup alone |
| NWE high between two writes | 16 ns | 58 ns |
| NWE low, with address and data stable | 40 ns; 56 ns with a stray sample next to its fall | 75 ns |
| data at the MCU | 48 ns + pad paths | 100 ns |
| distance of two `wr` events | `iface.WRITE_GAP_MIN` = 10 clocks | 16 HCLK = 133 ns: measured in the bench >= 15 clocks |

- The clock analysis has no pad path. `fpga/common/flow/flow_seed.sh` therefore runs the analysis a second time with
  `--io '^exmc_'`, and `bus_io.awk` judges the slowest pad paths: address path + setup <= 25 ns, read data at the pad <= 75 ns
  after the NOE fall, write data path + setup <= 16 ns at the core clock and <= 20 ns at the registers on NWE.
  An image with `BUS_IO FAIL` fails its seed (`pnr.sh`). Two images built before the filter measured 8.1-9.2 ns and, with the present 48 ns, 61-63 ns.
- Fastest write that was measured (data setup 6 HCLK, not adopted: full sweep 26736 us against 26755 us at the used 10; the firmware console no
  longer has the commands `DSET` and `XW` that set it): NWE low 41.7 ns, NE0
  low 50 ns. `facade/verify.sh` passes it and the firmware's write at every strobe phase 0..7 ns for each write path
  (direct, high word of a trigger time, APPLY, S, T / P). It has no room for a stray sample next to the NWE fall.

### Registers, read mux, FIFO reads
- One register per W row a settings field reads, at the row's own address, its stored width (`r_<name>`, the bits
  above dropped); the low word of a trigger time waits for its high word, an APPLY row waits in its pending copy. Each block's
  `settings` = its native record (`regmap_v3.NATIVE`; the block's `<Block>Settings` struct, which gives width, sign and order): each field = the registers of its rows,
  low word first.
- Read: address taken at the filtered NOE start (a readable row = itself, any other address -> 0x00). Two registered mux
  levels: level 1 = per address group (`rd_addr[7:4]`) the AND-OR of its 16 words by the one-hot low address, registered at
  `read_at` (32-40 ns after NOE); level 2 = the one-hot group select AND-OR of the group words, registered at `pick_at` =
  `rd_word` = `d_out` (40-48 ns after NOE), frozen until the next read. The mux has no default term: an address without a
  readable row reads 0x0000 (it is cleaned to 0x00, group 0 always exists). No facade snapshot: cmd_stats_snap latches in stats.
- FIFO read (valid_q rule): per FIFO, `valid_q` is loaded with the FIFO port's `valid` on the same edge that loads
  the read address (the edge after which `read_at` moves that element's registered `data` into level 1), so it is the
  `valid` of the element whose data this read returns. At the filtered read end (NOE rise) `pop` = at-FIFO & `valid_q` and the
  `fifo_underrun` event (docs/46 §3) = at-FIFO & ~`valid_q`; the live `valid` is not looked at. An element that
  arrives after the data was taken stays in the FIFO and the read counts as an underrun (no unread pop).
- `d_oe` = `~ncs & ~noe` (combinational, pad side).
- The register table is checked at elaboration (`regmap_v3.check()`: every written row has exactly one path - W ->
  a settings field, S -> a command, T / P -> the write stream; every R row one source - a block status field or the
  facade's / pad layer's own word).

## 3. Not implemented
- The data-line swap of the original board (D13 / D14) is pad order only (top); the facade is in MCU bit order.

## 4. Verification: `fpga/scope/verify/facade/verify.sh`
`tb_v3.py` drives `Facade()` under `amaranth.sim`: every row of the table (settings fields, commands, streams,
the behaviour of the rows that wait, status / events, unmapped = 0), then the same testbench against copies of the source with
injected faults (`damages.tsv`), each of which must fail; quick synthesis of the emitted facade. Every S row
(`regmap_v3.COMMANDS`) gives exactly one clock of its command, no other command and no stream word; every
`regmap_v3.WSTREAM` row one stream word at its own address; each stats row reads its record field in the docs/46 packing (hi row = bits 31:16, low word at the lower address, the
extremes sign-extended); events_hi, then a record change, then events_lo reads the new low word (no facade pair
snapshot). Damage "stats_snap strobe dead" must fail. Settings registers are flip-flops; the read mux is two registered levels
(§2; each extra level costs one clock of the 100 ns between the NOE fall and the data).
Timing: `tb_v3.py` also drives the bus on a ns time base (write shapes of data setup 6 HCLK (a console `DSET 6` of the older firmware) and the firmware's own,
read shapes of mode A, strobe phase 0..7 ns), a FIFO model that pops on `pop & valid` with a live source
(8-word bursts at 192 ns spacing read elements 0..7; the F1 window sweep pushes an element 0..40 ns after the read
starts: it is either returned and popped or kept and counted as an underrun, never lost), and the damages address / data
taken 4 clocks after the start, pop at `rd_start`, valid_q reverted, `wr` one clock before its data. The limits of §2 have their own rows (`tb_limits`):
distance of back-to-back writes, reads with NOE high 16 ns, an address 7 ns after NOE, one wrong address sample (no pop), one
stray sample on NOE and one on NWE at every place around the strobe (one read, one write), with the damages: a read or a
write started by one sample, a pop decided by one address sample, each of which must fail.

## 5. Elaboration checks
| Item | Rule | Rows |
|---|---|---|
| full map | every row has exactly one path / source, checked at elaboration (`regmap_v3.check()`); a row without one fails the emit; the structs of the settings and status ports must have the width and sign of the table (`Facade.__init__`) | all `regmap_v3` rows |
| top record | `top_settings` = the settings of `clocks.py`: capture phase `cap_phase`; its command: `cmd_cap_phase` | `cap_phase`, `cmd_cap_phase` |

The ADC clock phase is moved by the PLL phase step to `cap_phase` at `cmd_cap_phase` (HYPOTHESIS: phase step, not a serial
setting) in the top (docs/43).
