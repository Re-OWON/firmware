# 18 FPGA multiboot and the SPI1 configuration flash

How the EG4 multiboot works and how the scope's SPI1 configuration flash holds the FPGA images. After an install the flash holds

- slot A (offset 0): the product image. Power-on configures it directly; the firmware reloads it at its start only when an update
  changed it (`mcu/fpgamap/src/start_image.rs`);
- slot B (0x100000..0x200000): the restore image, a small image that shows RESTORE MODE and FPGA IMAGE BROKEN without the MCU
  (docs/43 "Restore image", `fpga/hds307s/restore.py`);
- 0x0D0000: the jump record, which leads the FPGA to slot B when slot A does not load at power-on.

The RAM loader writes all three: slot B, the record, then slot A (docs/17, installer/INSTALL.md). The firmware writes none of them and
never falls back to slot B by itself; console `RELOAD B` (key 0xD00B) loads slot B on request. The firmware side is
`mcu/fpgamap/src/image.rs` (layout, guards, `scope_image`) and `mcu/fw/src/fpga_reload.rs` (reload); the image's own trigger is
`fpga/hds307s/multiboot.py` (the keys: `regmap_v3.RELOAD_SLOTS`; image ID in `pads.py`, docs/46 §1, docs/43 'multiboot').

**On a scope:** our loader has written the restore image and the record, and the app has loaded the restore image (`RELOAD B`).
**Not run on a scope yet:** the FPGA going to slot B by itself through that record, and the Save key behind our bootloader. The unit
results for the record and the Save key below are from an earlier image of ours in the slots, a record from an earlier write and a
patched original bootloader (docs/developer/fpga-failsafe "Evidence").

Tags: **confirmed** (C) = vendor tool output / our decoder / simulation / disassembly; **likely** (L); **guess** (G).
Unit results are marked where they exist.

## Summary

