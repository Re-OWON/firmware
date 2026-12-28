# The IO tile parameters (terms PROPERTY(IOL..): pad electrical keys, output mux, IO register modes)
# of two place-and-route runs must be equal: they come from the pin list and the netlist, not from
# the seed. Input: two term lists as the bitgen writes them (decoded.json directly in the run
# directory), here of the first and of another seed, or a reference list and a seed. Not the decode
# of fpga.bin (the decoded.json that the decode step writes into tiles/ of the run directory): that
# has no PULLUP term; whether fpga.bin holds the terms is not judged here. Prints the counts and the
# first 8 tiles that differ; last line IOL_SAME PASS|FAIL, the exit code is 0 for both.
#   iol_same.py A_JSON B_JSON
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
