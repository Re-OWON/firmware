# 47 - Record and read-out contract

The port contract for the recorder, the sample store's readers (host read-out and XY) and the slot hand-over between
them. It describes the design to be built. The design built today is described in 34-recorder.md and 35-readout.md;
section 9 lists how the two differ.

- **Executable form (not written yet):** `fpga/verify/model/record_model.py`, plain Python. Section 10 holds what its
  author needs.
- Nothing here has been simulated. The rules come from reading the design built today. Points marked OPEN are not
  checked.

Terms: an **element** is one entry of the record stream (DUAL: one sample of each channel; SINGLE: two consecutive
samples of one channel; PEAK: minimum and maximum of each channel). A **ring** is a part of the store that is written
in a circle. A **record** is what one ring holds after one trigger. Clock numbers are core clocks.

## 1. Element stream and trigger

| Signal | Rule |
|---|---|
| `rec.valid`, `rec.elem` | at most one element per clock |
| `rec.elem.idx` (17 bits) | **rises by exactly 1 (modulo 2^17) at each valid element**, also across a change of the settings. Everything below rests on this rule. The front-end bench must check it. |
| `rec.elem.fmt` | DUAL, SINGLE or PEAK. A change inside a record ends that record without a result and starts a new one |
| `trig.arm` | level, high while the recorder accepts a trigger |
| `trig.event` | one clock, at most one per rise of `arm` |
| `trig.idx` | the element that holds the trigger. It may name an element up to `TRIG_LATENCY` elements back |
| `trig.lane` | SINGLE only: which of the two samples crossed the level; 0 for a forced event |

`TRIG_LATENCY` is the latency of the trigger block (`trigger.LATENCY`, 4 clocks today). One element per clock is the
fastest stream, so it is also the largest distance in elements. The recorder has **no delay line**. Elements are
written when they arrive; the late event is covered by a margin of `TRIG_LATENCY` elements (section 3). The margin must
be taken from the trigger block's constant, never typed in a second time.

## 2. Store layout

There is one layout: `2^n` rings of `65536 >> n` bytes, ring `k` at byte `k * (65536 >> n)`.

| Mode | n | Use |
|---|---|---|
| deep | 0 | one ring, the whole store |
| normal | 1 | two rings in turn, forever |
| sequence | 1..4 | `2^n` rings filled once, then held |
| roll | 0 or 1 | one ring, never armed, never finished |

- The MCU writes `n` and a `sequence` bit. The FPGA does not compare the depth with a ring size.
- An element has 2 bytes (DUAL, SINGLE) or 4 bytes (PEAK). A ring holds `capacity = ring bytes / element bytes`
  elements.
- An element is written at position `idx mod capacity` of its ring. There is no separate write pointer. A record can
  therefore start at any position, also when the ring is not full.

## 3. Record

Settings, copied at the start of each record (all lengths in elements, exact, no hidden constant):

| Setting | Meaning |
|---|---|
| `n`, `sequence`, `roll` | layout and mode |
| `pre` | elements wanted before the trigger element |
| `post` | elements wanted after the trigger element; at least `TRIG_LATENCY` |
| `sweep` | AUTO, NORMAL or SINGLE |

Writer states:

| State | Leaves when |
|---|---|
| IDLE | a start (section 4) |
| DROP | `DROP_ELEMS` (3) elements have passed; they may still carry the old settings. HYPOTHESIS: the number is the front end's depth in elements and must be confirmed there |
| PRE | the ring holds `pre + TRIG_LATENCY` elements, or is full |
| ARMED | the event arrives. The end is then fixed: `end_idx = trig.idx + post` |
| POST | an element with `(idx - end_idx) mod 2^17 < 2^16` has been written. The comparison is "at or past the end", so it also works when the event comes late |

- Apart from DROP, every element between two records is stored. The next record may start in the clock after the slot
  manager has handled the end of the last one. There is no waiting time for readers.