| Question | Answer | Tag |
|---|---|---|
| Does the EG4X20 support multiboot? | Yes: `EG_LOGIC_MBOOT(rebootn, dynamic_addr[7:0])`; a low pulse on `rebootn` reloads the FPGA from flash address `{addr, 16'h0000}` | C (TD manual 7.3.2, TD encoding) |
| Address granularity | high 8 address bits -> **64 KiB** steps; STATIC (fuse) or DYNAMIC (fabric) source | C |
| What happens at power-on? | Always loads from SPI1 offset 0 (multiboot address is not sticky) | C (TD manual) / L (hardware) |
| Where the product image lives | offset 0, must end below 0x0C0000 (our image: its trigger holds the address of the last key, key A = address 0 = offset 0, key B = 0x10 = slot B; the STATIC address of the fuse is not used) | C |
| Fallback if slot A fails to load at power-on | TD's "Dual Boot" jump record at 0x0D0000 redirects the failed load to slot B (DS300 2.9.9; seen on the unit: a power-on with a glitched slot A loaded slot B through the record, docs/developer/fpga-failsafe "Evidence"). The RAM loader writes the record once, by itself, after slot B holds a checked image: it programs the constant `JUMP_RECORD` when the 22 bytes are erased or hold a part of the record, and reads it back. A record that stands there stays; other bytes stay too and are reported as foreign (`installer/ramloader/src/engine/jump_record.rs`). The block is never erased and no host command writes it. Without the record: unknown | C (format, unit) / not run: the record written by our loader |
| What if the target itself cannot be loaded? | **Target with a failed CRC** (preamble, then a frame with a wrong CRC): fallback. From slot A the FPGA goes through the record to slot B; when slot B fails too, it reads offset 0 again (docs/developer/fpga-failsafe "Evidence"). **Erased target** (no preamble): no fallback seen, the FPGA keeps the flash bus busy. Watched for 60 s after a RELOAD of an erased slot B with an erased record: no image, chip select low in about 73 % of the samples, the clock running. The bus shows why: the FPGA reads the same address for 40.8 ms, leaves the bus free for 16.0 ms and tries again, without end. **Way back without a power-off** (done once, on the scope): in one free gap a program in the RAM of the MCU wrote a 14-byte jump to slot A (preamble, `C9 00 00 06`, `03 00 00 00`, CRC-16 `AF8E`) at 0x100008, the start of the erased slot; the next try followed it and loaded slot A. An erased slot A at power-on: not tried | C (unit) |
| Slot policy | **A (offset 0) = the product image, B (0x100000) = the restore image.** An install sends B first (with the unfreeze flag), then A, each checked by CRC; the loader does not write a slot that equals the image. The release builder takes only the one restore image whose checksum is pinned, so an update with the same restore image writes A only. Power-on loads offset 0. With Save held at power-on our bootloader pulses PB14 inside A's read (docs/17 "Save held at power-on"): A's CRC fails and the FPGA loads B through the record. There is no early window: the FPGA is already reading A at the MCU's first instruction. A RELOAD does not follow the record; the factory image cannot reload at runtime | C (unit, with the patched original bootloader) / not run: behind our bootloader |
| Does a RELOAD follow the 0x0D0000 jump record? | No: an MBOOT reload goes to the running image's own address (unit: our STATIC-0 image with a valid golden in B and the record present reloaded offset 0); the record is for a failed load at power-on (DS300 2.9.9) | C (unit) |
| Can the factory (unpatched) image reload? | No: no MBOOT arc and no MCU-reachable config pin; a jump needs a changed offset 0 or FPGA JTAG. Bit-banging PB12-15 does nothing: `persist_bit` is 0 (cfg1 0x69010500) and the four balls are unrouted plain inputs. No EXMC access reaches the configuration block: cfg2 0xD4B04BB0 has bit 0 (`mult_boot_en`) and bit 2 (`usr_gsrn_en`) = 0, and the image has no tile x0y69 or x0y70 | C (bitstream) |
| Original image running, our image at offset 0? | Only a power-on loads it; the loader ends such an install with OFF, and the user presses the power key | C (unit: after an install that ended with a restart the original image still ran) |
| Partial reconfiguration? | No: a full reload; all fabric state and registers are lost | L |
| Blackout (reload time) | ~1 s measured with the stock-era images (976-1021 ms), ~0.2 s (30 MHz) ... ~1.3 s (4.5 MHz) computed | C (unit) / G |
| How the image gets into SPI1 | the RAM loader (`installer/ramloader/README.md`, "Write engine"): CHECK of the whole image, 64 KiB erase, 256 B page program (page 0 with the preamble directly after the erase of block 0), read-back CRC, then the bytes 0x180..0x1FF of the first frame last; the app has no code that writes SPI1 | C |
| Trigger | the image's register 0xBE: MCU writes the key of the slot (**0xD007** = 0xB007 at the FPGA pads, slot A) twice, then 0 -> `rebootn` low for the wait between the second key and the 0 | C (unit) |
| MCU prerequisites | float PB12-15 before triggering; wait for reg 0x49 to leave 1 and return; re-handshake after the reload | C |

## How EG4 multiboot is encoded (all confirmed by TD 5.0.3 builds diffed with our decoder)

Test designs (internal work file, not in this tree) (base, STATIC 0x10, STATIC 0xA5, DYNAMIC, rebootn tied 1/0), built with
the TD command line only:

