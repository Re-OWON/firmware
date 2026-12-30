"""Two's-complement sign helpers shared by the host-side verify models (v3stim/truth.py s16 / s8
and trigger/ref_model.py sx8). Import with the script dir of the caller on sys.path:
    sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))  # -I
    from signs import s8, s16
s8 and sx8 (ref_model.py) are the same function: mask to 8 bits, then sign-extend; s16 masks to
16 bits the same way, so every caller passes a 16-bit word."""


def s8(x):
    """The 8-bit two's-complement value of the low byte of x."""
    x &= 0xFF
    return x - 0x100 if x & 0x80 else x


def s16(x):
    """The 16-bit two's-complement value of the low 16 bits of x."""
    x &= 0xFFFF
    return x - 0x10000 if x & 0x8000 else x
