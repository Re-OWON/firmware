"""Self-test cases of truth_ser.py: SERHIT / SERMISS, SERBUS."""
from truth_bench import lst
from truth_gen import gen_list, gen_stage
from truth_rows import fe_code, samples_per_clock, take_rows, trigger_index
from truth_ser import ser_headers
from truth_text import list_regs


def uart_lane(n, frames, tb, idle=100, low=-100):
    """a lane of n samples: idle high, 8N1 frames [(first low sample, byte)], cell k = [s - 0.5 + k
    tb, s - 0.5 + (k + 1) tb)"""
    v = [idle] * n
    for s, b in frames:
        bits = [0] + [(b >> k) & 1 for k in range(8)] + [1]
        for i in range(s, min(n, int(s + 10 * tb))):
            v[i] = idle if bits[min(9, int((i - (s - 0.5)) / tb))] else low
    return v


def ser_rows_cases(bench):
    """SERHIT / SERMISS: the UART frames of the lists (ser_uart: one byte a7 after a6, 27;
    ser_uart2: the two bytes a7, 5a), period 1085 clocks per bit, 8N1; hit: the message ends where
    the trigger sample lies (the last frame's start + (T / 2 + 9 T) x samples per clock before it);
    miss: the forced take shows the stimulus bytes, never the wanted message"""
    def hit(name, msgs, shift=0, last_bytes=None, pause=0):
        text = lst(name)
        w = list_regs(text)
        h = ser_headers(text)
        spc = samples_per_clock(w)
        tb, t0 = h["period"] * spc, trigger_index(take_rows(text)[0])
        off = ((h["period"] >> 1) + (h["frame"] - 1) * h["period"]) * spc
        frames, e = [], round(t0 - off + 0.5) + shift      # the last frame's first low sample
        flat = [b for m in msgs for b in m]
        # frames back to back (11 cells apart) inside a message, 30 cells between messages, from the
        # last backwards
        pos, k = [], len(flat) - 1
        for m in reversed(msgs):
            for i, b in reversed(list(enumerate(m))):
                pos.append((e, b if not last_bytes or k else last_bytes))
                e -= round((11 + (pause if i == 1 else 0)) * tb)
                k -= 1
            e -= round(19 * tb)
        n = 4000
        lane = uart_lane(n, pos, tb)
        return bench.lists_case("ser", {name: (text, [[lane, [100] * n]], {})})[0]

    def miss(name, bytes_, st=(0x04, 0x06)):
        text = lst(name)
        w = list_regs(text)
        tb = ser_headers(text)["period"] * samples_per_clock(w)
        frames = [(round(700 + i * 11 * tb), b) for i, b in enumerate(bytes_)]
        lane = uart_lane(4000, frames, tb)
        rd = [dict(reg=0x0E, value=v, after_write_ns=100, after_takes=0) for v in st]
        return bench.lists_case("ser", {name: (text, [[lane, [100] * 4000]], dict(reads=rd))})[0]
    out = [bench.good("SERHIT", "ser_uart message a7 at the trigger", hit("ser_uart", [[0xA6], [0x27], [0xA7]])),
           bench.good("SERHIT", "ser_uart2 message a7 5a at the trigger", hit("ser_uart2", [[0xA6, 0x5A], [0xA7, 0x5A]])),
           bench.good("SERHIT", "ser_uart2 message a7 5a with 40 idle cells between the bytes (docs/33: no time limit)",
                hit("ser_uart2", [[0xA6, 0x5A], [0xA7, 0x5A]], pause=40)),
           bench.damaged("SERHIT", "ser_uart2 a7 11 with 40 idle cells between the bytes",
                   hit("ser_uart2", [[0xA6, 0x5A], [0xA7, 0x11]], pause=40)),
           bench.damaged("SERHIT", "ser_uart last byte 27, not a7", hit("ser_uart", [[0xA6], [0x27]])),
           bench.damaged("SERHIT", "ser_uart 12 samples late", hit("ser_uart", [[0xA6], [0x27], [0xA7]], shift=12)),
           bench.damaged("SERHIT", "ser_uart2 message a7 11 (5a missing)", hit("ser_uart2", [[0xA6, 0x5A], [0xA7, 0x11]]))]
    out += [bench.good("SERMISS", "ser_uart a6 27 26", miss("ser_uart_miss", [0xA6, 0x27, 0x26])),
            bench.good("SERMISS", "ser_uart2 a7 11 a6 5a a7 5b", miss("ser_uart2_miss", [0xA7, 0x11, 0xA6, 0x5A, 0xA7, 0x5B])),
            bench.damaged("SERMISS", "ser_uart message a7 present", miss("ser_uart_miss", [0xA6, 0x27, 0xA7])),
            bench.damaged("SERMISS", "ser_uart2 message a7 5a present", miss("ser_uart2_miss", [0xA7, 0x11, 0xA6, 0x5A, 0xA7, 0x5A])),
            bench.damaged("SERMISS", "ser_uart no done_any after the force", miss("ser_uart_miss", [0xA6, 0x27, 0x26], st=(0x04, 0x04)))]
    return all(out)


