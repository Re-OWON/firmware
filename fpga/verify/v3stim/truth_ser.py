"""The rows of truth.py for the serial triggers: ser_uart* (SERHIT, SERMISS), ser_can / ser_i2c /
ser_spi (SERBUS)."""
from signs import s8
from truth_rows import ST_DONE_ANY, hysteresis, samples_per_clock, take_rows, trigger_index
from truth_text import list_regs


# ser_rows (tests.rs v3stim_scenarios ser_*): headers '# ser uart period T frame F
# want b1 [b2]', '# ser stim m1 m2 ..' (table messages, bytes joined by '+'). Lane 0 = CH1 (DUAL),
# samples_per_clock; the trigger sample = window sample -win_offset (docs/developer/47-record-contract.md,
# "Window and FIFO"). Hit point (docs/developer/33-trigger.md, "Serial pattern trigger", mode 0): samples
# at (T >> 1) + i x T clocks after the start edge (UART pair framing: the grid restarts at each
# byte's start edge), the hit at the last sample of the last byte (i = F - 1)
# + a few clocks of pipeline; tolerance T / 4 clocks (table point quantization + pipeline + sample
#   spacing; one bit
# cell off = T, a frame off >= F T).
def ser_headers(text):
    h = {}
    for ln in text.splitlines():
        p = ln.split()
        if p[:3] == ["#", "ser", "uart"]:
            h.update(period=int(p[4]), frame=int(p[6]), want=[int(x, 16) for x in p[8:]])
        elif p[:3] == ["#", "ser", "stim"]:
            h["stim"] = [[int(b, 16) for b in m.split("+")] for m in p[3:]]
    return h


def uart_frames(v, tb):
    """8N1 frames of one lane: [(start edge in samples, byte | None)]: a fall through the mid
    threshold (half way between the last high and the first low sample) while not inside a frame,
    bits read at the cell centres e + (k + 0.5) tb; byte None when the start bit is not low or the
    stop bit not high. Decoding starts after the first idle run of > 10 bit cells (a frame holds at
    most 9 high cells in a row: data ff + stop), so a take that begins inside a frame is not read
    from a data bit as a start bit (ser_uart2: '-- eb' before the sync)"""
    th = (max(v) + min(v)) / 2
    hi = [x > th for x in v]
    run, i = 0, 0
    while i < len(v) and not (run > 10 * tb and not hi[i]):
        run = run + 1 if hi[i] else 0
        i += 1
    out, i = [], max(i, 1)
    while i < len(v):
        if hi[i - 1] and not hi[i]:
            e = i - 0.5
            c = [int(round(e + (k + 0.5) * tb)) for k in range(10)]
            if c[-1] >= len(v):
                break
            b = [hi[x] for x in c]
            out.append((e, sum(b[1 + k] << k for k in range(8)) if not b[0] and b[9] else None))
            i = c[-1]
        i += 1
    return out


def ser_rows(report, name, d):
    """SERHIT / SERMISS of one ser_uart* list (tests.rs: UART 8N1 115200 frames in a generator
    table, replay.py 'A loop' = DAC looped to both ADC inputs; Normal, CH1, serial type; ser_uart =
    fw start() one-byte rows, ser_uart2 = two-byte rows with the UART pair framing): SERHIT the take
    completes and its trigger sample lies (T >> 1) + (F - 1) T clocks (docs/developer/33-trigger.md, "Serial
    pattern trigger", async grid, restarted at the last segment's start edge) after the start
    edge of a frame (message) decoded from the take as the header's want bytes (ser_uart2: the two
    bytes any gap apart), within T / 4; SERMISS (table without the want message): STATUS done_any 0
    after >= 3 table cycles, 1 after the force, and the forced take decodes the near-miss frames."""
    text = d["list"]
    h, w = ser_headers(text), list_regs(text)
    if not {"period", "frame", "want", "stim"} <= set(h):
        report.row("SERHIT" if not name.endswith("_miss") else "SERMISS", name, False, "headers %s" % sorted(h))
        return
    spc = samples_per_clock(w)
    t, f, want = h["period"], h["frame"], h["want"]
    stim_bytes = {b for m in h["stim"] for b in m}
    tk = d["takes"]
    if len(tk) != 1 or tk[0] is None or not all(tk[0]["lanes"]):
        report.row("SERHIT" if not name.endswith("_miss") else "SERMISS", name, False, "takes %s (want one with samples)" %
            [None if x is None else x["take_len"] for x in tk])
        return
    t0 = trigger_index(take_rows(text)[0])
    fr = uart_frames(tk[0]["lanes"][0], t * spc)
    got = [b for _, b in fr]
    clean = len(fr) > 0 and all(b in stim_bytes for b in got)
    if name.endswith("_miss"):
        st = [r["value"] for r in d.get("reads", []) if r["reg"] == 0x0E]
        pairs = [got[k - len(want) + 1:k + 1] for k in range(len(want) - 1, len(got))]
        ok = len(st) == 2 and st[0] & ST_DONE_ANY == 0 and st[1] & ST_DONE_ANY != 0 and clean and want not in pairs \
            and set(got) == stim_bytes
        report.row("SERMISS", name, ok, "STATUS before / after the force %s; forced take frames %s (stimulus %s, want %s absent)"
            % (["0x%04x" % x for x in st], " ".join("--" if b is None else "%02x" % b for b in got),
               " ".join("+".join("%02x" % b for b in m) for m in h["stim"]), "+".join("%02x" % b for b in want)))
        return
    off = ((t >> 1) + (f - 1) * t) * spc
    tol = t / 4 * spc
    k = min(range(len(fr)), key=lambda j: abs(t0 - (fr[j][0] + off))) if fr else None
    dev = None if k is None else t0 - (fr[k][0] + off)
    msg = None if k is None or k < len(want) - 1 else got[k - len(want) + 1:k + 1]
    # UART pair: after a byte the frame waits without a time limit for the next start edge, so the
    # bytes of the message may lie any gap apart (a message of one byte is one frame)
    ok = clean and k is not None and abs(dev) <= tol and msg == want
    report.row("SERHIT", name, ok, "trigger sample %d: message %s ends %s samples before it (frame start %s + %.1f), deviation %s "
        "(tol %.1f samples = T / 4, T %d clocks, %.4f samples per clock); take frames %s" %
        (t0, None if msg is None else "+".join("--" if b is None else "%02x" % b for b in msg),
         None if k is None else "%.1f" % (t0 - fr[k][0]), None if k is None else "%.1f" % fr[k][0], off,
         None if dev is None else "%.1f" % dev, tol, t, spc, " ".join("--" if b is None else "%02x" % b for b in got)))


