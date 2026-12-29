# xy/ - bench of the XY plane writer

`tb_xy.v` runs the xy block (take port, plane writes) with the real store and compares it with the XY reader of the record model
and the dot formula of `docs/developer/47-record-contract.md`. `../model/readers.py` writes the steps (`bench.txt`); numbers are
hexadecimal:

    clock TOGGLE SETTINGS DONE RECORD WANT KIND XY FRONT
                           one clock with these inputs, TOGGLE = 1: `frame` changes its level.
                           After its edge: `want`, `kind` (if `want` is 1), `xy` and `front`
    idle CLOCKS            nothing happens: `want`, `kind`, `xy` and `front` as before
    draw LIMIT PERIOD ROW*200 comes in the clock after the grant. `want` falls within LIMIT clocks;
                           meanwhile a frame toggle every PERIOD clocks (0 = none); the shown plane
                           does not change. Then the plane that is not shown: bit b of ROW r = the
                           bit at xy_addr 100 * r + b

The bench keeps both planes as the compositor does. Before each draw all bits of the hidden plane are unknown: each must be
written. Settings and record hold random values in each clock in which the block has no reason to look at them. In every clock: no
plane write and no store read while `want` is 0 or before the grant; `xy_addr` is at most 19999.
