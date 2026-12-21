# Source damage helper (local or build host; used by fpga/verify/damage.sh srcdmg and the emit_check.sh ledger damage):
# in the copied Python source FILE replace OLD by NEW; OLD must occur exactly once, else exit 1 (a damage that matched
# nothing must not read as "not caught").   python3 -I fpga/verify/srcdmg.py FILE OLD NEW
import sys
p, old, new = sys.argv[1:4]
s = open(p).read()
if s.count(old) != 1:
    sys.exit(f"srcdmg: {s.count(old)} matches of {old!r}")
open(p, "w").write(s.replace(old, new))
