#!/usr/bin/env python3
"""Expected values of the 16 arbitrary shapes (`Arb` in scope-core/src/gen/arb.rs) for the test `arb_shapes_at_known_points`.
Prints the rows of its `points` table. Closed formulas in double precision, written from the doc comments of `Arb`; no code of
the firmware, no vendor table. Bessel J1 / Y1 by their power series, the normalizing extrema (J1 max / min, Y1 max, sinc min)
searched numerically. Usage: python3 testdata/arb_points.py   (rows to stdout, extrema to stderr)"""
import sys
import math
G = 0.5772156649015329
def J1(x):
    s, t, k = 0.0, x/2, 0
    while True:
        s += t
        k += 1
        t *= -(x/2)**2 / (k*(k+1))
        if abs(t) < 1e-18 and k > x: break
    return s
def H(n): return sum(1.0/j for j in range(1, n+1))
def Y1(x):
    s, t, k = 0.0, x/2, 0
    while True:
        s += (-1)**k * ((-G + H(k)) + (-G + H(k+1))) * (x/2)**(2*k+1) / (math.factorial(k)*math.factorial(k+1))
        k += 1
        if k > x + 20 and abs((x/2)**(2*k+1)/(math.factorial(k)*math.factorial(k+1))) < 1e-18: break
    return -2/(math.pi*x) + 2/math.pi*math.log(x/2)*J1(x) - s/math.pi
def refine(f, a, b, sign):
    g = (math.sqrt(5)-1)/2
    c, d = b-g*(b-a), a+g*(b-a)
    for _ in range(80):
        if sign*f(c) > sign*f(d): b = d
        else: a = c
        c, d = b-g*(b-a), a+g*(b-a)
    return f((a+b)/2)
SPAN = 16.384
j_min = refine(J1, 5.0, 5.7, -1); j_max = refine(J1, 1.6, 2.1, +1)
y_max = refine(Y1, 3.4, 4.0, +1); y_lo = Y1(0.234)
s_min = refine(lambda u: math.sin(math.pi*u)/(math.pi*u), 1.2, 1.7, -1)
def sinc(x):
    u = 40*(x-0.5)
    return 1.0 if u == 0 else math.sin(math.pi*u)/(math.pi*u)
def stair(k): return k/7
L = {
 "AmpAlt":  lambda x: (1 + math.sin(90*x)*math.exp(4*(x-1)))/2,
 "AttAlt":  lambda x: (1 + math.sin(90*(1-x))*math.exp(4*(-x)))/2,
 "StairDn": lambda x: stair(7 - min(int(x*8), 7)),
 "StairUd": lambda x: stair((lambda k: k if k < 8 else 15-k)(min(int(x*16), 15))),
 "StairUp": lambda x: stair(min(int(x*8), 7)),
 "BesselJ": lambda x: (J1(SPAN*x) - j_min)/(j_max - j_min),
 "BesselY": lambda x: (Y1(0.234 + SPAN*x) - y_lo)/(y_max - y_lo),
 "Sinc":    lambda x: (sinc(x) - s_min)/(1 - s_min),
 "ExpFall": lambda x: (16383**(1-x) - 1)/16382,
 "ExpRise": lambda x: (16383**x - 1)/16382,
 "Gauss":   lambda x: math.exp(-12.5*(x-0.5)**2),
 "HSine":   lambda x: (1 - math.cos(2*math.pi*x))/2,
 "Log":     lambda x: math.log(1+19*x)/math.log(20),
 "Lorentz": lambda x: 1/(1+((x-0.5)/0.02)**2),
 "Ln":      lambda x: math.log(1+19*x)/math.log(20),
 "X2":      lambda x: (2*x-1)**2,
}
def code(name, i):
    v = min(max(L[name](i/8192), 0.0), 1.0)
    return math.floor(v*16383 + 0.5)


print("J1 max", j_max, "min", j_min, "Y1 max", y_max, "lo", y_lo, "sinc min", s_min, file=sys.stderr)
k16 = [k*512 for k in range(16)] + [8191]          # x = k/16 and the last sample (17)
P = {
 "AmpAlt": k16, "AttAlt": k16,
 "StairDn": [0, 1023, 1024, 2047, 2048, 4095, 4096, 6143, 6144, 7167, 7168, 8191],
 "StairUd": [0, 511, 512, 1023, 1024, 3583, 3584, 4095, 4096, 4607, 4608, 7679, 7680, 8191],
 "StairUp": [0, 1023, 1024, 2047, 2048, 4095, 4096, 6143, 6144, 7167, 7168, 8191],
 "BesselJ": [0, 100, 300, 600, 900, 1500, 2500, 3500, 4500, 5500, 6500, 7500, 8191],
 "BesselY": [0, 1, 50, 200, 500, 800, 1100, 1500, 2500, 4000, 5500, 7000, 8191],
 "Sinc": [0, 2000, 3000, 3900, 4000, 4096, 4300, 4500, 4800, 5000, 5400, 6000, 7000, 8191],
 "ExpFall": k16, "ExpRise": k16,
 "Gauss": [0, 1024, 2048, 3072, 3584, 4096, 4608, 5120, 6144, 7168, 8191],
 "HSine": [0, 512, 1024, 2048, 3072, 4096, 5120, 6144, 7168, 7680, 8191],
 "Log": [0, 1, 64, 256, 512, 1024, 2048, 3072, 4096, 5120, 6144, 7168, 8191],
 "Lorentz": [0, 2048, 3584, 3900, 4000, 4050, 4096, 4150, 4200, 4300, 4600, 5000, 6144, 8191],
 "Ln": [0, 1, 64, 256, 512, 1024, 2048, 3072, 4096, 5120, 6144, 7168, 8191],
 "X2": [0, 512, 1024, 2048, 3072, 3840, 4096, 4352, 5120, 6144, 7168, 8191],
}
for n, pts in P.items():
    assert 9 <= len(pts) <= 17, n
    print(f"        (Arb::{n}, &[" + ", ".join(f"({i}, {code(n, i)})" for i in pts) + "]),")
