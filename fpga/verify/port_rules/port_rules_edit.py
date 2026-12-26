"""Writes the ports that the checkers of port_rules.v watch, from a vector file of the record model (`fpga/verify/model/README.md`, "Port values of each clock"), for
tb_port_rules.v; on request with one line changed so that it breaks one rule (see verify.sh).

    python3 -I port_rules_edit.py RULE IN OUT      RULE: none strobes start finish extent ring mode own_xy own_host

A line of OUT = one clock: the clock number, then the signals of COLUMNS in binary, x = undefined. With a RULE other than
`none` it changes one line and prints `RULE clock=<n> column: old -> new ...`. The change breaks the rule of its name once and no
other: strobes = a line with start = 1 also gets drop = 1; start = a line in flight (busy = 1, no strobe) gets start = 1;
finish = a line without ended and without strobe gets finish = 1; extent = the last clock of an ended record (the clock of
finish, after at least one more clock of ended) gets a changed extent; ring, mode = the last line of the file gets another ring
or mode (it is the line after a clock without start); own_xy, own_host = the clock after the grant of a finished record to that
reader, while the other reader asks for nothing, gets a store write to the first address of the granted ring (not ring 0).
"""
import sys

READERS = ("take_xy", "take_host")
COLUMNS = {"writer.start": 1, "writer.drop": 1, "writer.finish": 1, "writer.ring": 4, "writer.mode": 5, "progress.busy": 1,
           "progress.ended": 1, "progress.extent": 50,
           **{f"{reader}.{name}": bits for reader in READERS for name, bits in (("want", 1), ("kind", 2), ("done", 1), ("record", 57))},
           "store_wr.we": 1, "store_wr.addr": 16}
LIVE = 2                         # TakeKind
STROBES = ("writer.start", "writer.drop", "writer.finish")


def binary(text, bits):
    """a value of the vector file, `number` or `number/undefined bits`, both hexadecimal"""
    number, _, undefined = text.partition("/")
    number, undefined = f"{int(number, 16):0{bits}b}", f"{int(undefined or '0', 16):0{bits}b}"
    assert len(number) == len(undefined) == bits, f"{text} has more than {bits} bits"
    return "".join("x" if u == "1" else n for n, u in zip(number, undefined))


def other(digits):
    """another defined value of the same width"""
    assert "/" not in digits, f"{digits} is undefined"
    return digits[:-1] + ("5" if digits[-1] != "5" else "6")


def change(rule, rows):
    """(line number, {column: new value}) of the first line that can break the rule"""
    if rule in ("ring", "mode"):
        assert rows[-2]["writer.start"] != "1", "start in the clock before the last line"
        column = f"writer.{rule}"
        return len(rows) - 1, {column: other(rows[-1][column])}
    for i, r in enumerate(rows):
        strobes = [r[s] for s in STROBES].count("1")
        before, after = rows[i - 1] if i else None, rows[i + 1] if i + 1 < len(rows) else None
        if rule == "strobes" and r["writer.start"] == "1" and strobes == 1:
            return i, {"writer.drop": "1"}
        if rule == "start" and r["progress.busy"] == "1" and strobes == 0:
            return i, {"writer.start": "1"}
        if rule == "finish" and r["progress.ended"] == "0" and strobes == 0:
            return i, {"writer.finish": "1"}
        if not before or not after:
            continue
        if rule == "extent" and [x["progress.ended"] for x in (before, r, after)] == ["1", "1", "0"] and "/" not in r["progress.extent"]:
            return i, {"progress.extent": other(r["progress.extent"])}
        if rule in ("own_xy", "own_host"):
            reader = rule.replace("own", "take")
            idle = [x for x in READERS if x != reader][0]
            if before[f"{reader}.want"] == before[f"{reader}.done"] == "1" and int(before[f"{reader}.kind"], 16) != LIVE \
                    and before[f"{idle}.want"] == "0" and r["store_wr.we"] == "0":
                # RecordDesc: extent 50 bits, n 3, ring 4
                record = int(before[f"{reader}.record"], 16)
                if ring := record >> 53:
                    return i, {"store_wr.we": "1", "store_wr.addr": f"{ring << 16 - (record >> 50 & 7):04x}"}
    sys.exit(f"BAD no line for rule {rule}")


def main():
    rule, source, target = sys.argv[1:]
    assert rule in ("none", "strobes", "start", "finish", "extent", "ring", "mode", "own_xy", "own_host"), f"no rule {rule}"
    with open(source, encoding="ascii") as file:
        names, *lines = (line.split() for line in file)
    rows = [dict(zip(names, line, strict=True)) for line in lines]
    if rule != "none":
        i, new = change(rule, rows)
        print(f"{rule} clock={rows[i]['clock']}", *(f"{column}: {rows[i][column]} -> {value}" for column, value in new.items()))
        rows[i] |= new
    with open(target, "w", encoding="ascii") as file:
        for r in rows:
            print(r["clock"], *(binary(r[column], bits) for column, bits in COLUMNS.items()), file=file)


main()
