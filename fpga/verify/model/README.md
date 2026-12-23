# Record model

`record_model.py` is the executable form of `docs/47-record-contract.md`: plain Python, one call per clock. `selftest.py` runs it
(`python3 fpga/verify/model/selftest.py`, last line `RESULT model ok=<n> bad=0`). The count, 92, is in `checks.tsv`:
42 rows with the contract's rules, 44 rows with a fault in the model, and 6 runs of all commands and requests (`PORT_RUNS`).

The self-test shows that the rules fit together and that each one is needed. It does not show that the front end keeps its side
(docs/47 section 1); of that side the front-end bench checks `idx`, and the bench of front end and trigger
(`verify/trig_align/`) checks the distance of `trig.idx` in every event.

Nothing here is part of the contract. File names are relative to `fpga/`.

**Names in the model.** `SlotPort` stands for the take port and for `seg_sel` (`sel`). It keeps `grant` as a level until
`want` falls; its first clock is the clock of `done`, and `info` is `record`. `Recorder.record_no` only lets the model
check that nobody writes into an owned ring.
`Recorder.op` is the operation in APPLY; for START and FINISH this is the strobe of the design. The model looks at `run`,
`stop` and the restart one clock later than the design (docs/47 section 4.2): it cancels a START or FINISH where the design does
not set the strobe.

The model's writer states are IDLE, DROP, PRE, ARMED, POST and ENDED; the design's are IDLE, WAIT, FILL, ARMED, POST and ENDED
(docs/47 section 3). DROP is WAIT while the settling time runs; PRE is the rest of WAIT and FILL. The model keeps the end of a
record as a number (`end_idx`) and compares it; the design counts the missing elements (`missing`). Only the ports are compared.

## Rows to have in the self-test

Each row must fail when its rule is switched off. `selftest.py` has these rows (some of them as two) and does both runs: the row with the rule, and the row with each of its faults (the fault list of a row is in `ROWS`).

| Rule | Row |
|---|---|
| record information | stop a deep record after its trigger: XY reads only written elements, and the host window keeps the trigger at the same index |
| `triggered`, stop before the event | deep stop before the trigger: `triggered` = 0, and the window counts from the next position |
| `triggered`, stop after the event | the event is one element ahead, the deep stop comes before that element: `triggered` = 0 |
| event ahead | decimated DUAL and PEAK, `trig.idx` one ahead: trigger element and last element exact |
| XY waiting in roll | no finished record, XY waits for NEWEST, switch to roll: at the next frame toggle XY asks again (LIVE) and gets a grant |
| `xy_on` in READ | `xy_on` = 0 written in the middle of a record: the record is read to its end, XY rests at the next frame toggle and asks no more |
| `xy_on` while waiting | `xy_on` = 0 written while XY waits: `want` stays high until the next frame toggle, then falls |
| XY draws at the grant | a record that finishes in the middle of a frame is drawn without a further frame toggle |
| XY empty plane | SINGLE, PEAK, DUAL with a channel off: the plane is cleared, no dot, ring released; DUAL with both channels on: dots |
| release at arm | the host owns a ring, arm: `want` falls, the ring is free, no further FIFO word |
| release at run/hold | the same with a run/hold command |
| release before the grant | the host waits, release: no grant comes at the next FINISH |
| `fresh` | a FINISH while `want` is low: NEXT is granted at once, a second NEXT waits for the next FINISH |
| `fresh` after an overwrite | the unread newest record is overwritten: NEXT waits, it does not get the older ring. Once with the host as the owner of the older ring, once with XY |
| START clears `valid` | NEWEST during a record that overwrites the only finished ring waits for its FINISH |
| NEXT against hold, stop request | NEXT waits, stop request drops the untriggered record: granted at once |
| NEXT against hold, run 1 -> 0 | the same with run 1 -> 0 |
| NEXT against hold, `want` while held | `want` rises while held, the newest record was read before: granted at once |
| NEXT against hold, sequence | held sequence: ring `sel`; `sel >= count` waits until `sel` is changed |
| LIVE in a sequence | each reader takes the ring in flight as LIVE, then `fmt` changes: the ring is written again only after the release. If the record finishes instead, the next ring begins at once |
| live check, CHOOSE | `want` falls in the clock of CHOOSE and rises again one clock later with another kind: no old answer |
| live check, APPLY | the same with `want` falling in the clock of APPLY |
| stop wait | stop request during a triggered record, NEXT with `fresh` = 0: granted with its FINISH, not before |
| run 1 -> 0 drops the record in flight | run falls in each clock around the end of ring 1 of a sequence, a stop request follows: `seg_count` includes the ring exactly if its FINISH came before the fall, is the same at `stopped`, and stays |
| `stopped` is final | a stop meets a sequence ring that has ended and waits for its FINISH: `stopped` rises with `count`, not before. A frozen roll record counts as stopped |
| deep record nobody was given, request | deep, the host is busy at the FINISH: the next record waits, the request gets the finished one; roll and an arm end the waiting |
| deep record nobody was given, stop | stop request, and run 1 -> 0, after a deep FINISH: the finished record stays |
| stop in AUTO | stop request: a record without a trigger is dropped at once, a triggered one finishes within `post` elements |
| odd zip | SINGLE, ratio 3 and 5, odd first sample |
| window of two channels | DUAL and PEAK, zip ratio 1 and 3, first after the grant, then after a re-window to another offset and the other ratio: which channel and which half of an element each byte of a FIFO word is |
| lossless | the distance between two records is only the manager's clocks |
| drop after a restart | elements with the old settings during `SETTLE_CLOCKS`, at one element per clock and decimated: none is in the record |
| margin | event with latency 0 and `TRIG_LATENCY`, one element per clock: at least `pre` elements before the trigger |
| change of `fmt` | the format and the lengths change inside a record: that record is dropped, the next one has the new lengths and only new elements |
| small `post` | `post` = 0 with a late event: the record ends, the trigger position is exact |
| wrap of `idx` | `idx` passes 2^17 inside a record |
| wrap of the ring | a record that starts at the last ring position |
| segment time | read at each `sel` while held, with no request ever made |
| full SINGLE ring | `lane` 0 and 1 with `short_full_window` on: only record samples, one trigger index; off: the index moves by one |

