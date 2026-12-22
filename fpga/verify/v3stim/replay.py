"""Replay one MCU register write list (build host, run by fpga/verify/v3stim/run.sh; <name>.lst from
mcu/fpgamap/src/tests.rs v3stim_scenarios) on the s7top cosim lib through RawFpga (raw register writes, no
translation): `W rr vvvv` = write, `T n` = take (CMD_TAKE, poll READY, read take_len 0x5A, pop n per lane, release),
`P n` = the pop half of a take whose CMD_TAKE the list wrote itself (`W 58`, a take pending across later
writes: the MCU shadow run's one take before a FORCE, scope-core take.rs; poll READY, take_len, pop, release),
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
The pickle keeps the list text + sha, the lib stamp, every take's streams and take_len, the R reads and the S blocks
(`samples`: per S op gap_ns, raw probe1 words, ns since the last write at its first sample, writes before it). Last
line (conservation):
'replayed n/n writes, popped m/m samples, sampled k/k dac, list sha S'.
Usage: S7TOP_LIB=<lib> python3 fpga/verify/v3stim/replay.py LIST OUT.pkl"""
import argparse
import hashlib
import os
import pickle
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "cosim"))
import cosim_new  # noqa: E402

# take path: ready = (register, mask) = STATUS 0x0E bit take_ready 0x10 (docs/46)
ADDR = dict(take=0x58, release=0x59, ready=(0x0E, 0x10), fifo=(0x5E, 0x5F), take_len=0x5A)
# a flat input never triggers and the FPGA auto timeout is 2^26 clocks (0.537 s, trigger.py), so a short READY bound
# fails every take. Stimulus = the cosim ADC ramp (sawtooth (rca >> SH)[7:0], SH 11 = ~4.2 ms period), on from
# power-up; READY bound above the auto timeout.
RAMP = dict(on=1, sh=11, bofs=0, binv=0)
READY_MAX_NS = 1.5e9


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
    want_p = sum(2 * int(o[1]) for o in ops if o[0] in ("T", "P")) + sum(int(o[2]) for o in ops if o[0] == "N")
    want_s = sum(int(o[1]) for o in ops if o[0] == "S")
    # list directives '# ramp sh N' / '# ramp bofs N' (tests.rs single_fast / record_single, truth.py TRIG row): faster ramp for fast time bases
    stim = dict(RAMP)
    for ln in text.splitlines():
        if ln.startswith("# ramp "):              # '# ramp sh N' / '# ramp bofs N' (ADC b = ramp + N)
            stim[ln.split()[2]] = int(ln.split()[3])
    f = cosim_new.RawFpga("s7top", lib=os.environ.get("S7TOP_LIB"))
    f.ramp(**stim)
    wrote = popped = sampled = 0
    takes, reads, samples, lcd, polls, pops = [], [], [], [], [], []
    t_wr = f.now()                                 # end of the last write (R reads: ns since it)
    for o in ops:
        if o[0] == "W":
            f.write(int(o[1], 16), int(o[2], 16))
            wrote += 1
            t_wr = f.now()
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
            take_len = f.read(amap["take_len"])
            lanes = [f.read_n(a, n) for a in amap["fifo"]]
            popped += sum(len(x) for x in lanes)
            f.write(amap["release"], 1)
            takes.append(dict(n=n, t_ready_ns=t_ready, take_len=take_len, lanes=lanes))
            print("take %d: READY after %.1f us, take_len %d, popped %d x 2" % (len(takes) - 1, t_ready / 1e3, take_len, n),
                  flush=True)
        else:
            raise SystemExit("unknown op %r" % (o,))
    with open(out, "wb") as fh:
        pickle.dump(dict(list=text, list_sha=sha, stim=stim, lib=cosim_new.lib_stamp("s7top"), takes=takes,
                         reads=reads, samples=samples, lcd=lcd, polls=polls, pops=pops), fh)
    print("replayed %d/%d writes, popped %d/%d samples, sampled %d/%d dac, list sha %s" % (wrote, want_w, popped, want_p,
                                                                                       sampled, want_s, sha))


if __name__ == "__main__":
    main()
