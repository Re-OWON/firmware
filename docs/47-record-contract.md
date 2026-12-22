# 47 - Record and read-out contract

The port contract for the recorder, the sample store's readers (host read-out and XY) and the slot hand-over between
them. It describes the design to be built. The design built today is described in 34-recorder.md and 35-readout.md;
section 9 lists how the two differ.

- **Executable form:** `fpga/verify/model/record_model.py`, plain Python, one call per clock. Check it with
  `python3 fpga/verify/model/selftest.py` (last line `RESULT model ok=<n> bad=0`).
- The rules come from reading the design built today. The self-test shows that the rules fit together and that each one
  is needed. It does not show that the front end keeps its side (section 1); of that side the front-end bench checks `idx`.
  Points marked OPEN are not checked.

Terms: an **element** is one entry of the record stream (DUAL: one sample of each channel; SINGLE: two consecutive
samples of one channel; PEAK: minimum and maximum of each channel). A **ring** is a part of the store that is written
in a circle. A **record** is what one ring holds after one trigger. Clock numbers are core clocks.

## 1. Element stream and trigger

| Signal | Rule |
|---|---|
| `rec.valid`, `rec.elem` | at most one element per clock |
| `rec.elem.idx` (17 bits) | **rises by exactly 1 (modulo 2^17) at each valid element**, also across a change of the settings. Everything below rests on this rule. The front-end bench checks it at every valid element (`fpga/verify/frontend/tb_frontend.v:109`) |
| `rec.elem.fmt` | DUAL, SINGLE or PEAK. A change inside a record ends that record without a result and starts a new one |
| `trig.arm` | level, high while the recorder accepts a trigger |
| `trig.event` | one clock, at most one per rise of `arm` |
| `trig.idx` | the element that holds the trigger. Counted from the newest element delivered up to and including the event's clock, it lies between `TRIG_LATENCY` elements **behind** and `TRIG_AHEAD` (1) element **ahead** |
| `trig.lane` | SINGLE only: which of the two samples crossed the level; 0 for a forced event |

`TRIG_LATENCY` is the latency of the trigger block (`trigger.LATENCY`, 4 clocks today). One element per clock is the
fastest stream, so it is also the largest distance in elements. The recorder has **no delay line**. Elements are
written when they arrive; the late event is covered by a margin of `TRIG_LATENCY` elements (section 3). The margin must
be taken from the trigger block's constant, never typed in a second time.

The trigger is **ahead** when an element takes longer than the trigger block (decimation, PEAK): the trigger block looks
at raw samples and names the element that is still being formed. The bound of 1 holds because the element before that one
has already been delivered: the front end delivers an element 2 clocks after its last sample, and the event comes 4
clocks after its sample. It comes from reading; the front-end bench must check it.

The trigger block also makes the event of the AUTO sweep, after its own timeout. The recorder has no timer and sees no
difference between a forced and a real event.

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
  elements. Bytes of an element, lowest address first:

| Format | Bytes | Samples per channel in a ring |
|---|---|---|
| DUAL | CH1, CH2 | ring bytes / 2 |
| SINGLE | sample n, sample n + 1 | ring bytes |
| PEAK | CH1 minimum, CH1 maximum, CH2 minimum, CH2 maximum | ring bytes / 2 (minimum and maximum count as two samples, minimum first) |

- An element is written at position `idx mod capacity` of its ring. There is no separate write pointer. A record can
  therefore start at any position, also when the ring is not full.

## 3. Record

Settings, copied at the start of each record (all lengths in elements, exact, no hidden constant):

| Setting | Meaning |
|---|---|
| `n`, `sequence`, `roll` | layout and mode |
| `pre` | elements wanted before the trigger element |
| `post` | elements wanted after the trigger element; `TRIG_LATENCY` to `capacity - 1` |
| `sweep` | AUTO, NORMAL or SINGLE |

Writer states:

| State | Leaves when |
|---|---|
| IDLE | a start (section 4) |
| DROP | `SETTLE_CLOCKS` clocks have passed since the restart, and after them one more element. Used only for the first record after a restart (section 4) or after a change of `fmt`; every other record goes from IDLE straight to PRE |
| PRE | the ring holds `pre + TRIG_LATENCY` elements, or is full |
| ARMED | the event arrives. The end is then fixed: `end_idx = trig.idx + post` |
| POST | an element with `(idx - end_idx) mod 2^17 < 2^16` has been written. The comparison is "at or past the end", so it also works when the event comes late |

