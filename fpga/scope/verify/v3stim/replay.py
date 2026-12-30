"""Replays one register write list of the MCU host test (v3stim/v3/<name>.lst) on the co-simulation
model of the whole chip and pickles what the chip gave back: takes, register reads, LCD pins and DAC
samples. The list ops and the pickle fields: fpga/common/verify/README.md "Register-stimulus replay".
Judges nothing about the values (truth.py does). Last line, the conservation count that run.sh
checks: 'replayed n/n writes, popped m/m samples, sampled k/k dac, list sha S'. Exit 0 = the list
ran to its end; a take, poll or word that failed prints a 'BAD ..' line.
Usage: S7TOP_LIB=<lib> python3 fpga/scope/verify/v3stim/replay.py LIST OUT.pkl"""
import argparse
import hashlib
import os
import pickle
import resource
import sys
import time

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "cosim"))
import cosim_new  # noqa: E402

# take path: ready = (register, mask) = STATUS 0x0E bit take_ready 0x10 (docs/developer/46-register-map.md)
ADDR = dict(take=0x58, release=0x59, ready=(0x0E, 0x10), fifo=0x5E, take_len=0x5A, take_start=0x5C, take_ref=0x5D,
            zip_m1=0x51, events=0x0F)
# events 0x0F bit 3: a FIFO read that got no valid word; write 1 clears it (docs/developer/46-register-map.md,
# "status (0x0E), events (0x0F)")
EV_UNDERRUN = 0x08


# interleave, peak: a write waits for the next record start (docs/developer/46-register-map.md, "Bus and write
# rules", APPLY rows)
APPLY_ROWS = (0x22, 0x23)


class Format:
    """record format DUAL / SINGLE / PEAK as the list's writes set it: rows 0x22 [0] interleave and
    0x23 [0] peak, taken over at an APPLY event (any write of 0x10, 0x12 run 0 -> 1, 0x14 stop
    request 1 -> 0)"""

    def __init__(self):
        self.waiting = dict.fromkeys(APPLY_ROWS, 0)
        self.rows = dict(self.waiting)
        self.level = {0x12: 0, 0x14: 0}

    def write(self, reg, value):
        if reg in APPLY_ROWS:
            self.waiting[reg] = value
        old = self.level.get(reg)
        if reg in self.level:
            self.level[reg] = value & 1
        if reg == 0x10 or (reg == 0x12 and old == 0 and value & 1) or (reg == 0x14 and old == 1 and not value & 1):
            self.rows = dict(self.waiting)

    def name(self):
        return "PEAK" if self.rows[0x23] & 1 else "SINGLE" if self.rows[0x22] & 1 else "DUAL"


def split_words(words, fmt):
    """FIFO words -> signed sample codes per channel, oldest first (docs/developer/47-record-contract.md,
    "Window and FIFO": low byte = first item). DUAL, PEAK: [CH1, CH2], one sample of each per word;
    SINGLE: [CH1], two samples per word. With zip on the samples of a channel are maximum, minimum,
    maximum, .. in every format"""
    s8 = [((w & 0xFF) ^ 0x80) - 0x80 for w in words], [((w >> 8) ^ 0x80) - 0x80 for w in words]
    return [[x for pair in zip(*s8) for x in pair]] if fmt == "SINGLE" else list(s8)


# a flat input never triggers and the FPGA auto timeout is 2^26 clocks (0.537 s, trigger.py), so a
# short READY bound fails every take. Stimulus = the cosim ADC ramp (sawtooth (rca >> SH)[7:0], SH
# 11 = ~4.2 ms period), on from power-up; READY bound above the auto timeout.
RAMP = dict(on=1, sh=11, bofs=0, binv=0)
READY_MAX_NS = 1.5e9


