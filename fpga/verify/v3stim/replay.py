"""Replay one MCU register write list (run by fpga/verify/v3stim/run.sh; <name>.lst from
mcu/fpgamap/src/tests.rs v3stim_scenarios) on the s7top cosim lib through RawFpga (raw register writes, no
translation): `W rr vvvv` = write, `T n` = take by docs/47 section 7: write cmd_take 0x58, poll STATUS take_ready, read
take_len 0x5A, take_start 0x5C, take_ref 0x5D, pop n words of the one FIFO record_fifo 0x5E, write cmd_release 0x59. The list
writes the window rows 0x50-0x52 before the `T` (they are copied at the take; n may differ from win_words, the fetch
goes on round the ring),
`P n` = the pop half of a take whose CMD_TAKE the list wrote itself (`W 58`, a take pending across later
writes: the MCU shadow run's one take before a FORCE, scope-core take.rs; from the poll of take_ready on as `T`),
`R rr` = one register read (value + ns from the end of the last write to the end of the read), `D us` = let the
simulation run us microseconds, `L n` = capture the 20 LCD pins at n rising pixel clocks (RawFpga.lcd_start: lcd_q =
{de, vsync, hsync, rgb[15:0]} with sync active low, fpga/verify/cosim/cosim_top.v lcd_q; pixel clock period 2 x 77.042 ns,
cosim_top.v clk_lcd; n <= 200000 = the capture buffer of lcd_start), `Q rr mask max_us` = poll register rr until (value & mask) != 0 (RawFpga.poll, 1 us gap, bounded by max_us; the screenshot
read-back's 0x64 ready wait of glass/shot_stream capture: mcu/fpgamap/src/glass/readback.rs ReadBack::window; a timeout prints 'BAD Q'),
`N rr n` = pop n words of register rr in order (the 0x63 shot FIFO; kept per op in the pickle `pops`), `S n gap_ns` = n DAC samples: n times (run gap_ns, read the cosim probe1 = the top's
DAC register in pin order, fpga/verify/cosim/cosim_top.v probe1 default; truth.py decodes it with gen.py PIN_OF_BIT),
`A loop` / `A ramp` = the ADC source from here on (RawFpga.adc_source, cosim_top.v adc_loop): loop = both ADC inputs
play the DAC ((code >> 6) - 128, two's complement, the generator output looped back: a serial frame from the generator table reaches the
trigger), ramp = the cosim ramp (the power-up source; a list without A ops replays as before).
The pickle keeps the list text + sha, the sha of the replayed top (top_sha), the lib stamp, every take's streams and take_len, the R reads and the S blocks
(`samples`: per S op gap_ns, raw probe1 words, ns since the last write at its first sample, writes before it). Last
line (conservation):
'replayed n/n writes, popped m/m samples, sampled k/k dac, list sha S', preceded by 'sim <ns> ns, <evals> evals'.
Usage: S7TOP_LIB=<lib> python3 fpga/verify/v3stim/replay.py LIST OUT.pkl"""
import argparse
import hashlib
import os
import pickle
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "cosim"))
import cosim_new  # noqa: E402

# take path: ready = (register, mask) = STATUS 0x0E bit take_ready 0x10 (docs/46)
ADDR = dict(take=0x58, release=0x59, ready=(0x0E, 0x10), fifo=0x5E, take_len=0x5A, take_start=0x5C, take_ref=0x5D,
            zip_m1=0x51, events=0x0F)
EV_UNDERRUN = 0x08            # events 0x0F bit 3: a FIFO read that got no valid word; write 1 clears it (docs/46 section 3)


APPLY_ROWS = (0x22, 0x23)     # interleave, peak: a write waits for the next record start (docs/46 section 0, APPLY rows)