| Item | Encoding |
|---|---|
| Multiboot enable | header word `cfg2` (command 0xC3) **bit 0** = 1 when an MBOOT instance exists (TD config-register field list names it `mult_boot_en`, L) |
| Config fuses | tile `config_x0y68` (MISCS_MIC_IO_L): `PROPERTY(CFG.MBOOT_AUTO_SEL,ENABLE)` (always set with MBOOT; read as "enable multiboot", not "jump at power-on": the TD manual's multiboot flow uses it and still loads the primary at power-on, L — harmless in stage C either way, 0x100000 is stock), `SELECTOR(CFG,STATIC_ADDR,k)` = address bit k, `PROPERTY(CFG.ADDR_SOURCE_SEL,DYNAMIC)` for dynamic mode. Frame 1 bits 101 (AUTO_SEL), 102 (STATIC_ADDR 4), … (chip db `FUSE_*` rows) |
| `rebootn` | PIB **x0y69.A4** (chip db `config` block port `mboot_rebootn`); `rebootn = 1` is encoded as *no arc* (pin floats high), `0` as `ARCVAL(A4,GND)` |
| `dynamic_addr[7:0]` | PIB **x0y70** pins D7,C7,B7,A7,D6,C6,B6,A6 (bit 0…7); TD ties them to GND in STATIC mode |
| Stock design | uses none of x0y69/x0y70; config tile has only DONE_PERSISTN + INIT_PERSISTN |

### Flash layout

```
0x000000  slot A, the product image (verbatim .bin, bitstreams are position independent; stock size 0x0B5425)
0x0C0000  end of slot A: the image must end below this
0x0D0000  jump record -> 0x100000, 22 bytes: FF x8, CC 55 AA 33, C9 00 00 06, 03 <addr24>, CRC16
0x100000  slot B, the restore image (to 0x200000 = chip end)
```

The record format is TD's `merge_dualboot_bit` output (C); its bytes are `JUMP_RECORD` in `installer/ramloader/src/fpga_image.rs`. The SPI1 image
checker (`check`) lists the bitstreams and any jump record in an SPI1 dump. Whether the record is also used when an **MBOOT** reload
fails is unknown (G).

Way back from a broken slot A: the FPGA runs slot B, the app keeps its console, and the RAM loader, started from there, writes slot A
again. Without a valid app the loader starts from the bootloader's port (docs/17). The loader needs no configured FPGA, but it refuses
the write (`BusBusy`) while the SPI1 bus is not quiet (`installer/ramloader/src/bus_quiet.rs`), and an FPGA that finds no preamble keeps
the bus busy. The MCU cannot end that: it has no PROGRAMN / INIT / DONE pin. What is left then is FPGA JTAG at CO6, if present (JTAG
interrupts a running configuration, DS300 2.9.8), or a flash clip. Two rules keep a unit out of that state:
- the loader programs the preamble of a slot directly after the erase of its block 0 and the bytes 0x180..0x1FF last, so a cut
  write leaves a target with a failed CRC and not an erased one (the short rest: window W2 in docs/17);
- the app does not reload a slot that is erased or not whole ("Switch sequence" below).

Erase and program guards (`installer/ramloader/src/fpga_image.rs` `erase_ok` / `program_ok` / `is_jump_record`): erase = any 64 KiB block but the
jump record's (0x0D0000), program = one page inside slot A [0, 0x0C0000) or slot B [0x100000, 0x200000), or the whole jump record at its
place. For a host the gap between the slots is read only (the loader's area table), and every WRITE has the battery floor. A block that already equals
the new image is not written (flash write cycles); the app's `S1CRC? <addr> <len>` reads the CRC-32 of a range.

## Reload

Trigger logic inside our image (`fpga/hds307s/multiboot.py` `MultibootTrigger`): two flip-flops clocked by the rising
edge of the write strobe NWE, enabled by (address 0xBE) & !NE0. `slot` drives the DYNAMIC address of `EG_LOGIC_MBOOT`,
`rebootn` its pulse input (power-up: slot A, rebootn high). Keys and addresses: `regmap_v3.RELOAD_SLOTS`, shared with the
firmware as regs::RELOAD_KEY / RELOAD_KEY_B / RELOAD_SLOT_B: 0xD007 -> address 0x00 (slot A), 0xD00B -> 0x10 (slot B,
0x100000). A write to 0xBE of
- the key of the other slot, while rebootn is high, selects that slot (rebootn stays high);
- the key of the selected slot takes rebootn low = the reload starts;
- the key of the other slot, while rebootn is low, only takes rebootn high: the slot and so the address stay;
- any other value (the firmware writes 0) takes rebootn high and keeps the slot (a low **pulse**: the release gives the edge).

The firmware writes the key twice, then 0: the first key selects the slot (or fires, when it is already selected), the
second fires, the 0 releases, so the sequence reloads its slot from either state and the address is stable for a whole bus
write before rebootn falls. One key write and a release reload slot A after power-up, but only select slot B. The vendor text
does not say when the configuration controller samples dynamic_addr; measured on the unit, an address written at run
time is the one the reload uses (`RELOAD B` from slot A with different images in the slots brought up the image of
slot B). Images built before key B existed ignore it: `RELOAD B` returns `RELOAD failed no trigger`; an image with a one-write
trigger fires on the first key and ignores the second.

### MCU prerequisites

- The app's SPI1 routines configure PB12-15 as SPI outputs; between operations the bus belongs to the FPGA. An FPGA
  reload while PB12 (CS) is driven high by the MCU would fail and fight the FPGA's CSN -> **float PB12-15 first**.
- After a reload every FPGA register is back to reset values: the app re-runs its FPGA init (it never resets the MCU).
- A dead FPGA must not take USB with it: the app's USB, mass storage and update arming never wait on the FPGA.

### Switch sequence (`mcu/fw/src/fpga_reload.rs`, `fpgamap::image::reload`)

0. read the header of the slot (`Loadable::check`): without the preamble CC 55 AA 33 at 0x20 nothing is written, the
running image goes on and the console answers `RELOAD failed slot B empty` (or A); the same with
`RELOAD failed slot B incomplete` (or A) while the 128 bytes at 0x180 of the slot, which the RAM loader writes last,
read 0xFF; while reg 0x49 is not 1 the flash is not read and the sequence runs unchecked;
1. float PB12-15;
2. write the key to 0xBE twice (`RELOAD_KEY` 0xD007 for A, `RELOAD_KEY_B` for B), wait 1 ms, write 0;
3. reg 0x49 leaves 1 within `LEAVE_MS` (200 ms; else `no trigger`) and is 1 again for `STABLE` (20) consecutive
reads, the whole wait ends within `RETURN_MS` (4 s; else `RELOAD failed`, never a hang);
4. the app reads the image id /
map_rev / build word (`FPGA?`) and shows the mismatch/missing state when they are not its own.

Console: `RELOAD` (= A), `RELOAD A`, `RELOAD B`.

### Reload after a lost PLL lock (`fpgamap/src/lock.rs`, `mcu/fw/src/pass/image.rs` `lock_poll`)

Register 0x4A (docs/46) reads 1 after a PLL of the running image lost its lock and stays 1 until the FPGA is loaded again.
State machines in the image may have taken a bad clock edge, and no register shows which, so the app loads the image again
instead of clearing anything. It reads 0x4A every `POLL_MS` (500 ms), only while the running image is its own.
- First loss since the app started: the switch sequence above with slot A, then every setting is written again. The
  generator output stays off, as after every reload, and the note on the screen says so when it was on.
- The reload waits while a file save reads the record out, and while slot A is being written (its image is incomplete then).
- Lost again after that reload, or the reload did not start: only a note (switch off and on). A cause that a reload does not
  remove would otherwise make the scope reload without end.

### Image rows: `scope_image`

`image.rs` `scope_image` reads reg 0x49 and the image id / map_rev; an image whose (id, map_rev) is not the app's, or no
image (0x49 != 1), gives the "FPGA image mismatch/missing" state: scope functions refused, console + mass storage +
S1* + the start of the RAM loader alive; `FPGA?` names the read and the expected values; X1 fast timing stays gated on the same match.
The restore image is such a mismatch for every gate: it has this image ID, but a `map_rev` with major 0. `FPGA?` calls it `restore` and
gives its build word (`Loaded::restore_build`). It has the reload trigger, so `RELOAD A` works from it. The panel of the app is
not on the screen then, because the restore image has no overlay.

## Facts proven on the unit (stock-era journal, still valid)

- **`persist_bit`** (cfg1 bit 12; TD bitgen `-g persist_bit:1`, "keep the SPI pins as config pins in user mode",
  default 0) is set in every image that reloaded on the unit (the first images without it ignored the trigger; the cause was never isolated, L); the image header
  (cfg1 0x69011500, byte-identical to TD's `-g persist_bit:1` output) carries it and the package script asserts it. The config-SPI pins are unused inputs.
- **Bus bits 13/14 are swapped** between the MCU and the FPGA's `exmc_d13`/`exmc_d14` names (image ID 0xDE01 read as
  0xBE01): the MCU writes **0xD007** for the FPGA-side 0xB007 compare. Every netlist name derived from
  the pads has to take this into account.
- The bootloader does **not** reload the FPGA after flashing; a running image's trigger (or power-on) does. In an original update
  the original app then runs on the old image until the next power-on (original bootloader: SPI1 write 0x0800548C, jump to the
  app without a reset 0x08000D78, wait for reg 0x49 0x080075A8).
- TD-built images scrambled the screen (zeroed ROM MSLICEs); our own
  tool-chain images are the ones that run.
