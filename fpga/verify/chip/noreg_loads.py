#!/usr/bin/env python3
"""Cell-input kinds per net for pll_post.py's no-register-domain rule (D9 review D14).
A PLL output whose loads are only the PLL feedback pin and / or the clock-forwarding output pad has no register, hence no
STA endpoint (decoded STA, prjeagle.sta.analyze: constrained clock, endpoints = register data pins). EG_PHY_PAD 'clk' is the clock of the
pad's output register: it counts as a no-register load only while the pad's data input 'do' is the same clock net or a
constant (a clock forwarded to the ball). A pad clocked by the PLL output with other data on 'do' is a registered output =
a real endpoint: its kind becomes (EG_PHY_PAD, clk+data), which is not in NOREG_LOADS, so the endpoint check stays on.
    noreg_loads.py --selftest"""
import sys

NOREG_LOADS = {("EG_PHY_PLL", "fbclk"), ("EG_PHY_PAD", "clk"), ("EG_PHY_PAD", "do")}
CONST_BITS = ("0", "1", "x")        # yosys JSON constant bit strings


def load_kinds(cells):
    """net bit -> set of (cell type, input port); cells = routed.json top-module 'cells' dict"""
    kinds = {}
    for c in cells.values():
        for port, bits in c["connections"].items():
            if c.get("port_directions", {}).get(port) == "output":
                continue
            for b in bits:
                kind = (c["type"], port)
                if kind == ("EG_PHY_PAD", "clk") and not all(d == b or d in CONST_BITS for d in c["connections"].get("do", [])):
                    kind = (c["type"], "clk+data")
                kinds.setdefault(b, set()).add(kind)
    return kinds


def selftest():
    # modelled on the recorded pll_post.txt of d8prod s11 / pkgt291 s3: lcd_out (pll3 clkc_2) feeds only the clock-forwarding
    # pad (clk + do = the same net) and stays a no-register domain; pll0_fb feeds only the PLL fbclk
    pad = {"type": "EG_PHY_PAD", "port_directions": {"clk": "input", "do": "input", "pad": "output"}}
    fwd = {"p": dict(pad, connections={"clk": [7], "do": [7], "pad": [9]})}
    assert load_kinds(fwd)[7] <= NOREG_LOADS, "forwarded clock must stay no-register"
    const = {"p": dict(pad, connections={"clk": [7], "do": ["0"], "pad": [9]})}
    assert load_kinds(const)[7] <= NOREG_LOADS, "constant data must stay no-register"
    data = {"p": dict(pad, connections={"clk": [7], "do": [8], "pad": [9]})}
    k = load_kinds(data)
    assert not k[7] <= NOREG_LOADS and k[8] == {("EG_PHY_PAD", "do")}, "other data on do = registered pad output = endpoint"
    assert ("EG_PHY_PAD", "clk+data") in k[7]
    pll = {"q": {"type": "EG_PHY_PLL", "port_directions": {"fbclk": "input", "clkc": "output"}, "connections": {"fbclk": [5], "clkc": [6]}}}
    assert load_kinds(pll)[5] <= NOREG_LOADS and 6 not in load_kinds(pll)
    print("noreg_loads selftest ok")


if __name__ == "__main__":
    if sys.argv[1:] == ["--selftest"]:
        selftest()
    else:
        print(__doc__)
        sys.exit(2)