- The last element is the trigger element + `post`. The first is at least `pre` elements before the trigger, if
  `pre + post + 1 <= capacity`. If it does not fit, the record is the ring: the last `capacity` elements.
- If `post < TRIG_LATENCY`, the record can end up to `TRIG_LATENCY - post` elements late.

Record information, one table entry per ring:

| Field | Bits | Meaning |
|---|---|---|
| `start` | 15 | ring position of the oldest element |
| `length` | 16 | number of elements, 1 to 32768 |
| `ref` | 15 | ring position of the trigger element. Without a trigger (a live record, or a record cut before its trigger): the position the next element would take |
| `triggered` | 1 | `ref` is a trigger element |
| `lane` | 1 | the trigger's `lane`; 0 without a trigger |
| `fmt` | 2 | format of the record |
| `n`, `ring` | 3, 4 | layout and ring number |

`start` is the next write position if the ring is full, else the position of the first element. There is no field for
the end and none for missing elements. Each reader needs one of the two ends only: XY starts at `start`, the host
window is placed from `ref`. `start` and `length` always describe elements that were really written. If a stop cuts a
deep record, `length` is smaller and `ref` does not move.

## 4. Slot manager

One operation at a time, in this order of priority: FINISH, GRANT, START. An operation takes two clocks: CHOOSE (pick
the operation and register its operands) and APPLY (write the result). Registers: `valid` per ring, `newest` (ring
number), `count` (finished rings of a sequence), `hold`, and for each reader `owned` and `ring`.

**FINISH.** Store the record information, set `valid`, set `newest`. In the same operation hand the record to every
reader that waits for it (section 5). Set `hold` if the sweep is SINGLE or if this was the last ring of a sequence.

**START.** Only if `run` = 1, no stop request, `hold` = 0 and the writer is idle.
- Next ring of a running sequence: always allowed.
- Same layout: the ring that is not `newest`; if a reader owns it, the `newest` ring; if both are owned, wait.
- New layout, a new sequence, or a deep record after a deep record: only while no ring is owned that the new record
  would overwrite. For a new layout or a sequence that means: no ring is owned at all.
- A new layout or a new sequence clears `valid` and `count`.

**Commands**
| Command | Effect |
|---|---|
| arm, run 0 -> 1, stop request 1 -> 0 | restart: a record in flight is dropped, `hold` is cleared, the settings are applied |
| run 1 -> 0 without a stop request | the record in flight is dropped; a sequence ends |
| stop request, normal | an untriggered NORMAL or SINGLE record is dropped; a triggered one and an AUTO one finish |
| stop request, deep | the record ends at once with what was written. With no element written there is no record |
| stop request, sequence | the ring in flight is dropped, `hold` is set, `count` and the finished rings stay |
| stop request, roll | no more elements are written; the live record stays readable |

`stopped` = `hold`, or a stop request with the writer idle or a frozen roll record.

## 5. Slot port (one per reader)

The reader drives `want`, `kind` and `sel`; the manager drives `grant` and `info`.

| Rule | |
|---|---|
| request | the reader raises `want`. `kind` is stable while `want` is high |
| grant | `grant` rises. `info` is valid in the first clock of `grant`; the reader copies it there |
| ownership | from the first clock of `grant` until `want` falls. No element is written into an owned ring, except the live record's own ring |
| release | the reader lowers `want`, at any time, before or after the grant. `grant` falls in the next clock |
| new request | `want` must be low for at least one clock |
| **live check** | the manager checks `want` of this very clock in CHOOSE **and** in APPLY. If it is low in either, the grant is not made. Without the check, a grant chosen for an old request could answer a new one |

| Kind | Granted |
|---|---|
| NEXT | with the first FINISH after `want` rose. While the recorder is **held**: at once with the newest record (in a sequence: ring `sel`, if `sel < count`) |
| NEWEST | at once with the newest finished record; if there is none, with the next FINISH |
| LIVE | at once with the record in flight, if it has an element. `info` is a snapshot; the ring keeps filling |