- **DROP** removes elements that still carry the old settings. `SETTLE_CLOCKS` is a constant that the front end exports
  (`frontend.SETTLE_CLOCKS`, imported by the model): the longest time from a settings write to a clean sample at the
  element former. It is the sum 2 (setting registers) + 8 (`lowpass.LATENCY`, the stage registers) + 32 (two boxcars of
  at most 16 samples) = 42 clocks for the acquisition low-pass, plus 1 (the sample register behind the low-pass) and
  `REC_D` = 1 (clocks from the last raw beat of an element to `rec.valid`): 44 clocks. The one element after that is the
  one that was being formed. The time is in clocks, not in elements, because at slow time bases one element can last a
  large part of a second. The sum is an upper bound: in simulation the low-pass alone settles in 33 clocks (42 counted).
  `tb_frontend.v` (rows S, `set_lp_settle`) checks every raw beat and every element from the one after `SETTLE_CLOCKS` on
  against the new setting, for a k change and for a mode change, and takes the number from the package
  (`verify/frontend/emit_n.py`); `tb_lowpass.v` does the same for the low-pass alone.
- Between two records of equal settings nothing is dropped. The next record may start in the clock after the slot manager
  has handled the end of the last one. There is no waiting time for readers.
- The last element is the trigger element + `post`. The first is at least `pre` elements before the trigger, if
  `pre + post + 1 <= capacity`. If it does not fit, the record is the ring: the last `capacity` elements.
- **Small `post`:** the MCU never writes less than `TRIG_LATENCY`. It gets the constant through the generated register
  map, not as a typed number. If `post` is smaller all the same, the trigger position stays exact, the record ends up to
  `TRIG_LATENCY - post` elements late, and a full ring loses that many of its oldest elements.

Record information, one table entry per ring:

| Field | Bits | Meaning |
|---|---|---|
| `start` | 15 | ring position of the oldest element |
| `length` | 16 | number of elements, 1 to 32768 |
| `ref` | 15 | `triggered` = 1: ring position of the trigger element. `triggered` = 0: the position the next element would take |
| `triggered` | 1 | the event has come **and** the trigger element has been written |
| `lane` | 1 | the trigger's `lane`; 0 without a trigger |
| `fmt` | 2 | format of the record |
| `n`, `ring` | 3, 4 | layout and ring number |

`start` is the next write position if the ring is full, else the position of the first element. There is no field for
the end and none for missing elements. Each reader needs one of the two ends only: XY starts at `start`, the host
window is placed from `ref`. `start`, `length` and `ref` always describe elements that were really written.

The same rule covers the cases between a complete record and no trigger at all:

| Case | `triggered` | `ref` |
|---|---|---|
| finished record | 1 | trigger element |
| deep record, stopped after its trigger element | 1 | trigger element; `length` is smaller, `ref` does not move |
| deep record, stopped after the event but before the trigger element was written (the event was ahead) | 0 | next position |
| deep record, stopped before the event | 0 | next position |
| LIVE grant before the event, or before the trigger element was written | 0 | next position at the snapshot |
| LIVE grant after the trigger element was written | 1 | trigger element |

`triggered` cannot be derived from the other fields, so it is a field of its own.

## 4. Slot manager

One operation at a time, in this order of priority: FINISH, GRANT, START. An operation takes two clocks: CHOOSE (pick
the operation and register its operands) and APPLY (write the result). Registers: `valid` per ring, `newest` (ring
number), `count` (finished rings of a sequence), `hold`, `unshown`, and for each reader `owned`, `ring` and `fresh`.

`fresh` means: a record has finished that this reader has not been given. `valid` means: the ring holds a finished
record. "The newest record" is always the ring `newest`, and only while its `valid` is 1.

`unshown` (one bit) means: the last deep record has finished and no reader has been given it. The deep layout has one
ring, so the next deep record would destroy it. The bit is set at the FINISH of a deep record that is not handed to a
waiting reader in the same operation. It is cleared by any grant of that ring as a finished record, by a restart and by
every START. While it is set, a deep START waits. So a host that is busy at the end of a deep record gets that record at
its next request, and a stop in the meantime leaves the full record in place. There is no lock: while the bit is set,
NEXT and NEWEST are answered at once. If no reader ever asks, the recorder stands still with a finished record until the
next restart. One reader is enough: if XY has been given the record and has released it, the next record begins, also if
the host has not seen this one.