## Port values of each clock (`vectors.py`)

The runs of the self-test can write what each port of the recorder's parts shows in each clock. A bench of one part plays
the inputs and compares the outputs, so the parts can be built and tested apart from each other.

    python3 fpga/verify/model/selftest.py --vectors DIR [ROW ...]

- One file per model run, `DIR/<row>.<number>.vec`. Without a row name it writes all rows of the self-test and the
  `PORT_RUNS`. `port_commands` puts every command in each clock around a FINISH,
  `port_restart` puts a restart in the clocks before, in and after each `start` and `finish`,
  `port_random_<seed>` mixes commands, settings, requests and formats. These are the main test of a part.
- The first line has the column names, then there is one line per clock, values separated by one space. The first column,
  `clock`, is a decimal number. The others are the ports of `SlotManagerPorts`, `RecordWriterPorts` and
  `SegmentTablePorts` with their names in `iface.py`, and their values are hexadecimal with all digits of the port. The
  emitted Verilog has the same names with `__` in place of the dot.
- Signals that connect two parts have one column. `writer.*` is `control.*` at the writer; `writer.finish` and
  `writer.ring` are `finish` and `ring` at the table. `table.*` is `access.*` at the table.
- If some bits of a value are undefined, a second number of the same length follows after a slash; its ones are the undefined bits.
  At an input the bench may drive any value there, at an output it does not compare them.
- Before the first line the part is in its power-up state. For each line the bench drives the inputs, compares the
  outputs of the same line before the clock edge (`access.rd_extent` follows `access.rd_ring` in the same clock) and
  then gives one clock edge. There is no delay to add: `run`, `stop_req` and `restart` are already in the
  design's clock.
- The outputs of a part never change the inputs in the file. So the first line that differs shows the fault, and the
  lines after it say little.
- `verify/model/replay.py BLOCK DIR [BLOCK DIR ...]` makes the bench files of a block from these vectors, for the record writer,
  the slot manager, the segment table or the three blocks connected (`record_capture`); `tb_replay.v` plays them. The check
  that no output follows an input of the same clock leaves out `access.rd_extent` of the segment table (section 4.2, the one
  exception). `slot_manager/tb_slot_manager.v` keeps only the race rows: the orders of take, finish and restart around a
  FINISH, which the vectors hardly reach.
- Next to the blocks `tb_replay.v` runs the port rules of `port_rules/port_rules.v` on the signals between the slot manager and
  the writer: strobes, `start` only while idle, `finish` only after the end, a stable `extent`, `ring` and `mode` change only
  after `start`. For the three blocks connected, one `owned_ring_rule` per reader adds: no `we` into a ring that a reader owns,
  unless it has it as LIVE of the record in flight (section 4, START).
- The files are made when they are needed and are not kept in the repository (all rows: about 360000 lines, 70 MB).