**Held** means that no FINISH can come: `hold`, or `run` = 0, or a stop request, in each case with no record in flight
that will still finish. The manager looks at this in every clock, not only when `want` rises. So a NEXT request that is
already waiting is answered when the acquisition stops. The reader does not know about `hold` at all.

There is no answer "nothing available" and no retry: an unanswered request waits.

**Duties of the readers**
- Host: lowers `want` on a release command, on arm and on a run/hold command. Only the reader releases; the recorder
  never takes a ring away.
- XY: while it waits for a grant, it lowers `want` at each frame toggle and asks again. It then sees new settings.
  Without this, XY would wait forever if the user switches to roll before a record has finished: roll never finishes.

## 6. Segment time

`seg_time` is the time from the trigger of ring 0 to the trigger of ring `sel` in core clocks (40 bits). It is 0 while
`sel >= count`. It is read **without a request**, while the sequence is held; the MCU writes `sel` and reads. It comes
from the record table, not from the granted record. The time is taken at the trigger event, not at the end of the
record.

## 7. Host read-out

States: IDLE, WAIT (`want` high, no grant), OWNED. `ready` is a register, not a state. A command (take, release,
re-window, arm, run/hold) acts in every state and wins over anything else in the same clock. A re-window acts only in
OWNED; it places the window again on the same record.

**Window.** One signed row, `win_offset`, in samples per channel:

    first sample = trigger sample + win_offset          (modulo the ring)
    trigger sample = ref                 DUAL
                   = 2 * ref + lane      SINGLE
                   = 2 * ref             PEAK

The FPGA has one adder and no `depth` row. The MCU computes the row from its own `start`, `depth` and `post`:

    win_offset = (start - depth - 1) + distance

`start - depth - 1` is the offset from the end of the record. `distance` leads from the trigger to that end:

| Record | DUAL | SINGLE | PEAK |
|---|---|---|---|
| triggered | post + 2 | 2 * post + 2 | 2 * post + 3 |
| not triggered, live | 1 | 0 | 1 |

`post` is in elements. The MCU reads `triggered` after the take; only a stopped deep record can surprise it, and a
re-window corrects that.

**Full ring in SINGLE.** The trigger sits on one of two samples of its element, but the ring starts and ends on whole
elements. A window as long as the ring would therefore take its first sample from the other end of the record when
`lane` = 0. The window is made **one sample shorter** and starts one sample later: `win_offset + 1`, length
`ring samples - 1`. This is a decision of the MCU; the model has it as the switch `short_full_window`, default on. When
it is off, the window ignores `lane`, has the full length, and the trigger moves by one sample from record to record.

**Zip.** The row `zip_m1` holds the ratio - 1. 0 passes samples through. Else each group of `zip_m1 + 1` samples gives
its maximum, then its minimum. Groups start at the first sample of the window. In SINGLE **a group may have an odd
number of samples** and may start or end in the middle of an element.

**FIFO.** 1024 words of 16 bits, one word per bus read:

| Record | zip off | zip on |
|---|---|---|
| DUAL, PEAK | (CH1, CH2) | (max CH1, max CH2), then (min CH1, min CH2) |
| SINGLE | (sample n, sample n + 1) | (max, min) |

The low byte is the first item. `ready` rises when the FIFO holds min(`win_words`, 1000) words, and falls with every
command. After `ready` the FIFO keeps filling, so any number of words can be read.

**What the MCU can read after a grant:** `start`, `length`, `ref`, `triggered`.

## 8. Values that the implementation may choose

The number of clocks from a request to its grant (at most 8 when the manager is idle and the record exists), the fetch
rate (at least one store word per 8 clocks), and the clock in which `ready` rises. Benches must not test these exactly.

## 9. Differences from the design built today

Each one has a short name. The comparison runner prints these names. A difference that fits none of them is an error.

