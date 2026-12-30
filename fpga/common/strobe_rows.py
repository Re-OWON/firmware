# The bus rows that are answered at the pads and not by the facade: addresses and values, taken from
# rows_base.py. Used by fpga/scope/pads.py and fpga/restore/chip.py.
from . import rows_base
from .flash_map import RELOAD_SLOTS

# EXMC strobe-path rows (rows_base.py, answered beside the pads, not by the facade): 0xBE
# image ID read + multiboot write (docs/developer/18-fpga-multiboot.md), 0x49 fpga_ready, 0x4A
# pll_lock_lost; values in MCU bit order
_STROBE = {row.name: (row.addr, *row.strobe) for row in rows_base.ROWS if row.strobe}
# interface v3 (docs/developer/46-register-map.md, "Base ABI"): bits 13 and 14 of the image ID
# differ, so a missing pad swap shows in the read; the multiboot key (0xB007 at the pads) goes
# through the same bit 13/14 swap
REG_ID, IMAGE_ID, MBOOT_KEY = _STROBE["image_id"]
# bit 0 = both PLLs locked and the core released
REG_READY, _, _ = _STROBE["fpga_ready"]
# bit 0 = a lock was lost since the release from reset, 1..4 = clock state
REG_LOCK_LOST, _, _ = _STROBE["pll_lock_lost"]
assert set(_STROBE) == {"image_id", "fpga_ready", "pll_lock_lost"} and MBOOT_KEY == RELOAD_SLOTS["A"][0]
# identity rows that the core answers in the oscilloscope and the pads in the restore image
_ADDRESS = {row.name: row.addr for row in rows_base.ROWS}
REG_MAP_REV, REG_BUILD = _ADDRESS["map_rev"], _ADDRESS["build"]
