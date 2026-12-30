# trig_align/ - bench of front end and trigger together

`tb_trig_align.v` runs the emitted front end and trigger connected by `raw` (`emit_tb.py`) and checks, at every trigger event,
the distance d = `trig.idx` - (idx of the newest rec element), taken as a signed 17-bit number: it lies in
[-LATENCY, TRIG_AHEAD]. LATENCY, REC_D and TRIG_AHEAD come from `trig_align_n.vh`, which `emit_tb.py` writes.

For a step on the input that crosses the level: the crossing beat is k beats before the last beat of its element (D beats long),
the element leaves k + 1 + REC_D clocks after the beat and the event LATENCY clocks after it. So d = +1 if
LATENCY < k + 1 + REC_D, else d = -floor((LATENCY - 1 - REC_D - k) / D).

Independent of idx: the pads are flat low, then one step to a value above the level that stays. `trig.idx` must be the idx of the
first rec element that holds the new value (PEAK: as the maximum of the source channel). SINGLE: `trig.lane` must be the first
lane of that element that holds it.