| Name | Today | This contract |
|---|---|---|
| `lossless` | 35 elements are dropped at each start and the end is seen 34 elements late | 3 dropped, the end is seen at once. Records can start earlier and hold more elements before the trigger; a record stopped or read live holds up to 34 newer elements; a record that was dropped just before its end now finishes |
| `margin` | the trigger is armed with 32 + 8 elements above `pre` | `TRIG_LATENCY` above `pre` |
| `exact_lengths` | `pre + 16`, `post + 7`; halved by the FPGA in SINGLE and PEAK | the rows are the lengths |
| `one_layout` | the first element of a record is at position 0 | at `idx mod capacity`. The ring number can differ, too |
| `info_ref` | `trig_elem`, `length`, `short`; a cut deep record is placed by its missing elements | `start`, `length`, `ref` |
| `want_grant` | "nothing available" and a new try every 64 clocks | the request waits |
| `next_kind` | a run-mode take inside a sequence gets the last finished ring | the ring that finishes next |
| `next_in_hold` | the reader picks the kind when the command comes | the manager decides in every clock |
| `short_full_window` | a full-ring SINGLE window has the full length; the trigger moves by one sample | one sample shorter, trigger fixed |

## 10. For the model

Nothing in this section is part of the contract. File names are relative to `fpga/`.

### 10.1 Rows to have in the self-test
Each row must fail when its rule is switched off.

| Rule | Row |
|---|---|
| record information | stop a deep record after its trigger: XY reads only written elements, and the host window keeps the trigger at the same index |
| XY waiting in roll | no finished record, XY waits for NEWEST, switch to roll: at the next frame toggle XY asks again (LIVE) and gets a grant |
| release at arm | the host owns a ring, arm: `want` falls, the ring is free, no further FIFO word |
| NEXT against hold | NEXT waits, then the acquisition stops, or a SINGLE sweep ends: granted at once |
| live check | `want` falls in CHOOSE or in APPLY and rises again one clock later with another kind: the new request gets no old answer |
| odd zip | SINGLE, ratio 3 and 5, odd first sample |
| lossless | the distance between two records is only DROP and the manager's clocks |
| margin | event with latency 0 and 4, one element per clock: at least `pre` elements before the trigger |
| wrap | `idx` passes 2^17 inside a record; a record that starts at the last ring position |
| segment time | read at each `sel` while held, with no request ever made |
| full SINGLE ring | `lane` 0 and 1 with `short_full_window` on: only record samples, one trigger index; off: the index moves by one |

### 10.2 The design built today, in formulas
| Item | Formula | Where |
|---|---|---|
| delay | 32 elements in the line, then two registers: with one element per clock the last written `idx` is 34 behind the input | `hds307s/recorder.py` `_delay_line`, `_write_stage`; `SD_LAG` in `verify/recorder/tb_recorder.v:207` |
| dropped at the start | `SKIP` = 35 delayed elements; `GRACE` = 8 clocks after a finished record | `hds307s/recorder.py` `Recorder` |
| `pre`, `post` | row, or row / 2 in SINGLE and PEAK; arm at `pre + 16 + 8` elements in the ring, last element = trigger + `post + 7` | `_arm_and_lengths` |
| deep | DUAL depth > 16384; SINGLE depth > 32768 or 0; PEAK depth > 16384 or 0 | `_layout_request` |
| start ring | a FREE ring, else the oldest one that no reader owns | `_start_rule` |
| take answer | take in clock t, `ack` and `none` in t + 2, `info` in t + 3; `none` is tried again after 64 clocks | `_reader_take`, `_reader_answer`; `hds307s/readout.py` `RETRY` |
| window, first sample | `end = start_elem + length + short`; DUAL `end + win_start - depth`; PEAK `2 * end + win_start - depth`; SINGLE as PEAK, minus 1 if `lane` = 0 and the depth is below the ring | `hds307s/readout.py` `end_elem`, `first_cin`; the same formula in `verify/readout/tb_readout.v:124` |
| depth 0 | 65536 samples | as above |
| `zip` row | 0 and 1 = pass, else the ratio itself (the contract row holds ratio - 1) | `hds307s/readout.py`, `mode` |
| `ready` | min(`win_len` + 1, 1000) outputs in both FIFOs | `hds307s/readout.py`, `thr` |