def bus_rows_cases(bench):
    """SERBUS: the lanes = the list's own generator table (gen_list) through the docs/developer/42-gen.md
    output stage, the loop back (code >> 6) - 128 (replay.py 'A loop') and fe_code, one sample per
    interval; the trigger instant is placed by hand from the cell numbers of the table (tests.rs
    table(): the cell of the last sample of a message)"""
    def case(name, move=0, flat=False, text_fix=None):
        text = text_fix(lst(name)) if text_fix else lst(name)
        w, (pts, bl) = list_regs(text), gen_list(text + "\nS 1 8\n")
        r = bl[0]["rows"]
        step = r[0x84] | r[0x85] << 16 | r[0x86] << 32
        period = (1 << 40) / step                     # clocks per table cycle
        n_cells = {"ser_can": 256, "ser_i2c": 256, "ser_spi": 128}[name]
        cell = period / n_cells
        lv = [pts[1024 // n_cells * c + 1] for c in range(n_cells)]
        # cell where the wanted message starts = after the last idle gap: counted back from the
        # list's own table
        gap = {"ser_can": 10, "ser_i2c": 12, "ser_spi": 14}[name]
        idle = lv[0]
        runs = [c for c in range(gap, n_cells) if all(x == idle for x in lv[c - gap:c]) and lv[c] != idle]
        s = runs[-1]
        # 27 bits and the stuff bits (after 5 equal cells) of the cells themselves
        if name == "ser_can":
            c, run, taken = s, 0, 0
            while True:
                stuffed = run == 5
                run = run + 1 if c > s and lv[c] == lv[c - 1] else 1
                taken += not stuffed
                if taken == 27:
                    break
                c += 1
            clock = (c + 0.5) * cell
        else:
            # edge k of a message: tests.rs bit() = clock 0, then clock 1 (I2C: after the START
            # cell s; SPI: s = the first clock 1)
            clock = (s + (2 + 2 * 16 if name == "ser_i2c" else 2 * 7)) * cell
        i_clk, near = (w[0x20] | w[0x21] << 16) + 1, trigger_index(take_rows(text)[0])
        # last beat of each element
        ends = [(i - near + move) * i_clk + clock + 0.4 * i_clk for i in range(4000)]
        code = [gen_stage(idle if flat else pts[int(e % period / period * 1024)], r[0x88], 0) for e in ends]
        ln = [[fe_code(w, g, (c >> 6) - 128) for c in code] for g in "ab"]
        return bench.lists_case("bus", {name: (text, [ln], {})})[0]
    out = [bench.good("SERBUS", "ser_i2c with ser_cfg [8] set (the SPI clock edge: I2C samples at rising edges)", case(
        "ser_i2c", text_fix=lambda t: t.replace("W 48 0050", "W 48 0150")))]
    out += [bench.damaged("SERBUS", "ser_i2c mask bit " + w, case("ser_i2c", text_fix=lambda t, m=m:
        t.replace("W 44 feff", "W 44 " + m))) for w, m in (("8 set", "ffff"), ("9 clear", "fdff"))]
    for name in ("ser_can", "ser_i2c", "ser_spi"):
        out.append(bench.good("SERBUS", name + " wanted message at the trigger", case(name)))
        out.append(bench.damaged("SERBUS", name + " trigger 5 samples late", case(name, move=5)))
        out.append(bench.damaged("SERBUS", name + " trigger on a near miss",
                           case(name, move={"ser_can": -330, "ser_i2c": -261, "ser_spi": -384}[name])))
        out.append(bench.damaged("SERBUS", name + " pattern bit 1 wrong", case(name, text_fix=lambda t: "\n".join(
            "W 40 %04x" % (int(x.split()[2], 16) ^ 2) if x.startswith("W 40 ") else x for x in t.splitlines()))))
        out.append(bench.damaged("SERBUS", name + " flat line", case(name, flat=True)))
    return all(out + spi_rest_cases(bench))


def spi_rest_cases(bench):
    """SERBUS ser_spi, the 8.4 ms rest rule: reload 1023 = 1024 clocks a sample, 2^20 clocks = 1024
    samples; the table is the word a7 (8 edges `period` samples apart, the 8th at the trigger
    sample), lanes by hand"""
    def case(pre_edges, first, period, trig=2000, byte=0xA7):
        text = lst("ser_spi").replace("W 20 0009", "W 20 03ff").replace("# ser stim a6 27 a7", "# ser stim a7")
        for old, new in (("W 16 07d0", trig), ("W 18 07cf", 3999 - trig), ("W 50 f830", -trig & 0xFFFF)):
            text = text.replace(old, old[:5] + "%04x" % new)
        clk, dat = [-100] * 4000, [-100] * 4000
        edges = list(pre_edges) + [first + k * period for k in range(8)]
        for e, b in zip(edges, [0] * len(pre_edges) + [(byte >> (7 - k)) & 1 for k in range(8)]):
            clk[e:e + 4], dat[e - 3:e + 5] = [100] * 4, [100 if b else -100] * 8
        assert edges[-1] == trig, (edges[-1], trig)
        return bench.lists_case("spi_rest", {"ser_spi": (text, [[clk, dat]], {})})[0]
    return [bench.good("SERBUS", "ser_spi window starts in the 8.4 ms rest, then the word", case([], 1944, 8)),
            bench.good("SERBUS", "ser_spi 8.4 ms rest between the first and the second edge", case([100], 1944, 8)),
            bench.good("SERBUS", "ser_spi period > 2^18 clocks, rest 8.4 ms < 4 periods",
                 case([100, 360], 1392, 260, trig=3212)),
            bench.damaged("SERBUS", "ser_spi window starts 7.4 ms before the word: undecidable",
                    case([], 900, 8, trig=956))]