class Format:
    """record format DUAL / SINGLE / PEAK as the list's writes set it: rows 0x22 [0] interleave and 0x23 [0] peak, taken over at
    an APPLY event (any write of 0x10, 0x12 run 0 -> 1, 0x14 stop request 1 -> 0)"""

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
    """FIFO words -> signed sample codes per channel, oldest first (docs/47 section 7.3: low byte = first item). DUAL, PEAK:
    [CH1, CH2], one sample of each per word; SINGLE: [CH1], two samples per word. With zip on the samples of a channel are
    maximum, minimum, maximum, .. in every format"""
    s8 = [((w & 0xFF) ^ 0x80) - 0x80 for w in words], [((w >> 8) ^ 0x80) - 0x80 for w in words]
    return [[x for pair in zip(*s8) for x in pair]] if fmt == "SINGLE" else list(s8)


# a flat input never triggers and the FPGA auto timeout is 2^26 clocks (0.537 s, trigger.py), so a short READY bound
# fails every take. Stimulus = the cosim ADC ramp (sawtooth (rca >> SH)[7:0], SH 11 = ~4.2 ms period), on from
# power-up; READY bound above the auto timeout.
RAMP = dict(on=1, sh=11, bofs=0, binv=0)
READY_MAX_NS = 1.5e9


def top_sha():
    """sha256[:16] of the top the lib was built from (run.sh SHA: fpga/build/top/top.v, cwd = the tree root; V3STIM_TOP
    names another file), None when the file is not there"""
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
    # list directives '# ramp sh N' / '# ramp bofs N' (tests.rs single_fast / record_single, truth.py TRIG row): faster ramp for fast time bases
    stim = dict(RAMP)
    for ln in text.splitlines():
        if ln.startswith("# ramp "):              # '# ramp sh N' / '# ramp bofs N' (ADC b = ramp + N)
            stim[ln.split()[2]] = int(ln.split()[3])
    f = cosim_new.RawFpga("s7top", lib=os.environ.get("S7TOP_LIB"))
    f.ramp(**stim)
    wrote = popped = sampled = 0
    zip_m1, fmt = 0, Format()                      # row 0x51 (power-up 0) and the record format: kept with each take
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
            f.advance((n + 1) * 154.084)             # pixel clock period, cosim_top.v clk_lcd #77.042 toggle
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
            if after and not before:               # a word of this take was not valid: it does not count as popped
                print("BAD take %d: FIFO underrun within the %d words" % (len(takes), n), flush=True)
            else:
                popped += len(words)
            if before:                             # the bit was set by an earlier read of the list: nothing seen here
                print("take %d: underrun not judged, event bit 3 was set before the take" % len(takes), flush=True)
            f.write(amap["release"], 1)
            takes.append(dict(n=n, t_ready_ns=t_ready, take_len=take_len, take_start=start, take_ref=ref & 0x7FFF,
                              triggered=ref >> 15, underrun=None if before else bool(after), zip_m1=zip_m1, fmt=fmt.name(), words=words,
                              lanes=split_words(words, fmt.name())))
            print("take %d: READY after %.1f us, take_len %d start %d ref %d triggered %d, popped %d words" %
                  (len(takes) - 1, t_ready / 1e3, take_len, start, ref & 0x7FFF, ref >> 15, len(words)), flush=True)
        else:
            raise SystemExit("unknown op %r" % (o,))
    with open(out, "wb") as fh:
        pickle.dump(dict(list=text, list_sha=sha, top_sha=top_sha(), stim=stim, lib=cosim_new.lib_stamp("s7top"), takes=takes,
                         reads=reads, samples=samples, lcd=lcd, polls=polls, pops=pops), fh)
    # simulated time and Verilator eval calls of the whole list (the bench script of the authors' toolchain: sim_ns, evals); the line after it stays the conservation line
    print("sim %.0f ns, %d evals" % (f.now(), f.lib.cs_evals()))
    print("replayed %d/%d writes, popped %d/%d samples, sampled %d/%d dac, list sha %s" % (wrote, want_w, popped, want_p,
                                                                                       sampled, want_s, sha))


if __name__ == "__main__":
    main()