To translate the bench settings: `pre_new = pre_old + 16`, `post_new = post_old + 7` (after the halving), `zip_m1 =
max(zip - 1, 0)`. Then the trigger element and the last element of each complete record must be equal in both designs.
The first element may only be earlier in the model.

### 10.3 Existing stimuli
| Bench | Runs | Last line |
|---|---|---|
| `verify/recorder/tb_recorder.v` | default; `-Ptb_recorder.SLOTS=1` on the deep build; `-Ptb_recorder.DEEPRT=1` | `RESULT ok=<n> bad=<n>` (`bad=0` = pass) |
| `verify/readout/tb_readout.v` | default; row groups by `+rows=<hex mask>` | `RESULT ok=<n> bad=<n>` |

`verify/recorder/verify.sh` and `verify/readout/verify.sh` show how the Verilog and `fields.vh` are made and started
(`run_tb`). They run on the build host. Each prints a `VERDICT` line at the end.

- Stream data: lane `l` of element `x` is `h(x, l)`, `tb_recorder.v:48` and the same function in `tb_readout.v:46`.
  Neighbouring elements differ, so a value can be checked against an expected `idx`; the value alone does not give the
  `idx`.
- Trigger: `tb_recorder.v` fires 0 to 39 clocks after the arm rise (`$random`), `tb_readout.v` after 20. `idx` is the
  one of about 4 clocks earlier (`hist[3]`), so it can lie before the arm rise.
- The benches use `$random` inside, so the stimulus cannot be rebuilt in Python. It must be recorded.

### 10.4 Proposed way to compare (OPEN: not tried)
1. A second top module, `verify/model/tap.v`, reads the bench's signals by their hierarchical names and writes a trace
   file. The benches stay unchanged. OPEN: that the simulator accepts two top modules with the options of `run_tb`.
2. Trace: element runs (clock, first `idx`, `fmt`, count), events, changes of settings and commands, store write runs,
   finished records with their information, take answers, FIFO reads (channel, value). In the write clock the `idx` of
   the element being written is `dut.dut.last_idx` in `tb_recorder.v` and `rec.dut.last_idx` in `tb_readout.v`. The tap
   should also check the data against `h(last_idx, lane)`. OPEN: that this register keeps its name in all builds;
   `dut.dut.phase` is already used by the bench.
3. A Python runner replays the trace into the model, pairs the records by the trigger's `idx`, and compares sample by
   sample index: last element, first element, content, take answers, FIFO values. Each difference gets a name of
   section 9 only if a rule for that name predicts its size; else the runner fails.
4. The events in the trace were requested by today's `arm`. The model arms earlier, so it should accept each of them.
   An event that the model does not accept is an error.

Kinds for the replay: NEWEST_DONE and, on the XY port, NEWER_THAN -> NEWEST; NEWER_THAN and DONE_ELSE_FILLING of the
host -> NEXT; FILLING -> LIVE. A `none` in the trace corresponds to "no grant until then"; the replay then lowers `want`
if the bench gave up. OPEN: `tb_recorder.v` also makes DONE_ELSE_FILLING takes on the XY port, and expects a live record
as the answer when none has finished. The contract has no such kind; list these rows under `want_grant`.

### 10.5 Open points
- `DROP_ELEMS` = 3: count the elements in flight in the front end after a change of the settings.
- `idx` rises by 1 at each element: no bench checks it yet at the front end's output.
- NEXT while held and nothing has finished, but an AUTO or triggered record is still running under a stop request: the
  text says wait for that FINISH. Today the reader gets the live record.
- `tb_recorder.v` and `tb_readout.v` reach roll with depths that fit one ring. Whether roll needs `n` = 0 depends on the
  depths the MCU uses.
- Clock counts of the two-clock operations are a design choice, not a measurement.
