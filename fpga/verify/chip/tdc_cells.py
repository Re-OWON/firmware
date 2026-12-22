#!/usr/bin/env python3
"""Pre-placement gate of the unit-test image (docs/44; build host, light; called by chip/flow_build.sh when
HDS_IMAGE=unit): the TDC test structures survive synthesis as built. On the legalized synth.json of the unit image (HDS_IMAGE=unit): A1 / A3 / A5 = 16 distinct LUT4
cells driving ut_tdc_lut0..7 / ut_tdc_fan0..3 / ut_tdc_dsplut0..3, 64 distinct DFF driving ut_tdc_fanI_loadJ, 6 distinct DFF driving
ut_tdc_cap_{half,lut,carry,fan,bram,dsp,ref} with 6 distinct D nets (half and ref both take the launch net by design: A0 differs
only in its falling-edge clock), ut_tdc_carry top bit from a carry chain of >= 24 legalized carry slices (2 bits each,
walked over fci; e.g. 25 EG_PHY_MSLICE) or >= 48 AL_MAP_ADDER cells (unlegalized, walked over c), 1 block RAM named
ut_tdc_mem, 1 EG_PHY_MULT18 named ut_tdc_dsp (A5), 64 distinct DFF driving ut_ocv_cap_<k> with D = the ref D net (A6:
no merge, no LUT in front of D). Prints the counts; exit 1 = a missing or merged cell -> no pnr.
Usage: tdc_cells.py synth.json"""
import json
import re
import sys


def main():
    d = json.load(open(sys.argv[1]))
    top = next(m for m in d["modules"].values() if int(m.get("attributes", {}).get("top", "0"), 2))
    cells = top["cells"]
    drv = {}
    for cn, c in cells.items():
        for p, bits in c["connections"].items():
            if c.get("port_directions", {}).get(p) == "output":
                for i, b in enumerate(bits):
                    if isinstance(b, int):
                        drv[b] = (cn, p, i)

    def nets(rx):
        r = re.compile(r"(^|\.)" + rx + "$")
        return {n: v["bits"] for n, v in top["netnames"].items() if r.search(n)}

    def drivers(rx, typ, bit=0):
        out = {}
        for n, bits in nets(rx).items():
            b = bits[bit] if bit >= 0 else bits[-1]
            cn = drv.get(b, (None,))[0]
            out[n] = cn if cn is not None and cells[cn]["type"] == typ else None
        return out

    bad = []
    luts = drivers(r"ut_tdc_(lut[0-7]|fan[0-3]|dsplut[0-3])", "LUT4")
    nl = len({c for c in luts.values() if c})
    print("A1/A3/A5 LUT4 stages: %d nets, %d distinct LUT4 drivers (want 16)" % (len(luts), nl))
    if len(luts) != 16 or nl != 16:
        bad.append("lut")
    loads = drivers(r"ut_tdc_fan[0-3]_load\d+", "DFF")
    nd = len({c for c in loads.values() if c})
    print("A3 load FFs: %d nets, %d distinct DFF drivers (want 64)" % (len(loads), nd))
    if len(loads) != 64 or nd != 64:
        bad.append("load")
    captures = drivers(r"ut_tdc_cap_(half|lut|carry|fan|bram|dsp|ref)", "DFF")
    cd = {c for c in captures.values() if c}
    dnets = {tuple(cells[c]["connections"]["D"]) for c in cd}
    dof = {re.search(r"cap_(\w+)$", n).group(1): tuple(cells[c]["connections"]["D"]) for n, c in captures.items() if c}
    print("captures: %d nets, %d distinct DFF drivers, %d distinct D nets (want 7 / 7 / 6, half D = ref D)"
          % (len(captures), len(cd), len(dnets)))
    if not (len(captures) == len(cd) == 7 and len(dnets) == 6 and dof.get("half") == dof.get("ref")):
        bad.append("cap")
    ocv = drivers(r"ut_ocv_cap_\d+", "DFF")                       # A6: own CE each, D = the launch net direct
    od = {c for c in ocv.values() if c}
    odn = {tuple(cells[c]["connections"]["D"]) for c in od}
    print("A6 ocv captures: %d nets, %d distinct DFF drivers, D nets %d, = ref D %s (want 64 / 64 / 1 / True)"
          % (len(ocv), len(od), len(odn), odn == {dof.get("ref")}))
    if not (len(ocv) == len(od) == 64 and odn == {dof.get("ref")}):
        bad.append("ocv")
    cy = nets(r"ut_tdc_carry")
    n, typ = 0, None
    if len(cy) == 1:
        cn = drv.get(list(cy.values())[0][-1], (None,))[0]
        typ = cn and cells[cn]["type"]
        cin = "c" if typ == "AL_MAP_ADDER" else "fci"
        seen = set()
        while cn and cells[cn]["type"] == typ and cn not in seen:
            seen.add(cn)
            n += 1
            b = cells[cn]["connections"].get(cin, ["x"])[0]
            cn = drv.get(b, (None,))[0] if isinstance(b, int) else None
    want = 48 if typ == "AL_MAP_ADDER" else 24
    print("A2 carry: %d net(s), top bit on a %s chain of %d cells (want >= %d)" % (len(cy), typ, n, want))
    if typ not in ("AL_MAP_ADDER", "EG_PHY_MSLICE", "EG_PHY_LSLICE") or n < want:
        bad.append("carry")
    rams = [cn for cn, c in cells.items() if c["type"].startswith("EG_PHY_BRAM") and "ut_tdc_mem" in cn]
    print("A4 block RAM ut_tdc_mem: %d (want 1)" % len(rams))
    if len(rams) != 1:
        bad.append("bram")
    dsps = [cn for cn, c in cells.items() if c["type"] == "EG_PHY_MULT18" and "ut_tdc_dsp" in cn]
    print("A5 MULT18 ut_tdc_dsp: %d (want 1)" % len(dsps))
    if len(dsps) != 1:
        bad.append("dsp")
    print("TDC CELLS %s" % ("OK" if not bad else "FAILED " + " ".join(bad)))
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
