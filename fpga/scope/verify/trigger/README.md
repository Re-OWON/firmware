# trigger/ - benches and reference model of the trigger

`verify.sh` runs three testbenches on a build with small counters (`emit_tb.py`), the damages, and a quick synthesis of the
full-size build:

| run | what it shows |
|---|---|
| `block` | `tb_trigger.v`: arm and event logic, levels, means, auto timeout, force, holdoff |
| `block_short` | the same without its holdoff row of 2^20 clocks (for the damages) |
| `ref` | `tb_trigger_ref.v`: replays the vectors of `ref_model.py`, a cycle model of every trigger type |
| `spi` | `tb_trigger_spi.v`: replays `mcu/testdata/trigger_spi.txt`, SPI words at clock periods of 16 clocks to 1 ms with the hits that the firmware's decoder gives (`mcu/scope-core/src/serial_rows/spi_pause.rs`), and the first word after a settings write. `spi_file.py` compares the same hits with the pause rule of `ref_model.py` |
| `spi_short` | the same up to a period of 1 us (for the damages) |

`ref_model.py` needs `mcu/testdata/trigger_serial.txt`. `verify.sh` also regenerates the vector file (12 MB, not published) that
the firmware's host test replays; where the stored copy is in the tree, a difference fails the run.

## What a match of design and model shows

- Types 0 to 5: `Model` has another structure than the design (elapsed times are beat differences, not a down-counter) but the same
  rules (zones per sample, start of the timer, runt depth, window band). Random vectors show that the two agree, not that the
  rules are right.
- Type 6: `SerModel` works at counter level, with the dividers and flags of `fpga/scope/trigser.py`. What it does with a random
  vector is compared with `ser_scan`, which reads the frames off the line by the rules of `docs/developer/33-trigger.md`: beat numbers, no
  counters. The two share the SPI pause rule (`spi_pause.py`), so a wrong pause rule does not show in the random rows: only the
  rows with written expectations and the `spi` run show it.
- That the rules are the wanted ones is shown by the rows with written expectations, and for type 6 also by the vectors of the
  firmware's host test.
- Not modelled, checked by `tb_trigger.v`: relative levels, running means, auto sweep, `trig_seen`.

## How ref_model.py works

Every generator appends rows to one list (class `Row`): the settings, the clock entries, the check group and, where they are written
down, the expected events. `main()` replays the list on one model, whose state carries over from row to row as in the design, and
writes the files. A model that misses a written expectation ends the script with an error, after the files are written.

Clock convention: clock entry t (beat, arm, cmd_force, settings) is driven before rising edge t. Every expected trigger position is
the index of a sample (beat); its event is seen after edge beat + EV, with idx = beat mod 2^17. EV comes from the constant LATENCY:
a trigger with another latency needs only that number changed (for `tb_trigger.v` too, through `ref_n.vh`). The vector file of the
firmware follows the same EV (its E lines name the beat EV clocks back).

Settings change at the start of a row. The random and the directed rows of the types 0 to 5 change them with arm low and then drive
flat / high / low samples; `armed_writes()`, `restart_rows()`, `cfg_change_rows()` and the random serial rows change them next to an
edge or inside a frame, with arm high. Two writes are at least 5 clocks apart here. In the chip they are at least 10 clocks apart
(`WRITE_GAP_MIN` of `fpga/scope/iface.py`), so that a write inside the blanking of the one before it does not occur.
`threshold_rows()` and `threshold_random()` (`threshold_rows.py`) write threshold rows only (`thresholds_only`), which restart nothing; every other row
counts as a write of another trigger row. The file for the firmware's host test has no such rows.

## Vector files read by tb_trigger_ref.v

    ref_clk.hex ([7:0] lane a, [15:8] lane b, [16] single, [17] arm, [18] cmd_force, [19] vector
    start, [20] event, [21] lane, [22] forced, [39:24] vector), ref_set.hex (per vector: [3:0]
    trig_type, [35:4] time, [67:36] holdoff, hi1 lo1 hi2 lo2 from bit 68 (8 bits each), [100] source,
    [101] slope, [191:128] ser_pattern, [255:192] ser_mask, [270:256] ser_cfg, [295:288] check group:
    0 or the number of a group of rows with written-out expectations, ref_model.py G_*, [296]
    qualifier on, [297] qualifier level low, [298] threshold rows only are written), ref_n.vh. One "BAD" line per mismatch, RESULT at the
    end. The type 6 vectors (from REF_SER_START on) start from one rst clock (the model restarts from
    power-up there).

`tb_trigger_ref.v` drives clock entry t before rising edge t and checks the event register at the falling edge after it: beat
t - (REF_LATENCY - 1) and its idx. The type 6 vectors (from REF_SER_START on) start from one `rst` clock, because the model restarts
from power-up there.
