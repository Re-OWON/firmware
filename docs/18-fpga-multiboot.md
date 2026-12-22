# 18 FPGA multiboot and the SPI1 configuration flash

How the EG4 multiboot works and how the scope's SPI1 configuration flash holds the FPGA image. Bundle (RULES H-BUNDLE,
review `process/reviews/2026-12-12-bundle-fable.md`): the unit carries **one FPGA image at SPI1 offset 0** (slot A) plus one
app; power-on configures it directly, the firmware performs no switch at boot and keeps no jump
record of its own. Slot B (0x100000..0x200000) = the frozen golden image (docs/planning/RULES.md H-BUNDLE layout, failsafe id 0001),
reached at runtime by console `RELOAD B` (key 0xD00B); `bundle_flash.py --slot B` needs `--unfreeze-b`; the firmware never
falls back to it by itself. The firmware side is `mcu/fpgamap/src/image.rs`
(layout, guards, `scope_image`) and `mcu/fw/src/fpga_reload.rs` (reload); the image's own trigger is
`fpga/hds307s/multiboot.py` (the keys: `regmap_v3.RELOAD_SLOTS`; image ID in `pads.py`, docs/46 §1, docs/43 'multiboot'). The stock-era design (golden image =
stock bitstream + trigger at 0, this firmware's image at 0x100000, jump record, stock-app switch, the own-firmware boot
load, packages and unit journal) is history:
[history/18-stock-multiboot-images.md](history/18-stock-multiboot-images.md).

Tags: **confirmed** (C) = vendor tool output / our decoder / simulation / disassembly; **likely** (L); **guess** (G).
Unit results are marked where they exist.

## Summary

