# SPI1 configuration flash map (docs/developer/18-fpga-multiboot.md, flash layout) and the reload slots: the
# one source. mcu/regs/gen_regs.py emits it as regs::SPI1_SIZE, SLOT_A_END, RECORD_BASE, BLOCK,
# PAGE and the slot B constants (regs::RELOAD_KEY_B, regs::RELOAD_SLOT_B); multiboot.py builds the
# reload trigger from RELOAD_SLOTS; no other RTL reads these. Standard library only. The asserts
# below refuse a map that breaks its rules, at every import.
from common.regtypes import IMAGE_ID_V3, RELOAD_KEY, RELOAD_KEY_B

SPI1_SIZE = 0x20_0000           # GD25Q16 (JEDEC ID c84015): 2 MiB = the end of slot B
SLOT_A_END = 0x0C_0000          # end of slot A (exclusive): the power-on image ends below it
# the jump record (its first 16 B) at the start of its own erase block
RECORD_BASE = 0x0D_0000
BLOCK = 0x1_0000                # erase unit (command 0xD8, 64 KiB block)
PAGE = 0x100                    # program unit (command 0x02; a program never crosses a page end)
# reload slots: name -> (0xBE key, EG_LOGIC_MBOOT address). A key selects its slot; the key of the
# selected slot starts the rebootn low pulse, the next 0xBE write (0) ends it, so key, key, 0
# reloads from either slot. DYNAMIC address source: the FPGA loads from SPI1 offset {address,
# 16'h0000} (docs/developer/18-fpga-multiboot.md): slot A = offset 0 (the power-on image), slot B = 0x100000.
RELOAD_SLOTS = {"A": (RELOAD_KEY, 0x00), "B": (RELOAD_KEY_B, 0x10)}


def _pad_order(word):
    """a data word as the pads carry it: bits 13 and 14 are exchanged on the board
    (board_pins.PAD_OF_BIT)"""
    return word & ~0x6000 | (word >> 13 & 1) << 14 | (word >> 14 & 1) << 13


_SLOT_B = RELOAD_SLOTS["B"][1] << 16
assert SLOT_A_END <= RECORD_BASE and RECORD_BASE + BLOCK <= _SLOT_B < SPI1_SIZE, "order: slot A, jump record, slot B"
assert all(x % BLOCK == 0 for x in (SLOT_A_END, RECORD_BASE, SPI1_SIZE)) and BLOCK % PAGE == 0, \
    "each part starts on an erase block, so erasing one never touches another"
_KEYS = [key for key, _ in RELOAD_SLOTS.values()]
assert not {0, 0xFFFF, IMAGE_ID_V3} & set(_KEYS), "a key is no idle bus value and not the image ID"
assert len(set(_KEYS + [_pad_order(key) for key in _KEYS])) == 2 * len(_KEYS), "a key in pad order selects no slot"
assert _pad_order(IMAGE_ID_V3) != IMAGE_ID_V3, "a missing exchange of bits 13 and 14 must show in the image ID"