**FINISH.** Store the record information, set `valid`, set `newest`, set `fresh` of every reader. In the same operation
hand the record to every reader that waits for it (section 5); their `fresh` ends as 0. Set `hold` if the sweep is
SINGLE or if this was the last ring of a sequence.

**GRANT.** Give the reader its ring (section 5). If that ring is `newest`, clear the reader's `fresh`.

**START.** Only if `run` = 1, no stop request, `hold` = 0 and the writer is idle.
- Next ring of a running sequence: always allowed.
- Same layout: the ring that is not `newest`; if a reader owns it, the `newest` ring; if both are owned, wait.
- New layout, a new sequence, or a deep record after a deep record: only while no ring is owned that the new record
  would overwrite. For a new layout or a sequence that means: no ring is owned at all.
- A deep record also waits while `unshown` is set. A roll record or another layout does not wait.
- A new layout or a new sequence clears every `valid` and `count`.
- Every START clears `valid` of the ring it is going to write, so a ring in flight is never granted as a finished one.
  If that ring was `newest`, `newest` moves to the other ring and `fresh` of every reader is cleared: the record that was
  not read yet is gone.

**Commands**
| Command | Effect |
|---|---|
| arm, run 0 -> 1, stop request 1 -> 0 | restart: a record in flight is dropped, `hold`, `unshown` and every `fresh` are cleared, the settings are applied, the next record begins with DROP |
| run 1 -> 0 without a stop request | the record in flight is dropped; a sequence ends |
| stop request, normal | a triggered record finishes, any other is dropped, AUTO included (stop rule below) |
| stop request, deep | the record ends at once with what was written. With no element written there is no record |
| stop request, sequence | the ring in flight is dropped, `hold` is set, `count` and the finished rings stay |
| stop request, roll | no more elements are written; the live record stays readable |

`run` and the stop request are levels. The **run/hold command** is a strobe of its own, which the MCU sends after it has
written `run`. It acts on the host read-out only (section 5); a change of a level alone takes no record away from a
reader.

A restart does not clear `valid`. A finished record with the same layout stays readable until a START needs its ring.

**Stop rule, normal mode.** At a stop request a record that has its trigger finishes; any other record is dropped,
whatever the sweep is, AUTO included. So the recorder waits for no trigger and for no timeout. The wait is over with the
element `trig.idx + post`: at most `post` elements after the stop, one more if the trigger element was still being
formed. Until then the recorder is not held and not `stopped`: a NEXT request with `fresh` = 0 waits for this FINISH. If
the record is dropped, both are true at once, and NEXT gets the newest finished record.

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
| NEXT | at once with the newest record if the reader's `fresh` is 1, else with the next FINISH. While the recorder is **held**: at once with the newest record, whatever `fresh` says (in a sequence: ring `sel`, if `sel < count`) |
| NEWEST | at once with the newest record; if there is none, with the next FINISH |
| LIVE | at once with the record in flight, if it has an element. `info` is a snapshot; the ring keeps filling |

**Held** means that no FINISH can come: `hold`, or `run` = 0, or a stop request, in each case with no record in flight
that will still finish (stop rule, section 4). The manager looks at this in every clock, not only when `want` rises. So a NEXT request that is
already waiting is answered when the acquisition stops.

There is no answer "nothing available" and no retry: an unanswered request waits. This also holds for `sel >= count` in a
held sequence. The manager looks at `sel` in every clock, so the grant comes when the MCU writes a valid `sel`.

With `fresh` no record is read twice and none is held back. A record that finishes while the host is busy is given to it
at its next request (in the deep layout because of `unshown`, section 4), so at slow trigger rates the picture does not stay one event behind.

**Who asks for what**
| Reader | Mode | Kind |
|---|---|---|
| host | normal, deep, sequence; running or held | NEXT |
| host | roll; running or stopped | LIVE |
| XY | normal, deep, sequence; running or held | NEWEST |
| XY | roll; running or stopped | LIVE |

A reader looks at the `roll` setting when it raises `want`. It never looks at `run`, the stop request or `hold`.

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

**Window.** Two rows place the window and give its length.

| Row | Bits | Meaning |
|---|---|---|
| `win_offset` | 16 | **first window sample minus trigger sample**, in samples per channel, two's complement. All sums are modulo the ring, and no ring has more than 2^16 samples, so 16 bits are enough |
| `win_words` | 16 | window length in FIFO words, 1 to 32768 |

    first sample = trigger sample + win_offset          (modulo the ring)
    trigger sample = ref                 DUAL
                   = 2 * ref + lane      SINGLE
                   = 2 * ref             PEAK