def bus_headers(text):
    """'# ser bus B cell T want m1 [m2]', '# ser stim m1 m2 ..' -> (bus, wanted message, set of the
    table's messages), a message = its hex fields joined by '+'"""
    bus, want, stim = None, None, set()
    for p in (ln.split() for ln in text.splitlines()):
        if p[:3] == ["#", "ser", "bus"]:
            bus, want = p[3], "+".join(p[7:])
        elif p[:3] == ["#", "ser", "stim"]:
            stim = set(p[3:])
    return bus, want, stim


def can_frames(data, n, bit, active):
    """docs/developer/33-trigger.md, "Serial pattern trigger", mode 0 with CAN framing on the states of one
    line: a start edge (to the state `active`) after 6 idle cells (seen at their centres = 5.5 bits
    unchanged), samples in the cell middles, the grid restarts at every start edge, the bit after 5
    equal ones is a stuff bit, a 6th equal one drops the frame. bit = samples per bit. [(instant of
    the n-th bit in samples, bits)]; the instant of an edge = half way between the last old and the
    first new sample"""
    out, i, last = [], 1, 0
    while i < len(data):
        if data[i] == data[i - 1]:
            i += 1
            continue
        rest, last = i - last, i
        if data[i] != active or rest < 5.5 * bit:
            i += 1
            continue
        t, edge, bits, run, prev = i - 0.5 + bit / 2, i, [], 0, None
        while len(bits) < n:
            e = next((j for j in range(edge + 1, min(len(data), int(t + 0.5) + 1))
                      if data[j] == active != data[j - 1]), None)
            # a start edge before the next sample: the grid starts again there
            if e is not None:
                t, edge = e - 0.5 + bit / 2, e
                continue
            k = int(round(t))
            if k >= len(data):
                return out
            stuffed, run, prev = run == 5, run + 1 if data[k] == prev else 1, data[k]
            if run == 6:
                break
            edge = max(edge, k)
            if not stuffed:
                bits.append(data[k])
            t += bit
        if len(bits) == n:
            out.append((t - bit, bits))
        i = edge + 1
        last = max((j for j in range(1, i) if data[j] != data[j - 1]), default=0)
    return out


SPI_REST_CLOCKS = 1 << 20                   # an SPI clock rest above 2^20 clocks is a pause


def clocked_frames(data, clock, n, mode, falling, rest=None):
    """I2C (mode 1) and SPI (mode 2) frames: [(sample index of the n-th clock edge, data states at
    the n edges)]. I2C: a frame starts (again) where the data falls while the clock stays 1,
    samples at the rising clock edges. SPI: the first clock edge of the polarity after a pause is
    sample 0, also inside a frame. A pause = more than 4 clock periods from edge to edge (the
    period is the latest interval that was no pause, or the one after a pause that was a pause
    too; unknown until two edges are in the window) or more than `rest` samples (2^20 clocks =
    8.4 ms) since the last edge. The window start counts as the last edge before the first one:
    a rest of more than `rest` from it is a pause for certain, a shorter one is undecidable (the
    design may or may not have a pause there) and the first edge then opens no frame"""
    out, bits, last, period, paused = [], None, None, None, False
    for i in range(1, len(data)):
        if mode == 1 and data[i - 1] and not data[i] and clock[i - 1] and clock[i]:
            bits = []
        if clock[i] != clock[i - 1]:
            if clock[i] != falling:
                since = i - (0 if last is None else last)
                pause = (period is not None and last is not None and since > 4 * period) \
                    or (rest is not None and since > rest)
                if last is not None and (not pause or paused):
                    period = i - last
                last, paused = i, pause
                if mode == 2 and pause:
                    bits = []
                if bits is not None:
                    bits.append(data[i])
                    if len(bits) == n:
                        out.append((i, bits))
                        bits = None
    return out


