# 41 - Host facade

Specifies the host facade: EXMC bus capture, the register decode of interface v3 (docs/46) into per-block settings
records, commands and write streams, the read mux (no 32-bit snapshot: cmd_stats_snap latches in stats), FIFO reads,
status and events.

- **Code:** `fpga/hds307s/facade.py` (decode table: `fpga/hds307s/regmap_v3.py`; bit packing: `iface.pack_words`).
- **Verification:** `fpga/verify/facade/verify.sh` (`tb_v3.py` under the Amaranth simulator + `v3_damage.py` faults
  that must fail + quick synthesis); system level `fpga/verify/v3stim/`.
- **Stock behaviour it is modelled on:** the 7 stock firmware bus accessors (../docs/10 "Bus"), the boot wait, the EXMC
  timing (../docs/10: GD32 mode A, ASET 5, DSET 10 at 120 MHz). Pad order D13/D14, the sleep bits (0xB9), the reload
  trigger and the rows 0x49 / 0x4A / 0xBE are the top's (docs/43).

## 1. Contract
| Item | Rule | Regs | Src |
|---|---|---|---|
| write | `strh` to 0x60000000 + reg << 17: address 8 bit, data 16 bit; one write = one event | all W | stock firmware |
| multi-word write | COMMIT groups: low word first, the high word commits the group in one clock; another group's word in between = commit error event (docs/46 §0) | `regmap_v3.COMMIT` | OWN |
| 32-bit read | no facade snapshot: cmd_stats_snap latches in stats (docs/37); the stats rows (the only 2-word read groups) read the block's snapshot, so the two words read in any order belong together | v3 0xEF, 0xF0-0xFF | OWN (A6) |
| boot | the firmware waits for 0x49 to read 1 (both PLLs locked) before it writes a setting; the row is answered in the pad layer, not by the facade (docs/43) | R 0x49 | stock firmware (wait), OWN (row) |
| bus timing | stock write (mode 1, DSET 10): NWE low 83 ns, data valid from NE low (41.7 ns before NWE); read: address + NOE together, data sampled 125 ns later (the timing the fw uses everywhere: boot init, SNCTL0 0x1091 / SNTCFG0 0x00010914, mode 1; the faster write shape of §2 is not adopted, console `DSET` only measures it) | - | DS (GD32 EXMC, ../docs/10) |
| commands | one 1-clock event per write of an S row (`regmap_v3.COMMANDS` = the fields of `iface.Commands`, e.g. 0xEF -> `cmd.stats_snap`, 0x6A -> `cmd.span_swap`); no stream word | `cmd` | OWN |
| write streams | the T / P rows (overlay, span, REF, generator data and their pointers) and the W event gen_jump: one `wstream` word per write at the row's own v3 address, no facade register (`regmap_v3.WSTREAM`) | - | OWN |
| APPLY | APPLY rows wait in a pending copy until an apply event (docs/46 §0) | `regmap_v3.APPLY` | OWN |
| FIFO reads | sample FIFOs, screenshot: the source's prefetched element, `pop` at the read end; read k = element k | R | OWN (docs/31 §7) |
| address map | readable words = the R / Q / E rows of `regmap_v3` (block fields `STATUS_FIELDS`, FIFO ports, the facade's own words); every other address and every write-only register reads 0x0000 (docs/46 §0) | - | OWN (stock: unused addresses read 0xFFFF, the stock idle word) |
| status / events | 0x0E status, 0x0F events (write 1 clears) per docs/46 §3; block-driven inputs: recorder done_any / record_done (full image), compose span_pending / span_swap / stream_overrun (top.py) | 0x0E, 0x0F | OWN |
| image | 0x04 map_rev, 0x05 caps, 0x06 build from the `Facade(caps, build)` arguments (`regmap_v3.image_caps`, env `HDS_BUILD`) | 0x04-0x06 | OWN |
| power-up | settings registers 0 (HYPOTHESIS: stock power-up values are not observable before the boot writes) | - | RTL-IF |

## 2. New inside
- Strobes `~ncs & ~nwe`, `~ncs & ~noe` 2-FF synchronised into `core` (+1 edge register). Write: address/data taken
  `WR_SAMPLE` = 2 clocks after the synchronised start = 32-40 ns after NWE falls; `wr` is the sample registered once
  more (one clock after the sample, EXMC-FACADE review B1); there is no strobe-end event, so a write does not depend
  on the NWE width. Register, `cmd`, `wstream` and the commit stage update one clock after `wr`; a direct settings
  register uses a copy of `wr` / address / data one clock later still (`wr_local`, kept per owner window).
- Faster write timing (not adopted: MCU-STRUCT D5, unit full-sweep DSET 10 26755 us vs DSET 6 26736 us = 0.07 %; the fw keeps stock; console `DSET 6..10` measures; extended mode A, WASET 5 / WDSET 6 HCLK, `mcu/fw/src/fpga_bus.rs` `set_write_dset`):
  address + data + NE0 low 41.667 ns before NWE falls, NWE low 41.667 ns (HYPOTHESIS: WDSET - 1 HCLK; the chip
  testbench's write shape, not measured on the pads), so the sample (32-40 ns after NWE low) lies inside the strobe.
  Stock timing (mode 1, DSET 10) is the other shape the tb sweeps. `facade/verify.sh` passes both shapes at every
  strobe phase 0..7 ns for each write path (direct, COMMIT, APPLY, S, T / P).
- One register per W row a settings field reads, at the row's own address, its stored width (`r_<name>`, the bits
  above dropped); a COMMIT low word is staged until its high word, an APPLY row waits in its pending copy. Each block's
  `settings` = its native record (`regmap_v3.NATIVE`, `iface.settings_layout`): each field = the registers of its rows,
  low word first.
- Read: address taken at the synchronised NOE start (16-24 ns after NOE; a readable row = itself, any other
  address -> 0x00). Two registered mux levels: level 1 = per address group (`raddr[7:4]`) the AND-OR of its 16 words
  by the one-hot low address, registered at `read_at` (24-32 ns after NOE); level 2 = the one-hot group select
  AND-OR of the group words, registered at `pick_at` = `rd_word` = `d_out` (valid 32-40 ns after NOE), frozen until
  the next read. The mux has no default term: an address without a readable row reads 0x0000 (it is cleaned to 0x00,
  group 0 always exists). No facade snapshot: cmd_stats_snap latches in stats.
- FIFO read (valid_q rule): per FIFO, `valid_q` is loaded with the FIFO port's `valid` on the same edge that loads
  the read address (the edge after which `read_at` moves that element's registered `data` into level 1), so it is the
  `valid` of the element whose data this read returns. At the read end (NOE rise) `pop` = at-FIFO & `valid_q` and the
  `fifo_underrun` event (events bit 3) = at-FIFO & ~`valid_q`; the live `valid` is not looked at. An element that
  arrives after the data was taken stays in the FIFO and the read counts as an underrun (no unread pop).
- `d_oe` = `~ncs & ~noe` (combinational, pad side).
- The register table is checked at elaboration (`regmap_v3.check()`: every written row has exactly one path - W ->
  a settings field, S -> a command, T / P -> the write stream; every R row one source - a block status field or the
  facade's / pad layer's own word).

## 3. Not kept
- Stock D13/D14 swap: pad order only (top); the facade is in MCU bit order.

## 4. Verification: `fpga/verify/facade/verify.sh`
`tb_v3.py` drives `Facade()` under `amaranth.sim`: every row of the table (settings fields, commands, streams,
COMMIT and APPLY behaviour, status / events, unmapped = 0), then the same testbench against copies of the source with
injected faults (`v3_damage.py`), each of which must fail; quick synthesis of the emitted facade. Every S row
(`regmap_v3.COMMANDS`) gives exactly one clock of its command, no other command and no stream word; every
`regmap_v3.WSTREAM` row one stream word at its own address; each of 0xF0-0xFF reads its stats record field in the docs/46 packing (hi row = bits 31:16, the
extremes sign-extended); events_hi, then a record change, then events_lo reads the new low word (no facade pair
snapshot). Damage "stats_snap strobe dead" must fail. Settings registers stay flip-flops (whole-design FF sum ~9.5k of 19.6k); the read mux is two registered levels
(§2; the 61:1 mux in one clock took 10.57 ns, each extra level costs one clock of the 125 ns read budget).
Timing (EXMC-FACADE D3-D5, D6-D8): `tb_v3.py` also drives the bus on a ns time base (write shapes dset6 and stock,
read shapes mode A and mode 1, strobe phase 0..7 ns), a FIFO model that pops on `pop & valid` with a live source
(8-word bursts at 192 ns spacing read elements 0..7; the F1 window sweep pushes an element 0..40 ns after the read
starts: it is either returned and popped or kept and counted as an underrun, never lost), and the damages `WR_SAMPLE
= 5`, pop at `rd_start`, valid_q reverted, `wr` in the sample clock, each of which must fail.

## 5. Elaboration checks
| Item | Rule | Regs | Src |
|---|---|---|---|
| full map | every v3 row has exactly one path / source, checked at elaboration (`regmap_v3.check()`); a row without one fails the emit | all `regmap_v3.V3` rows | OWN (docs/31 §9) |
| top record | `top_settings` = the settings of `clocks.py`: capture phase cap_phase 0xE0; its command: cmd_cap_phase 0xE1 | 0xE0, 0xE1 | OWN (docs/31 §9) |
The ADC clock phase is moved by the PLL phase step to cap_phase at cmd_cap_phase (HYPOTHESIS: phase step, not a serial
setting) in the top (docs/43).