The FPGA has one adder. The nominal end of the record, `depth` and `post` play no part in the placement. For a picture
with the trigger in the middle the MCU writes minus half the window; a horizontal shift is added to that.

If `triggered` = 0, `ref` is the position after the last element, and the same formula counts from there: `win_offset` =
minus the window length shows the newest samples. The MCU reads `triggered` after the take; only a stopped deep record
can surprise it, and a re-window corrects that.

`win_words` is used only for `ready`. With `w` samples per channel in the window: DUAL and PEAK `w` words, SINGLE
`w / 2`, rounded up; with zip the number of groups, times 2 in DUAL and PEAK. **The fetch does not stop at the end of the
window.** It goes on round the ring while the FIFO has space, and the MCU reads as many words as it wants. If `w` is odd in
SINGLE, the high byte of the last word is outside the window and the MCU drops it.

**Full ring in SINGLE.** The trigger sits on one of two samples of its element, but the ring starts and ends on whole
elements. A window as long as the ring would therefore take a sample from the other end of the record for one of the two
values of `lane`. The window is made **one sample shorter**:

    win_offset = 2 * post + 2 - ring samples ,    w = ring samples - 1

Both values of `lane` then give record samples only, and the trigger is always the same sample of the window. This is a
decision of the MCU; the model has it as the switch `short_full_window`, default on. When it is off, the window ignores
`lane`, has the full length, and the trigger moves by one sample from record to record.

**Zip.** The row `zip_m1` holds the ratio - 1. 0 passes samples through. Else each group of `zip_m1 + 1` samples gives
its maximum, then its minimum. The row has 16 bits. Groups start at the first sample of the window. In SINGLE **a group may have an odd
number of samples** and may start or end in the middle of an element.

**FIFO.** 1024 words of 16 bits, one word per bus read:

| Record | zip off | zip on |
|---|---|---|
| DUAL, PEAK | (CH1, CH2) | (max CH1, max CH2), then (min CH1, min CH2) |
| SINGLE | (sample n, sample n + 1) | (max, min) |

The low byte is the first item. `ready` rises when the FIFO holds min(`win_words`, 1000) words, and falls with every
command.

**What the MCU can read after a grant:** `start`, `length`, `ref`, `triggered`.

## 8. Values that the implementation may choose

The number of clocks from a request to its grant (at most 8 when the manager is idle and the record exists), the fetch
rate (at least one store word per 8 clocks), and the clock in which `ready` rises. Benches must not test these exactly.

## 9. Differences from the design built today

Each one has a short name. The comparison runner prints these names. A difference that fits none of them is an error. No difference is left without a decision. In two cases the
runner copies today's behaviour into the model and counts it, because the recorded stimulus fits today's run only:
- `settings_at_arm`, change of the ring size or away from SINGLE: today's restart, as an arm;
- `deep_unshown`: when today's design overwrites a deep record that nobody was given, the model may start, too.

What the model does without this is checked by the self-test.

