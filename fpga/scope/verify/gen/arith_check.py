"""Checks by calculation, without a simulation, that the number formats chosen for the signal
generator (gen_core.py) are right. The formulas are written out again here; only the constants of
the noise source come from gen_core.py. That the block computes these formulas: tb_gen.v.
  interpolation  one signed product, + 4, >> 3 = the exact step rounded with a tie upwards, for all
                 differences of two points and all weights
  period         the noise sequence repeats after 2^65 - 1 bits and not earlier
  amplitude      rms per noise level: all patterns against 200000 words from the seed, within 1 %
In fpga/: python -m scope.verify.gen.arith_check. Last line ARITH_CHECK PASS|FAIL, exit 0|1|2 (usage)."""
import math
import sys

from scope.gen_core import Noise

ORDER, TAP, WORD, SEED = Noise.ORDER, Noise.TAP, Noise.WORD, Noise.SEED
FACTORS = {65: (31, 8191, 145295143558111)}[ORDER]     # the prime factors of 2^65 - 1
WORDS = 200000


def interpolation():
    def magnitude_first(d, w):                              # a tie goes towards the higher code
        return (d * w + 4) >> 3 if d >= 0 else -((-d * w + 3) >> 3)
    # left: the adder of gen_core.py, which gets the product without its bits 1:0
    return all(((d * w >> 2) + 1) >> 1 == magnitude_first(d, w) for d in range(-16383, 16384) for w in range(9))


def is_prime(n):
    return n == 2 or n > 2 and n % 2 == 1 and all(n % k for k in range(3, math.isqrt(n) + 1, 2))


def power_of_x(e):
    """x^e modulo x^ORDER + x^TAP + 1 over GF(2), a polynomial as an integer"""
    result = 1
    for bit in bin(e)[2:]:
        # squaring = a 0 between any two coefficients
        square = int(bin(result)[2:], 4)
        result = square << (bit == "1")
        while result.bit_length() > ORDER:
            top = result.bit_length() - 1
            result ^= (1 << top) | (1 << top - ORDER + TAP) | (1 << top - ORDER)
    return result


def period():
    """the sequence b[n] = b[n - ORDER + TAP] ^ b[n - ORDER]: x has the order 2^ORDER - 1, so the
    polynomial is primitive and the sequence has this period from every seed but 0. It is odd, so
    taking WORD = 32 bits per clock does not shorten it"""
    full = 2 ** ORDER - 1
    return (math.prod(FACTORS) == full and all(map(is_prime, FACTORS)) and 0 < SEED < 2 ** ORDER and full % 2 and WORD == 32
            and power_of_x(full) == 1 and all(power_of_x(full // q) != 1 for q in FACTORS))


def amplitude():
    """Over a period every WORD-bit pattern comes equally often (WORD <= ORDER), so the 4 bytes are
    independent and uniform: their sum has the distribution counted here, that of any other source
    of uniform words"""
    count = {0: 1}
    for _ in range(4):
        new = {}
        for total, n in count.items():
            for byte in range(256):
                new[total + byte] = new.get(total + byte, 0) + n
        count = new
    history, seen = SEED, {}
    for _ in range(WORDS):
        fresh = (history ^ history >> TAP) & (1 << WORD) - 1
        history = history >> WORD | fresh << ORDER - WORD
        total = sum((history >> ORDER - WORD).to_bytes(4, "little"))
        seen[total] = seen.get(total, 0) + 1

    def rms(hist, shift):
        return math.sqrt(sum(n * (total - 510 >> shift) ** 2 for total, n in hist.items()) / sum(hist.values()))
    ok = True
    for level in range(1, 8):
        want, got = rms(count, 7 - level), rms(seen, 7 - level)
        ok = ok and abs(got / want - 1) < 0.01
        print("INFO noise level %d: rms %.3f codes over a period, %.3f over %d words" % (level, want, got, WORDS))
    return ok


if __name__ == "__main__":
    if sys.argv[1:]:
        print(__doc__, file=sys.stderr)
        sys.exit(2)
    good = True
    for name, test in (("interpolation", interpolation), ("noise period", period), ("noise amplitude", amplitude)):
        ok = bool(test())
        good = good and ok
        print("%s %s" % ("OK " if ok else "BAD", name))
    print("ARITH_CHECK %s" % ("PASS" if good else "FAIL"))
    sys.exit(not good)
