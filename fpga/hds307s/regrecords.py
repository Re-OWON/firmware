# Register helpers between the register table (regmap_v3) and the block records: which struct is the settings / status
# record of a block, how the facade packs a status record into 16-bit read words, and the check that every struct in a
# block's module equals the table. The structs themselves are in the block modules (<Block>Settings, <Block>Status, the
# packed rows <Name>Row; two rows shared by recorder / frontend / fectl in iface.py); a block imports nothing from here.
# Users: facade.py (ports, read words), emit.py (Packed, the check), fpga/verify/native/mk_fields_vh.py.
from amaranth.hdl import C, Cat, Value, Shape
from amaranth.lib import data

from . import regmap_v3 as rm
from .clocks import TopSettings
from .compose import ComposeSettings, ComposeStatus
from .fectl import FectlSettings, DmmAuxRow
from .frontend import FrontendSettings
from .gen import GenSettings, GenModeRow
from .iface import Commands, PeakRow, FeRow
from .pads import SleepRow
from .readout import ReadoutSettings, ReadoutStatus
from .recorder import RecorderSettings, RecorderStatus
from .stats import StatsStatus
from .trigger import TriggerSettings, TriggerStatus, TrigTypeRow
from .trigser import SerCfgRow, SerCfg2Row
from .xy import XySettings

# block name (regmap_v3 Sink.block) -> its settings / status struct
SETTINGS = {"compose": ComposeSettings, "fectl": FectlSettings, "frontend": FrontendSettings, "gen": GenSettings,
            "readout": ReadoutSettings, "recorder": RecorderSettings, "top": TopSettings, "trigger": TriggerSettings,
            "xy": XySettings}
STATUS = {"compose": ComposeStatus, "readout": ReadoutStatus, "recorder": RecorderStatus, "stats": StatsStatus,
          "trigger": TriggerStatus}
# packed W row name (regmap_v3 Row.fields) -> its struct
ROW_STRUCTS = {"sleep": SleepRow, "peak": PeakRow, "trig_type": TrigTypeRow, "ser_cfg": SerCfgRow,
               "ser_cfg2": SerCfg2Row, "fe_ch1": FeRow, "fe_ch2": FeRow, "dmm_aux": DmmAuxRow, "gen_mode": GenModeRow}


def status_fields(block):
    """(field, rows, lsb, width, signed) of a block's table status fields in read order (first row, lsb)"""
    return sorted(((f, rows, lsb, w, sg) for f, (blk, rows, lsb, w, sg) in rm.STATUS_FIELDS.items() if blk == block),
                  key=lambda t: (min(t[1]), t[2]))


def event_fields(block):
    """1-bit event fields of a block's status record: its regmap_v3.EVENT_SOURCES signals (one-clock pulses, e.g.
    recorder record_done); on no read row, pack_words skips them"""
    return tuple(sig for b, sig in rm.EVENT_SOURCES.values() if b == block)


def read_groups(block):
    """read rows of a block's status fields, grouped by the rows a value spans, in read order: [(rows low word first,
    words)]"""
    groups = []
    for f, rows, lsb, w, sg in status_fields(block):
        if rows not in [g for g, n in groups]:
            groups.append((rows, len(rows)))
    return groups


def pack_words(block, status):
    """16-bit read words of a block's status record in MCU bit order: {v3 addr: Value}. Each group = its values
    at their lsb, the topmost value sign-/zero-extended to the group width, split into the rows low word first"""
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


def _members(struct):
    """[(field, width, signed)] of a struct in layout order"""
    out = []
    for name, field in struct.as_shape():
        shape = Shape.cast(field.shape)
        out.append((name, shape.width, shape.signed))
    return out


def _compare(what, struct, table):
    """fail with the field name when the struct differs from the table's [(field, width, signed)] in a name, a width,
    a sign or the order"""
    have = _members(struct)
    for k, (h, t) in enumerate(zip(have, table)):
        if h != t:
            raise AssertionError("%s, field %d: struct %s has %s (%d bit, %s), the register table has %s (%d bit, %s)" % (
                what, k, struct.__name__, h[0], h[1], "signed" if h[2] else "unsigned", t[0], t[1],
                "signed" if t[2] else "unsigned"))
    if len(have) != len(table):
        longer, which = (have, struct.__name__) if len(have) > len(table) else (table, "the register table")
        raise AssertionError("%s: %s has the extra field %s" % (what, which, longer[min(len(have), len(table))][0]))


def check_records():
    """every block record struct equals the register table: name, width, sign, order (= the record layout). Raises
    AssertionError naming the block and the field"""
    assert set(SETTINGS) == set(rm.SETTINGS_SINKS), "settings structs %s != table blocks %s" % (
        sorted(SETTINGS), sorted(rm.SETTINGS_SINKS))
    assert set(STATUS) == set(rm.STATUS_SOURCES), "status structs %s != table blocks %s" % (
        sorted(STATUS), sorted(rm.STATUS_SOURCES))
    for b, struct in SETTINGS.items():
        sg = rm.native_signed(b)
        _compare("%s settings" % b, struct, [(f, sum(w for _, w in sl), f in sg) for f, sl in rm.native_sources(b).items()])
    for b, struct in STATUS.items():
        _compare("%s status" % b, struct, [(f, w, sg) for f, rows, lsb, w, sg in status_fields(b)]
                 + [(f, 1, False) for f in event_fields(b)])
    assert set(ROW_STRUCTS) == {rm.ROW[a].name for a in rm.FIELDS}, "packed row structs != table rows with fields"
    for name, struct in ROW_STRUCTS.items():
        _compare("%s row" % name, struct, [(f, w, False) for f, lsb, w in rm.FIELDS[rm.ADDR[name]]])
    _compare("commands", Commands, [(f, 1, False) for f in rm.COMMAND_FIELDS])