| Question | Answer | Tag |
|---|---|---|
| Does the EG4X20 support multiboot? | Yes: `EG_LOGIC_MBOOT(rebootn, dynamic_addr[7:0])`; a low pulse on `rebootn` reloads the FPGA from flash address `{addr, 16'h0000}` | C (TD manual 7.3.2, TD encoding) |
| Address granularity | high 8 address bits -> **64 KiB** steps; STATIC (fuse) or DYNAMIC (fabric) source | C |
| What happens at power-on? | Always loads from SPI1 offset 0 (multiboot address is not sticky) | C (TD manual) / L (hardware) |
| Where the one image lives | offset 0, must end below 0x0C0000 (our image: its trigger holds the address of the last key, key A = address 0 = offset 0, key B = 0x10 = slot B; the STATIC address of the fuse is not used) | C |
| Fallback if an image fails to load | TD's "Dual Boot" jump record at 0x0D0000 redirects a failed primary load (DS300 2.9.9; **unproven on this unit**, row SPI-GLITCH D1/D5); the unit carries one (0x0D0000 -> 0x100000, slot B). Recovery chain (review 2026-12-12-bundle-recovery-fable D14): a configured image (any, even a wrong one) -> the app rewrites SPI1; app dead -> SWD; no image configures -> FPGA JTAG at CO6, if present (docs/05; JTAG interrupts a running configuration, DS300 2.9.8), else the flash clip, because an unconfigured FPGA can disturb SPI1 (V2172) and the MCU cannot reset it; avoided by the B-trial-first order (D11) and no RELOAD / power-off inside a slot-A write (D12) | C (format) / L (behaviour) |
| Slot policy (target, user 12-12 01:3x) | **A (offset 0) = the flashed working image, B (0x100000) = frozen known-good**, reached at power-on only through the record after a failed primary load. Planned recovery: a bootloader patch mutes the flash early at power-on while a key is held, so offset 0 reads fail and the record loads B (review 2026-12-12-spi-glitch-fable). Open claims: D1 'a failing primary load at power-on loads B through the record' and D5 'an all-FF read at offset 0 triggers the record' (both unproven until the D6 unit check). Early window (MCU frames a flash command before the FPGA's first CSO_B) = UNKNOWN; the stock bootloader frames SPI1 only after > 1 s and only on update (reports/2026-12-12-spi-glitch-d2d4.md, V2188). Gate D9: slot-A writes stay frozen until an early window (or a contention-free mute) is shown, D6 passes 4/4 with 10/10 key-armed power cycles, D8 (record + B CRC) checks pass; D7 waived by the user. V2183: a RELOAD does not follow the record; V2184: the factory image cannot reload at runtime | L (policy) / G (record path) |
| Does a RELOAD follow the 0x0D0000 jump record? | No: an MBOOT reload goes to the running image's own address (V2183: our STATIC-0 image with a valid golden in B and the record present reloaded offset 0); the record is documented only for a failed primary load (DS300 2.9.9), untested at power-on | C (unit V2183) |
| Can the factory (unpatched) image reload? | No: no MBOOT arc and no MCU-reachable config pin; a jump needs a changed offset 0 or FPGA JTAG (review 2026-12-12-stock-reload-research-fable) | C (docs/18 encoding) / G |
| Partial reconfiguration? | No: a full reload; all fabric state and registers are lost | L |
| Blackout (reload time) | ~1 s measured with the stock-era images (976-1021 ms), ~0.2 s (30 MHz) ... ~1.3 s (4.5 MHz) computed | C (unit) / G |
| How the image gets into SPI1 | our app's console S1E/S1W (64 KiB erase, 256 B page program, CRC verify) driven by `toolchain/flash/bundle_flash.py`; an update package with an FPGA section would chip-erase SPI1, so packages are app-only | C |
| Trigger | the image's register 0xBE: MCU writes the key of the slot (**0xD007** = 0xB007 at the FPGA pads, slot A) twice, then 0 -> `rebootn` low for the wait between the second key and the 0 | C (unit) |
| MCU prerequisites | float PB12-15 before triggering; wait for reg 0x49 to leave 1 and return; re-handshake after the reload | C |

## How EG4 multiboot is encoded (all confirmed by TD 5.0.3 builds diffed with our decoder)

Test designs (internal work file, not in this tree) (base, STATIC 0x10, STATIC 0xA5, DYNAMIC, rebootn tied 1/0), built with
`../tools/sim/td_only.sh`:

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
0x0D0000  (TD "Dual Boot" jump record location: FF x8, CC 55 AA 33, C9 00 00 06, 03 <addr24>, CRC16; on the unit a record -> 0x100000 is still present, kept since V2178, row JUMPREC-0D0000)
0x100000  slot B, on-request A/B target only (to 0x200000 = chip end)
```

The record format is TD's `merge_dualboot_bit` output (C); `toolchain/bitstream/spi1_image.py check` lists the
bitstreams and any jump record in an SPI1 dump (the unit must have none). Whether a fallback record is also used when an
**MBOOT** reload fails is unknown (G). Recovery chain (D14): a configured image (any) -> the app rewrites SPI1 over the
console; app dead -> SWD; no image configures -> FPGA JTAG at CO6, if present (docs/05; JTAG interrupts a running configuration, DS300 2.9.8), else the flash clip: with no configured image the
FPGA may drive the SPI1 bus (V2172: RELOAD of an erased target left reg 0x49 != 1 and SPI1 reads unreliable), and the MCU
has no PROGRAMN/INIT/DONE pin. Avoided by tool order, never by recovery: write B -> `RELOAD B` trial -> write A while the
trial runs (D11); no RELOAD, power key or auto power-off between the first slot-A S1E and its `S1CRC?` (D12); no
S1E/S1W while reg 0x49 != 1 (D1/D3). Power-on always loads offset 0.

Erase and program guards (`image.rs` `erase_ok` / `program_ok`): erase = any 64 KiB block in SPI1, program = one page
inside slot A [0, 0x0C0000) or slot B [0x100000, 0x200000); S1E keeps the battery gate (H-BAT). Identical = crc32 + length
(`S1CRC? <addr> <len>`): `bundle_flash.py` skips the image write when it already matches (flash write cycles).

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
write before rebootn falls. One key write and a release reload slot A after power-up, but only select slot B. When the configuration
controller samples dynamic_addr is a HYPOTHESIS (unit observable: `RELOAD B` with distinct A/B images reads B's build
word 0x06). Images built before key B existed ignore it: `RELOAD B` returns `RELOAD failed no trigger`; an image with a one-write
trigger fires on the first key and ignores the second.

### MCU prerequisites

- The app's SPI1 routines configure PB12-15 as SPI outputs; between operations the bus belongs to the FPGA. An FPGA
  reload while PB12 (CS) is driven high by the MCU would fail and fight the FPGA's CSN -> **float PB12-15 first**.
- After a reload every FPGA register is back to reset values: the app re-runs its FPGA init (it never resets the MCU).
- A dead FPGA must not take USB with it (H-RESCUE): the app's USB, mass storage and update arming never wait on the FPGA.

### Switch sequence (`mcu/fw/src/fpga_reload.rs`, `fpgamap::image::reload`)

1. float PB12-15; 2. write the key to 0xBE twice (`RELOAD_KEY` 0xD007 for A, `RELOAD_KEY_B` for B), wait 1 ms, write 0;
3. reg 0x49 leaves 1 within `LEAVE_MS` (200 ms; else `no trigger`) and is 1 again for `STABLE` (20) consecutive
reads, the whole wait ends within `RETURN_MS` (4 s; else `RELOAD failed`, never a hang); 4. the app reads the image id /
map_rev / build word (`FPGA?`) and shows the mismatch/missing state when they are not its own (D4).
Console: `RELOAD` (= A), `RELOAD A`, `RELOAD B`.

### Image rows: `scope_image`

`image.rs` `scope_image` reads reg 0x49 and the image id / map_rev; an image whose (id, map_rev) is not the app's, or no
image (0x49 != 1), gives the "FPGA image mismatch/missing" state: scope functions refused, console + mass storage +
S1* + ARM alive; `FPGA?` names the read and the expected values; X1 fast timing stays gated on the same match.

## Facts proven on the unit (stock-era journal, still valid)

- **`persist_bit`** (cfg1 bit 12; TD bitgen `-g persist_bit:1`, "keep the SPI pins as config pins in user mode",
  default 0) is set in every image that reloaded on the unit (the first images without it ignored the trigger; the cause was never isolated, L); the image header
  (`toolchain/bitstream/hds307s_header.py` cfg1 0x69011500, byte-identical to TD's `-g persist_bit:1` output) carries it and `toolchain/package/s7pkg.sh` asserts it. The config-SPI pins are unused inputs.
- **Bus bits 13/14 are swapped** between the MCU and the FPGA's `exmc_d13`/`exmc_d14` names (image ID 0xDE01 read as
  0xBE01): the MCU writes **0xD007** for the FPGA-side 0xB007 compare. Consequence for every netlist name derived from
  the pads: ../docs/27 Block 7 "EXMC d13/d14".
- The bootloader does **not** reload the FPGA after flashing; a running image's trigger (or power-on) does.
- TD-built images scrambled the screen (zeroed ROM MSLICEs, ../docs/12 "TD input: ROMs and PLL defaults"); our own
  tool-chain images are the ones that run.
