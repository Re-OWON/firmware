# The record structs of the blocks by block name, and how the facade packs a status record into
# 16-bit read words. The structs are in the block modules (<Block>Settings, <Block>Status); the
# register table (regmap_v3) takes widths and order from them, and a block imports nothing from
# here. Users: facade.py (ports, read words), emit.py (Packed), fpga/scope/verify/native/mk_fields_vh.py.
from amaranth.hdl import C, Cat, Value

from . import regmap_v3 as rm
from .compose import ComposeSettings, ComposeStatus
from .fectl import FectlSettings
from .frontend import FrontendSettings
from .gen import GenSettings
from .iface import TopSettings
from .link import LinkStatus
from .readout import ReadoutSettings, ReadoutStatus
from .record_capture import RecorderSettings, RecorderStatus
from .stats import StatsStatus
from .trigger import TriggerSettings, TriggerStatus
from .xy import XySettings

# block name (regmap_v3 Sink.block) -> its settings / status struct
SETTINGS = {"compose": ComposeSettings, "fectl": FectlSettings, "frontend": FrontendSettings, "gen": GenSettings,
            "readout": ReadoutSettings, "recorder": RecorderSettings, "top": TopSettings, "trigger": TriggerSettings,
            "xy": XySettings}
STATUS = {"compose": ComposeStatus, "link": LinkStatus, "readout": ReadoutStatus, "recorder": RecorderStatus, "stats": StatsStatus,
          "trigger": TriggerStatus}

def status_fields(block):
    """(field, rows, lsb, width, signed) of a block's table status fields in read order (first
    row, lsb)"""
    return sorted(((f, rows, lsb, w, sg) for f, (blk, rows, lsb, w, sg) in rm.STATUS_FIELDS.items() if blk == block),
                  key=lambda t: (min(t[1]), t[2]))


def event_fields(block):
    """1-bit event fields of a block's status record: its events of regmap_v3.EVENT_BLOCKS
    (one-clock pulses, e.g. recorder record_done); on no read row, pack_words skips them"""
    return tuple(event for event, b in rm.EVENT_BLOCKS.items() if b == block)


def read_groups(block):
    """read rows of a block's status fields, grouped by the rows a value spans, in read order:
    [(rows low word first, words)]"""
    groups = []
    for f, rows, lsb, w, sg in status_fields(block):
        if rows not in [g for g, n in groups]:
            groups.append((rows, len(rows)))
    return groups


def pack_words(block, status):
    """16-bit read words of a block's status record in MCU bit order: {v3 addr: Value}. Each group =
    its values at their lsb, the topmost value sign- / zero-extended to the group width, split into
    the rows low word first"""
    words = {}
    for rows, n in read_groups(block):
        vals = sorted((lsb, f, sg) for f, r, lsb, w, sg in status_fields(block) if r == rows)
        parts, pos = [], 0
        for lsb, f, sg in vals:
            if lsb > pos:
                parts.append(C(0, lsb - pos))
            v = getattr(status, f)
            parts.append(v)
            pos = lsb + len(Value.cast(v))
        top = getattr(status, vals[-1][1])
        fill = 16 * n - pos
        if fill:
            parts.append(Value.cast(top)[-1].replicate(fill) if vals[-1][2] else C(0, fill))
        group = Cat(*parts)
        for k, a in enumerate(rows):
            words[a] = group[16 * k:16 * k + 16]
    return words