def bus_message(bus, bits, active):
    """the message of one frame as the headers write it, None = not a frame of that kind. CAN 2.0A
    data frame of 1 byte: SOF 0, ID 11, RTR 0, IDE 0, r0 0, DLC 4 = 1, data 8 (dominant 0 = the
    active state); I2C: address + R/W, ACK 0 or 1, data 8; SPI: 8 bits"""
    def num(a, b):
        return int("".join(map(str, bits[a:b])), 2)
    if bus == "can":
        bits = [int(b != active) for b in bits]
        return "%x+%02x" % (num(1, 12), num(19, 27)) if len(bits) == 27 and num(0, 1) == 0 and num(12, 19) == 1 else None
    if bus == "i2c":
        return "%02x+%02x" % (num(0, 8), num(9, 17)) if len(bits) == 17 else None
    return "%02x" % num(0, 8) if bus == "spi" and len(bits) == 8 else None


def bus_rows(report, name, d):
    """SERBUS (docs/developer/33-trigger.md, "Serial pattern trigger", docs/developer/46-register-map.md rows
    0x40..0x48): the lanes of the one take become hysteresis states with the list's level rows (data
    = the channel of trig_source, clock of I2C / SPI = the other one with its own rows) and are
    decoded into frames of N samples. PASS = every frame is a message of the table and all of them
    occur (the near misses were on the wire); the frames with (samples ^ pattern) & mask == 0 are
    those with the wanted message; the trigger sample (window sample -win_offset) is the last sample
    of a wanted frame: CAN the middle of its 27th bit within T / 4, I2C / SPI the 17th / 8th clock
    edge within 2 samples."""
    text, tk = d["list"], d["takes"]
    bus, want, stim = bus_headers(text)
    w = list_regs(text)
    if bus not in ("can", "i2c", "spi") or not want or want not in stim or len(tk) != 1 or tk[0]["fmt"] != "DUAL":
        report.row("SERBUS", name, False, "bus %s want %s stim %s, takes %d (want one, DUAL)" % (bus, want, sorted(stim), len(tk)))
        return
    cfg, src, spc = w.get(0x48, 0), w.get(0x31, 0) & 1, samples_per_clock(w)
    n, mode, framing = (cfg & 63) + 1, cfg >> 6 & 3, cfg >> 13 & 3
    t = w.get(0x39, 0) | w.get(0x3A, 0) << 16
    if w.get(0x3F, 0) & 7 != 6 or w.get(0x34, 0) & 1 or (mode, framing) != dict(can=(0, 1), i2c=(1, 0), spi=(2, 0))[bus]:
        report.row("SERBUS", name, False, "trig_type 0x%x, level mode %d, ser_cfg 0x%04x: not the %s trigger" %
            (w.get(0x3F, 0), w.get(0x34, 0), cfg, bus))
        return
    st = [hysteresis(tk[0]["lanes"][c], s8(w.get(0x35 + 2 * c, 0)), s8(w.get(0x36 + 2 * c, 0))) for c in (0, 1)]
    data, clock, active = st[src], st[1 - src], 1 - (w.get(0x32, 0) & 1)
    if bus == "can":
        # the trigger element is the one whose interval holds the instant: + 0.5 sample on average
        fr = [(x + 0.5, b) for x, b in can_frames(data, n, t * spc, active)]
        tol = t / 4 * spc
    else:
        falling = cfg >> 8 & 1 if mode == 2 else 0      # docs/developer/46-register-map.md 0x48 [8]: SPI edge
        fr = clocked_frames(data, clock, n, mode, falling, SPI_REST_CLOCKS * spc)
        tol = 2
    pattern, mask = (sum(w.get(r + k, 0) << 16 * k for k in range(4)) for r in (0x40, 0x44))
    msgs = [bus_message(bus, b, active) for _, b in fr]
    hits = [(int("".join(map(str, b)), 2) ^ pattern) & mask == 0 for _, b in fr]
    t0 = trigger_index(take_rows(text)[0])
    k = min(range(len(fr)), key=lambda j: abs(t0 - fr[j][0])) if fr else None
    ok = k is not None and set(msgs) == stim and hits == [m == want for m in msgs] and msgs[k] == want \
        and abs(t0 - fr[k][0]) <= tol
    report.row("SERBUS", name, ok, "trigger sample %d: message %s ends at %s (tol %.2f), want %s; frames %s, table %s, rows match %s" %
        (t0, None if k is None else msgs[k], None if k is None else "%.1f" % fr[k][0], tol, want,
         " ".join("%s@%.0f" % (m or "--", x) for m, (x, _) in zip(msgs, fr)), " ".join(sorted(stim)),
         sorted({m or "--" for m, h in zip(msgs, hits) if h})))
