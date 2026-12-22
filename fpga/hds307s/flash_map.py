# SPI1 configuration flash map (docs/18 "Flash layout") and the reload slots: the one source. mcu/regs/gen_regs.py emits
# it as regs::SPI1_SIZE, SLOT_A_END, RECORD_BASE, BLOCK, PAGE and the slot B constants (regs::RELOAD_KEY_B,
# regs::RELOAD_SLOT_B); multiboot.py builds the reload trigger from RELOAD_SLOTS; no other RTL reads these.
# Standard library only. regmap_v3.py checks the map (check()).
from hds307s.regtypes import RELOAD_KEY, RELOAD_KEY_B

SPI1_SIZE = 0x20_0000           # GD25Q16 (JEDEC ID c84015): 2 MiB = the end of slot B
SLOT_A_END = 0x0C_0000          # end of slot A (exclusive): the power-on image ends below it
RECORD_BASE = 0x0D_0000         # the jump record (its first 16 B) at the start of its own erase block
BLOCK = 0x1_0000                # erase unit (command 0xD8, 64 KiB block)
PAGE = 0x100                    # program unit (command 0x02; a program never crosses a page end)
# reload slots: name -> (0xBE key, EG_LOGIC_MBOOT address). A key selects its slot; the key of the selected slot starts
# the rebootn low pulse, the next 0xBE write (0) ends it, so key, key, 0 reloads from either slot. DYNAMIC address
# source: the FPGA loads from SPI1 offset {address, 16'h0000} (docs/18 Summary): slot A = offset 0 (the power-on image),
# slot B = 0x100000.
RELOAD_SLOTS = {"A": (RELOAD_KEY, 0x00), "B": (RELOAD_KEY_B, 0x10)}