def top_sha():
    """sha256[:16] of the top the lib was built from (run.sh SHA: fpga/build/top/top.v, cwd = the
    tree root; V3STIM_TOP names another file), None when the file is not there"""
    path = os.environ.get("V3STIM_TOP", os.path.join("fpga", "build", "top", "top.v"))
    try:
        with open(path, "rb") as fh:
            return hashlib.sha256(fh.read()).hexdigest()[:16]
    except OSError:
        return None


def main():
    ap = argparse.ArgumentParser(description="replay one MCU register write list on the s7top cosim lib (S7TOP_LIB selects it)")
    ap.add_argument("list", help="register write list (<name>.lst)")
    ap.add_argument("out", help="result pickle (OUT.pkl)")
    a = ap.parse_args()
    lst, out = a.list, a.out
    amap = ADDR
    text = open(lst).read()
    sha = hashlib.sha256(text.encode()).hexdigest()[:16]
    ops = [ln.split() for ln in text.splitlines() if ln.strip() and not ln.startswith("#")]
    want_w = sum(o[0] == "W" for o in ops)
    want_p = sum(int(o[1]) for o in ops if o[0] in ("T", "P")) + sum(int(o[2]) for o in ops if o[0] == "N")
    want_s = sum(int(o[1]) for o in ops if o[0] == "S")
    # list directives '# ramp sh N' / '# ramp bofs N' (tests.rs single_fast / record_single,
    # truth.py TRIG row): faster ramp for fast time bases
    stim = dict(RAMP)
    for ln in text.splitlines():
        # '# ramp sh N' / '# ramp bofs N' (ADC b = ramp + N)
        if ln.startswith("# ramp "):
            stim[ln.split()[2]] = int(ln.split()[3])
    f = cosim_new.RawFpga("s7top", lib=os.environ.get("S7TOP_LIB"))
    f.ramp(**stim)
    wrote = popped = sampled = 0
    # row 0x51 (power-up 0) and the record format: kept with each take
    zip_m1, fmt = 0, Format()
    takes, reads, samples, lcd, polls, pops = [], [], [], [], [], []
    t_wr = f.now()                                 # end of the last write (R reads: ns since it)
    for o in ops:
        if o[0] == "W":
            f.write(int(o[1], 16), int(o[2], 16))
            wrote += 1
            t_wr = f.now()
            fmt.write(int(o[1], 16), int(o[2], 16))
            if int(o[1], 16) == amap["zip_m1"]:
                zip_m1 = int(o[2], 16)
        elif o[0] == "R":
            v = f.read(int(o[1], 16))
            reads.append(dict(reg=int(o[1], 16), value=v, after_write_ns=f.now() - t_wr, after_takes=len(takes)))
            print("read 0x%s = 0x%04x, %.0f ns after the last write" % (o[1], v, reads[-1]["after_write_ns"]), flush=True)
        elif o[0] == "A":
            if o[1] not in ("loop", "ramp"):
                raise SystemExit("BAD A %s: want 'A loop' or 'A ramp'" % o[1])
            f.adc_source(o[1] == "loop")
            print("ADC source %s after %d writes" % (o[1], wrote), flush=True)
        elif o[0] == "D":
            f.advance(float(o[1]) * 1e3)
        elif o[0] == "L":
            n = int(o[1])
            if n > 200000:
                raise SystemExit("BAD L %d: the capture buffer holds 200000 pixel clocks" % n)
            f.lcd_start(200000)
            # pixel clock period, cosim_top.v clk_lcd #77.042 toggle
            f.advance((n + 1) * 154.084)
            words = f.lcd_stop()
            lcd.append(dict(clocks=n, words=words, after_writes=wrote))
            print("captured %d LCD pixel clocks (%d requested)" % (len(words), n), flush=True)
            if len(words) < n:
                print("BAD L: %d of %d pixel clocks captured" % (len(words), n), flush=True)
        elif o[0] == "Q":
            v = f.poll(int(o[1], 16), int(o[2], 16), gap_ns=1000, max_ns=float(o[3]) * 1e3)
            polls.append(dict(reg=int(o[1], 16), mask=int(o[2], 16), value=v, after_writes=wrote))
            if v is None:
                print("BAD Q %s: (value & 0x%s) != 0 not seen within %s us" % (o[1], o[2], o[3]), flush=True)
        elif o[0] == "N":
            n = int(o[2])
            words = f.read_n(int(o[1], 16), n)
            popped += len(words)
            pops.append(dict(reg=int(o[1], 16), words=words, after_writes=wrote))
        elif o[0] == "S":
            n, gap = int(o[1]), float(o[2])
            if f.probe1() is None:
                raise SystemExit("BAD S: the cosim lib has no cs_probe1 (no DAC observation)")
            t0, raw = None, []
            for _ in range(n):
                f.advance(gap)
                t0 = f.now() - t_wr if t0 is None else t0
                raw.append(f.probe1())
            sampled += len(raw)
            samples.append(dict(gap_ns=gap, raw=raw, first_after_write_ns=t0, after_writes=wrote))
            print("sampled %d DAC words every %.0f ns, first %.0f ns after the last write" % (n, gap, t0), flush=True)
        elif o[0] in ("T", "P"):
            n = int(o[1])
            if o[0] == "T":
                f.write(amap["take"], 1)
            t0 = f.now()
            if f.poll(*amap["ready"], gap_ns=1000, max_ns=READY_MAX_NS) is None:
                print("BAD take %d: READY not set within %d ms" % (len(takes), READY_MAX_NS / 1e6), flush=True)
                f.write(amap["release"], 1)
                takes.append(None)
                continue
            t_ready = f.now() - t0
            take_len, start, ref = (f.read(amap[k]) for k in ("take_len", "take_start", "take_ref"))
            before = f.read(amap["events"]) & EV_UNDERRUN
            words = f.read_n(amap["fifo"], n)
            after = f.read(amap["events"]) & EV_UNDERRUN
            # a word of this take is not valid: the take does not count as popped
            if after and not before:
                print("BAD take %d: FIFO underrun within the %d words" % (len(takes), n), flush=True)
            else:
                popped += len(words)
            # an earlier read of the list had set the bit: this take shows nothing about underrun
            if before:
                print("take %d: underrun not judged, event bit 3 was set before the take" % len(takes), flush=True)
            f.write(amap["release"], 1)
            takes.append(dict(n=n, t_ready_ns=t_ready, take_len=take_len, take_start=start, take_ref=ref & 0x7FFF,
                              triggered=ref >> 15, underrun=None if before else bool(after), zip_m1=zip_m1, fmt=fmt.name(), words=words,
                              lanes=split_words(words, fmt.name())))
            print("take %d: READY after %.1f us, take_len %d start %d ref %d triggered %d, popped %d words" %
                  (len(takes) - 1, t_ready / 1e3, take_len, start, ref & 0x7FFF, ref >> 15, len(words)), flush=True)
        elif o[0] == "M":
            use = resource.getrusage(resource.RUSAGE_SELF)
            print("mark %s: sim_ns %.0f wall_s %.3f user_s %.3f rss_kb %d" %
                  (o[1], f.now(), time.monotonic(), use.ru_utime, use.ru_maxrss), flush=True)
        else:
            raise SystemExit("unknown op %r" % (o,))
    with open(out, "wb") as fh:
        pickle.dump(dict(list=text, list_sha=sha, top_sha=top_sha(), stim=stim, lib=cosim_new.lib_stamp("s7top"), takes=takes,
                         reads=reads, samples=samples, lcd=lcd, polls=polls, pops=pops), fh)
    # simulated time and Verilator eval calls of the whole list (the authors' bench script: sim_ns,
    # evals); the line after it stays the conservation line
    print("sim %.0f ns, %d evals" % (f.now(), f.lib.cs_evals()))
    print("replayed %d/%d writes, popped %d/%d samples, sampled %d/%d dac, list sha %s" % (wrote, want_w, popped, want_p,
                                                                                       sampled, want_s, sha))


if __name__ == "__main__":
    main()