| Name | Today | This contract |
|---|---|---|
| `lossless` | 35 elements are dropped at each start and the end is seen 34 elements late | elements are dropped only after a restart, the end is seen at once. Records can start earlier and hold more elements before the trigger; a record stopped or read live holds up to 34 newer elements; a record that was dropped just before its end now finishes |
| `margin` | the trigger is armed with 16 + 8 elements above the `pre` row, and the MCU keeps these and the 7 of `post` free | `TRIG_LATENCY` above `pre`. The horizontal trigger position can go about 20 elements further left and 7 further right |
| `exact_lengths` | `pre + 16`, `post + 7`; halved by the FPGA in SINGLE and PEAK | the rows are the lengths |
| `one_layout` | the first element of a record is at position 0 | at `idx mod capacity`. The ring number can differ, too |
| `info_ref` | `trig_elem`, `length`, `short`; a cut deep record is placed by its missing elements | `start`, `length`, `ref`, `triggered`; the window is placed from the trigger |
| `want_grant` | "nothing available" and a new try every 64 clocks | the request waits |
| `next_kind` | a run-mode take inside a sequence gets the last finished ring at once, also if it was read before. A run-mode take outside a sequence waits for the next FINISH, also if an unread record is there | `fresh`: an unread record at once, else the next FINISH |
| `next_in_hold` | the reader picks the kind when the command comes | the manager decides in every clock. The same holds for `sel`: today a take in a held sequence uses the `sel` of the clock before the take, the contract the one of the clock in which the manager looks. Nobody sees this: the MCU writes `sel` and the take one after the other |
| `settings_at_arm` | rows written while the recorder runs or is held can act without an arm: a change of the sweep away from SINGLE ends the hold, a change between the deep and the normal layout restarts the recorder, and rows written within 8 clocks after a record count for the next one | rows are copied at the start of a record, and a restart comes from a command only (section 4). `hold` stays until an arm; a record in flight finishes with the rows and the layout it started with. Nobody sees this: each MCU path that writes these rows ends in an arm (`mcu/fpgamap/src/start.rs:82` after a change of the settings, `:127` when the scope starts to run again). A single register written from the debug console was not looked at |
| `stop_wait` | a hold take while a record still runs and none has finished gets the unfinished record at once | the request waits for the FINISH of a triggered record (stop rule, section 4), else for the next record |
| `stop_auto` | in the AUTO sweep a stop request lets a record without a trigger go on: it waits for the trigger or the timeout, then finishes | the record is dropped at once (stop rule, section 4). The last finished record is shown |
| `deep_unshown` | a finished deep record can be requested for 10 clocks and 35 elements, then the next record overwrites it, read or not. A reader that comes in this time gets it, also if it got it before | the next deep record waits until a reader was given the last one (`unshown`, section 4). After the reader's release it begins at once. So a stop right after that leaves a short record; today the same happens to a stop that comes a little later |
| `segment_time` | the segment time belongs to a take | read at any time while held, by `sel` alone |
| `paired_fifo` | one FIFO of bytes per channel; in SINGLE both hold the same samples | one FIFO of 16-bit words, section 7 |
| `ready_threshold` | min(`win_len` + 1, 1000) values in each FIFO | min(`win_words`, 1000) words |
| `short_full_window` | a full-ring SINGLE window has the full length; the trigger moves by one sample | one sample shorter, trigger fixed |

## 10. For the model

Nothing in this section is part of the contract. File names are relative to `fpga/`.

### 10.1 Rows to have in the self-test
Each row must fail when its rule is switched off. `selftest.py` has these rows (some of them as two) and does both runs.

