# 18 FPGA multiboot and the SPI1 configuration flash

How the EG4 multiboot works and how the scope's SPI1 configuration flash holds the FPGA image. Bundle layout: an installed unit carries our FPGA image at SPI1 offset 0 (slot A) and in slot B, plus one
app (the install by the RAM loader writes B first, then A: docs/17, docs/INSTALL.md); power-on configures offset 0 directly, the firmware reloads slot A at its start only when an update changed it (`mcu/fpgamap/src/start_image.rs`) and keeps no jump
record of its own. Slot B (0x100000..0x200000) = our image ni14 (id 53c4 build c1c1) as the failsafe,
reached at runtime by console `RELOAD B` (key 0xD00B); the RAM loader writes it only with the unfreeze flag; the firmware never
falls back to it by itself. The firmware side is `mcu/fpgamap/src/image.rs`
(layout, guards, `scope_image`) and `mcu/fw/src/fpga_reload.rs` (reload); the image's own trigger is
`fpga/hds307s/multiboot.py` (the keys: `regmap_v3.RELOAD_SLOTS`; image ID in `pads.py`, docs/46 §1, docs/43 'multiboot'). The stock-era design (golden image =
stock bitstream + trigger at 0, this firmware's image at 0x100000, jump record, stock-app switch, the own-firmware boot
load, packages and unit journal) is history and not part of this tree.

Tags: **confirmed** (C) = vendor tool output / our decoder / simulation / disassembly; **likely** (L); **guess** (G).
Unit results are marked where they exist.

## Summary

