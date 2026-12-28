# IO tile terms (PROPERTY(IOL..)) of two seed runs must be equal: the pad electrical keys
# (pins_elec.py) do not depend on the seed. Gate in chip/pnr.sh (light), which gives it
# the decoded.json of each run = the term list the bitgen wrote, not a decode of fpga.bin: that one
# lies in the subdirectory tiles and shows no PULLUP. net_terms_check.py ties the bits to the cells.
# Last line IOL_SAME PASS|FAIL.   iol_same.py A_JSON B_JSON
import json, sys
a, b = (json.load(open(f)) for f in sys.argv[1:3])
def iol(d):
    return {t: sorted(x for x in v["terms"] if x.startswith("PROPERTY(IOL")) for t, v in d.items() if v["type"].startswith("iol_")}
A, B = iol(a), iol(b)
diff = [t for t in sorted(set(A) | set(B)) if A.get(t) != B.get(t)]
print("IOL tiles %d / %d, terms %d / %d, differing tiles %d" % (len(A), len(B), sum(map(len, A.values())), sum(map(len, B.values())), len(diff)))
for t in diff[:8]:
    print(t, "only old:", sorted(set(A.get(t, [])) - set(B.get(t, [])))[:6], "only new:", sorted(set(B.get(t, [])) - set(A.get(t, [])))[:6])
print("IOL_SAME PASS" if not diff else "IOL_SAME FAIL")