| Rule | Row |
|---|---|
| record information | stop a deep record after its trigger: XY reads only written elements, and the host window keeps the trigger at the same index |
| `triggered`, stop before the event | deep stop before the trigger: `triggered` = 0, and the window counts from the next position |
| `triggered`, stop after the event | the event is one element ahead, the deep stop comes before that element: `triggered` = 0 |
| event ahead | decimated DUAL and PEAK, `trig.idx` one ahead: trigger element and last element exact |
| XY waiting in roll | no finished record, XY waits for NEWEST, switch to roll: at the next frame toggle XY asks again (LIVE) and gets a grant |
| release at arm | the host owns a ring, arm: `want` falls, the ring is free, no further FIFO word |
| release at run/hold | the same with a run/hold command |
| release before the grant | the host waits, release: no grant comes at the next FINISH |
| `fresh` | a FINISH while `want` is low: NEXT is granted at once, a second NEXT waits for the next FINISH |
| `fresh` after an overwrite | the unread newest record is overwritten: NEXT waits, it does not get the older ring |
| START clears `valid` | NEWEST during a record that overwrites the only finished ring waits for its FINISH |
| NEXT against hold, stop request | NEXT waits, stop request drops the untriggered record: granted at once |
| NEXT against hold, run 1 -> 0 | the same with run 1 -> 0 |
| NEXT against hold, `want` while held | `want` rises while held, the newest record was read before: granted at once |
| NEXT against hold, sequence | held sequence: ring `sel`; `sel >= count` waits until `sel` is changed |
| live check, CHOOSE | `want` falls in the clock of CHOOSE and rises again one clock later with another kind: no old answer |
| live check, APPLY | the same with `want` falling in the clock of APPLY |
| stop wait | stop request during a triggered record, NEXT with `fresh` = 0: granted with its FINISH, not before |
| deep record nobody was given, request | deep, the host is busy at the FINISH: the next record waits, the request gets the finished one; roll and an arm end the waiting |
| deep record nobody was given, stop | stop request, and run 1 -> 0, after a deep FINISH: the finished record stays |
| stop in AUTO | stop request: a record without a trigger is dropped at once, a triggered one finishes within `post` elements |
| odd zip | SINGLE, ratio 3 and 5, odd first sample |
| lossless | the distance between two records is only the manager's clocks |
| drop after a restart | elements with the old settings during `SETTLE_CLOCKS`, at one element per clock and decimated: none is in the record |
| margin | event with latency 0 and 4, one element per clock: at least `pre` elements before the trigger |
| change of `fmt` | the format and the lengths change inside a record: that record is dropped, the next one has the new lengths and only new elements |
| small `post` | `post` = 0 with a late event: the record ends, the trigger position is exact |
| wrap of `idx` | `idx` passes 2^17 inside a record |
| wrap of the ring | a record that starts at the last ring position |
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
max(zip - 1, 0)`, and `win_offset = (win_start - depth - 1) + distance`. `win_start - depth - 1` is the offset from the end
of the record; `distance` leads from the trigger to that end (`post` in elements, new value):

| Record | DUAL | SINGLE | PEAK |
|---|---|---|---|
| triggered | post + 2 | 2 * post + 2 | 2 * post + 3 |
| not triggered, live | 1 | 0 | 1 |

With the MCU's own trigger sample (`trig_sample` = position of the trigger in the nominal record) this is simply
`win_offset = win_start - trig_sample`. In SINGLE a full-ring window ignores `lane` today: see `short_full_window`.

Then the trigger element and the last element of each complete record must be equal in both designs.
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

### 10.4 The comparison (`verify/model/verify.sh`)
1. A second top module, `verify/model/tap.v`, reads the bench's signals by their hierarchical names and writes a trace
   file. The benches stay unchanged. Icarus Verilog 13 compiles two top modules with the options of `run_tb`, for the
   three builds of `tb_recorder.v` and for `tb_readout.v`. `run_tb` takes `tap.v` in its list of design files.
2. Trace: element runs (clock, first `idx`, `fmt`, count), events, changes of settings and commands, store write runs,
   finished records with their information, take answers, FIFO reads (channel, value). In the write clock the `idx` of
   the element being written is `dut.dut.last_idx` in `tb_recorder.v` and `rec.dut.last_idx` in `tb_readout.v`. The tap
   should also check the data against `h(last_idx, lane)`. The register has this name in all these builds.
3. A Python runner replays the trace into the model, pairs the records by the trigger's `idx`, and compares sample by
   sample index: last element, first element, content, take answers, FIFO values. Each difference gets a name of
   section 9 only if a rule for that name predicts its size; else the runner fails. Whether a record was unread and
   whether the recorder was held is worked out from the trace, not taken from the model. `stop_wait` is an error: no
   recorded trace has such a take, so no rule can be derived from one. Four more names are no differences:
   `early_end` (a request that ended before the 8 clocks of section 8, so the model need not have answered) and
   `outside_record` (a window longer than the record: today's value is not a sample of the record, nothing to compare),
   `segment_running` (a segment time while the acquisition runs) and `segment_other_count` (the two designs have finished
   a different number of rings, or the model is not held): these segment times are skipped, and their number is printed.
4. The events in the trace were requested by today's `arm`. The model arms earlier, so it should accept each of them.
   An event that the model does not accept is an error, except under `settings_at_arm`,
   `stop_auto` and `deep_unshown`. This needs `Model(settle_clocks=0)`: with the full settling time
   the model would arm about 10 elements **later** than today after a restart (at one element per clock). The bench
   streams never carry old settings, so there is nothing to wait for.
5. The model gives what the comparison needs: `Recorder.log` (information, trigger `idx`, last `idx` and clock of each
   record) and a tag (`idx`, lane) for each sample that a reader gets.

Kinds for the replay: NEWEST_DONE and, on the XY port, NEWER_THAN -> NEWEST; NEWER_THAN and DONE_ELSE_FILLING of the
host -> NEXT; FILLING -> LIVE. A `none` in the trace corresponds to "no grant until then"; the replay then lowers `want`
if the bench gave up. OPEN: `tb_recorder.v` also makes DONE_ELSE_FILLING takes on the XY port, and expects a live record
as the answer when none has finished. The contract has no such kind; list these rows under `want_grant`.

### 10.5 Open points
- `SETTLE_CLOCKS` is closed: the front end exports the sum (DROP above) and a bench row checks it.
- `TRIG_AHEAD` = 1 and `TRIG_LATENCY`: `Trigger.LATENCY >= REC_D + 1` is asserted when the trigger is built; a check of
  `trig.idx` against the element stream at the front end's output is still open.
- `tb_recorder.v` and `tb_readout.v` reach roll with depths that fit one ring. Whether roll needs `n` = 0 depends on the
  depths the MCU uses.
- Clock counts of the two-clock operations are a design choice, not a measurement.