| Question | Answer | Tag |
|---|---|---|
| Does the EG4X20 support multiboot? | Yes: `EG_LOGIC_MBOOT(rebootn, dynamic_addr[7:0])`; a low pulse on `rebootn` reloads the FPGA from flash address `{addr, 16'h0000}` | C (TD manual 7.3.2, TD encoding) |
| Address granularity | high 8 address bits -> **64 KiB** steps; STATIC (fuse) or DYNAMIC (fabric) source | C |
| What happens at power-on? | Always loads from SPI1 offset 0 (multiboot address is not sticky) | C (TD manual) / L (hardware) |
| Where the one image lives | offset 0, must end below 0x0C0000 (our image: its trigger holds the address of the last key, key A = address 0 = offset 0, key B = 0x10 = slot B; the STATIC address of the fuse is not used) | C |
| Fallback if an image fails to load | TD's "Dual Boot" jump record at 0x0D0000 redirects a failed primary load (DS300 2.9.9; proven on this unit: a power-on with a glitched slot A loaded slot B through the record, docs/fpga-failsafe "Evidence"); our code never writes and never erases that block (`program_ok`, `erase_ok`), so the record is there only where an earlier write put it: this development unit carries one (0x0D0000 -> 0x100000, slot B; crc 9b11a660, untouched since the restore of the unit), a unit that never had the stock-era flash has none that we put there (what the vendor's factory flash holds at 0x0D0000: not read). Recovery chain: a configured image (any, even a wrong one) -> the app rewrites SPI1; app dead -> SWD; no image configures -> FPGA JTAG at CO6, if present (JTAG interrupts a running configuration, DS300 2.9.8), else the flash clip, because an unconfigured FPGA can disturb SPI1 (a RELOAD of an erased target left reg 0x49 != 1 and SPI1 reads unreliable) and the MCU cannot reset it; avoided by the B-trial-first order and no RELOAD / power-off inside a slot-A write | C (format) / L (behaviour) |
| Slot policy | **A (offset 0) and B (0x100000) both hold our image after an install**: the RAM loader writes B first (with the unfreeze flag), then A, each checked by CRC. A later update writes A only and leaves an older image of ours in B, the known good one. Power-on loads offset 0. With Save held at power-on our bootloader pulses PB14 inside A's read (docs/17 "Save held at power-on"), A's CRC fails and the FPGA loads B through the record (docs/fpga-failsafe "Evidence"). There is no early window: the FPGA is already reading A at the MCU's first instruction. A RELOAD does not follow the record; the factory image cannot reload at runtime | C (unit) / L (policy) |
| Does a RELOAD follow the 0x0D0000 jump record? | No: an MBOOT reload goes to the running image's own address (unit: our STATIC-0 image with a valid golden in B and the record present reloaded offset 0); the record is documented only for a failed primary load (DS300 2.9.9), untested at power-on | C (unit) |
| Can the factory (unpatched) image reload? | No: no MBOOT arc and no MCU-reachable config pin; a jump needs a changed offset 0 or FPGA JTAG. Bit-banging PB12-15 does nothing: `persist_bit` is 0 (cfg1 0x69010500) and the four balls are unrouted plain inputs. No EXMC access reaches the configuration block: cfg2 0xD4B04BB0 has bit 0 (`mult_boot_en`) and bit 2 (`usr_gsrn_en`) = 0, and the image has no tile x0y69 or x0y70 | C (bitstream) |
| Original image running, our image at offset 0? | Only a power-on loads it; the loader ends such an install with OFF, and the user presses the power key | C (unit: after an install that ended with a restart the original image still ran) |
| Partial reconfiguration? | No: a full reload; all fabric state and registers are lost | L |
| Blackout (reload time) | ~1 s measured with the stock-era images (976-1021 ms), ~0.2 s (30 MHz) ... ~1.3 s (4.5 MHz) computed | C (unit) / G |
| How the image gets into SPI1 | the RAM loader (`ramloader/README.md`, "Write engine"): CHECK of the whole image, 64 KiB erase, 256 B page program (page 0 with the preamble directly after the erase of block 0), read-back CRC, then the bytes 0x180..0x1FF of the first frame last; the app has no code that writes SPI1 | C |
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
0x000000  the one FPGA image (verbatim .bin, bitstreams are position independent; stock size 0x0B5425)
0x0C0000  end of slot A: the image must end below this
0x0D0000  (TD "Dual Boot" jump record location: FF x8, CC 55 AA 33, C9 00 00 06, 03 <addr24>, CRC16; on the unit a record -> 0x100000 is still present, kept on purpose)
0x100000  slot B, the failsafe image, on request only (to 0x200000 = chip end)
```

The record format is TD's `merge_dualboot_bit` output (C); the SPI1 image checker (`check`) lists the
bitstreams and any jump record in an SPI1 dump (this development unit has one). Whether a fallback record is also used when an
**MBOOT** reload fails is unknown (G). Recovery chain: a configured image (any) -> the app rewrites SPI1 over the
console; app dead -> SWD; no image configures -> FPGA JTAG at CO6, if present (JTAG interrupts a running configuration, DS300 2.9.8), else the flash clip: with no configured image the
FPGA may drive the SPI1 bus (a RELOAD of an erased target left reg 0x49 != 1 and SPI1 reads unreliable), and the MCU
has no PROGRAMN/INIT/DONE pin. Avoided by tool order, never by recovery: write B -> `RELOAD B` trial -> write A while the
trial runs; no reset or power-off until the loader has answered `done` for slot A. The loader needs no configured FPGA; it
refuses the write when the SPI1 bus is not quiet (`ramloader/src/bus_quiet.rs`). Power-on always loads offset 0.

Erase and program guards (`ramloader/src/fpga_image.rs` `erase_ok` / `program_ok`): erase = any 64 KiB block but the jump
record's (0x0D0000), program = one page inside slot A [0, 0x0C0000) or slot B [0x100000, 0x200000). The loader's area table lists the gap
between the slots as read only, and every WRITE has the battery floor. A block that already equals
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
1. float PB12-15; 2. write the key to 0xBE twice (`RELOAD_KEY` 0xD007 for A, `RELOAD_KEY_B` for B), wait 1 ms, write 0;
3. reg 0x49 leaves 1 within `LEAVE_MS` (200 ms; else `no trigger`) and is 1 again for `STABLE` (20) consecutive
reads, the whole wait ends within `RETURN_MS` (4 s; else `RELOAD failed`, never a hang); 4. the app reads the image id /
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
S1* + ARM alive; `FPGA?` names the read and the expected values; X1 fast timing stays gated on the same match.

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
