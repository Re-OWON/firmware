"""Lane lines of a pad report (prjeagle.sta.analyze --io) for lane_windows_test.py and pll_post_fakes.py.
The numbers are those of a routed HDS2102 image: the two pads at the ends of the bank have a longer
clock path than the 14 between them, and all share the first pieces of the clock route."""
END_PADS = ("pad_iol4_r_x40y2_0", "pad_iol4_r_x40y71_2")
CLOCK, WINDOW = "clk 1.645..1.927", (-0.445, 1.084)
EDGES = ((-0.749, 1.055), (-0.445, 0.819))   # rising, falling data edge: setup, hold
END_CLOCK, END_WINDOW = "clk 1.788..2.099", (-0.588, 1.256)
END_EDGES = ((-0.892, 1.227), (-0.588, 0.991))
SHARED = "shared by %d registers: band 0.091 in gclk:pllclk_vpmx->G,vpmx2b+gclk:vpmx_vtk->G,vtk26"


def lane_rows(lanes, net, late=None):
    """the report lines of lanes = [(port, pad)] on the clock net, first all IOREG IN, then all IOREG
    EDGES; late = {port: ns that its data comes later}"""
    inputs, edges = [], []
    for port, pad in lanes:
        end, shift = pad in END_PADS, (late or {}).get(port, 0)

        def moved(window):
            return window[0] + shift, window[1] - shift
        inputs.append("IOREG IN %-14s %s clk %s edges rise+fall vccio 3.3 adc data 1.050..1.370 %s setup -0.170 hold 0.207 "
                      "-> window at clock root: setup %.3f hold %.3f\n" % (
                          port, pad, net, END_CLOCK if end else CLOCK, *moved(END_WINDOW if end else WINDOW)))
        rise, fall = END_EDGES if end else EDGES
        edges.append("IOREG EDGES %-14s %s clk %s rise setup %.3f hold %.3f fall setup %.3f hold %.3f %s\n" % (
            port, pad, net, *moved(rise), *moved(fall), SHARED % len(lanes)))
    return inputs + edges
