# 47 - Record and read-out contract

The port contract for the recorder, the sample store's readers (host read-out and XY) and the hand-over of records
between them. The port signatures are in `fpga/hds307s/iface.py`. It describes the design to be built. The design built today is described in 34-recorder.md and 35-readout.md;
section 9 lists how the two differ. Section 11 (XY reader) and section 12 (state after power-up) belong to the contract,
too; they come last so that the older section numbers stay.

- **Executable form:** `fpga/verify/model/record_model.py`, plain Python, one call per clock. Check it with
  `python3 fpga/verify/model/selftest.py` (last line `RESULT model ok=<n> bad=0`).
- The rules come from reading the design built today. The self-test shows that the rules fit together and that each one
  is needed. It does not show that the front end keeps its side (section 1); of that side the front-end bench checks `idx`,
  and the bench of front end and trigger checks the distance of `trig.idx`.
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
| `trig.idx` | the element that holds the trigger. Counted from the newest element delivered up to and including the event's clock, it lies between `TRIG_LATENCY` elements **behind** and `TRIG_AHEAD` (1) element **ahead**. The writer relies on both bounds. The bench `fpga/verify/trig_align/` checks them at every event |
| `trig.lane` | SINGLE only: which of the two samples crossed the level; 0 for a forced event |

Both bounds are constants of the trigger block: `TRIG_LATENCY` is `Trigger.LATENCY` (6 clocks today), `TRIG_AHEAD` is
`Trigger.AHEAD`. The record writer and the model import them, so neither is typed in a second time. One element per clock
is the fastest stream, so the latency in clocks is also the largest distance in elements. The recorder has **no delay
line**. Elements are written when they arrive; the late event is covered by a margin of `TRIG_LATENCY` elements (section 3).

The trigger is **ahead** when an element takes longer than the trigger block (decimation, PEAK): the trigger block looks
at raw samples and names the element that is still being formed. The bound of 1 holds because the element before that one
has already been delivered: the front end delivers an element `REC_D + 1` (2) clocks after its last raw beat, and the
event comes `Trigger.LATENCY` clocks after its raw beat, which is a later one. The trigger block asserts
`LATENCY >= REC_D + 1` when it is built. The bench `fpga/verify/trig_align/` connects the front end and the trigger and
checks at every event that the distance is inside both bounds (section 10.5).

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

### 2.1 Store read port (one per reader)

Everything here is in the core clock and as built today (`store.py`, `iface.StoreRead`).

| Signal | Driven by | Rule |
|---|---|---|
| `valid` | reader | high while the reader wants a word. It may fall at any time without having been accepted |
| `addr` (16 bits) | reader | byte address in the store. Bits 1:0 are ignored: one access reads a whole word of 4 bytes |
| `ready` | store | high when it is this reader's turn. The turn goes round all readers, one clock each, whether they ask or not: with two readers, each has every second clock |
| `rvalid` | store | high for one clock, exactly `STORE_READ_LAT` (4) clocks after the clock with `valid` and `ready` |
| `rdata` (4 bytes) | store | byte `k` is the store byte `addr + k` (`addr` with bits 1:0 = 0). Valid only in the clock of `rvalid` |

- A request is accepted in each clock with `valid` and `ready`. The store can take one in every turn, without waiting
  for the earlier answers; the answers come in the order of the requests. The reader cannot hold an answer back, so it
  asks only when it has room for the word. The readers built today have at most one word in flight per fetcher.
- **A write is visible** to a read that is accepted at least 2 clocks after the clock in which the recorder drives the
  write port. A read accepted earlier may return the old bytes. The slot manager's two clocks (section 4) and the reader's
  own placing of the window take longer than that, so a reader that starts after its grant needs no waiting time.
- The store does not check who owns a ring. Only the take port protects a record (section 5).

Address of a record's data, with `n` and `ring` of its information:

    ring base    = ring * (65536 >> n)                                      (bytes)
    byte address = ring base + (offset in the ring) mod (65536 >> n)

The ring base has only zeros where the offset has its bits, so the FPGA joins the two and needs no adder. Sample `f` of
the ring (counted per channel, as in section 7) lies here:

| Format | Word in the ring | Bytes of that word |
|---|---|---|
| DUAL | `f >> 1` | CH1: `2 * (f & 1)`; CH2: one higher |
| SINGLE | `f >> 2` | `f & 3` |
| PEAK | `f >> 1` | CH1: `f & 1`; CH2: `2 + (f & 1)`; `f & 1` = 0 is the minimum |

Samples are 8-bit two's complement.

## 3. Record

Settings, copied at the start of each record (all lengths in elements, exact, no hidden constant):

| Setting | Meaning |
|---|---|
| `n`, `sequence`, `roll` | layout and mode |
| `pre` (15 bits) | elements wanted before the trigger element |
| `post` (15 bits) | elements wanted after the trigger element; the MCU writes `TRIG_LATENCY` to `capacity - 1`. A smaller value is legal at the port ("small `post`" below) |
| `sweep` | AUTO, NORMAL or SINGLE |

Writer states:

| State | Leaves when |
|---|---|
| IDLE | a start (section 4) |
| DROP | `SETTLE_CLOCKS` clocks have passed, and after them one more element. The first of these clocks is the one of `drop` (section 4.2) or of the element with the other `fmt`. The count also runs in IDLE. So only the first record after one of these two waits; every other record goes from IDLE straight to PRE |
| PRE | the ring holds `pre + TRIG_LATENCY` elements, or is full |
| ARMED | the event arrives. The end is then fixed: `end_idx = trig.idx + post` |
| POST | an element with `(idx - end_idx) mod 2^17 < 2^16` has been written. The comparison is "at or past the end", so it also works when the event comes late |

- **DROP** removes elements that still carry the old settings. `SETTLE_CLOCKS` is a constant that the front end exports
  (`frontend.SETTLE_CLOCKS`, imported by the model): the longest time from a settings write to a clean sample at the
  element former. It is the sum 2 (setting registers) + 8 (`lowpass.LATENCY`, the stage registers) + 32 (two boxcars of
  at most 16 samples) = 42 clocks for the acquisition low-pass, plus 1 (the sample register behind the low-pass) and
  `REC_D` = 1 (`rec.valid` comes 2 clocks after the last raw beat of the element; `REC_D` counts the second one): 44
  clocks. The one element after that is the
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

**Record information.** `iface.RecordExtent` holds the first six fields; the segment table keeps one per finished ring.
`iface.RecordDesc`, which a reader gets, adds `n` and `ring`. These two are not stored: `ring` is the number of the
entry, and all finished rings have the `n` of the last START, because a new layout clears every `valid`.

| Field | Bits | Meaning |
|---|---|---|
| `start` | 15 | ring position of the oldest element |
| `length` | 16 | number of elements, 1 to 32768 |
| `ref` | 15 | `triggered` = 1: ring position of the trigger element. `triggered` = 0: the position the next element would take |
| `triggered` | 1 | the event has come **and** the trigger element has been written |
| `lane` | 1 | the trigger's `lane`; 0 without a trigger |
| `fmt` | 2 | format of the record |
| `n`, `ring` | 3, 4 | layout and ring number (`RecordDesc` only) |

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

One operation at a time, in this order of priority: FINISH, GRANT to XY, GRANT to the host, START. An operation takes two
clocks: CHOOSE (pick the operation and register its operands) and APPLY (write the result). Every clock that is not an
APPLY is a CHOOSE. Section 5.1 shows both at the ports, section 4.2 what a command does in either.

- The operands are the ring, the reader or the waiting readers, and for a START `mode` and `single_sweep`.
- CHOOSE decides from registers, `want`, `kind`, `seg_sel` and `mode`. A ring counts as owned until the clock after `want`
  has fallen.
- XY comes first because it needs a record in every frame. The host cannot starve: XY takes one grant per request, and
  the grant of one reader takes two clocks.

| State | Meaning |
|---|---|
| `valid` per ring | the ring holds a finished record. In a sequence ring `k` is valid exactly when `k < count`, so only the two rings of the other layouts need a bit |
| `newest` | the ring that finished last. Deep: 0. Two rings: one bit. Sequence: `count - 1`. It means a record only while `valid` of that ring is 1. With two rings a START looks at it in any case, to pick the other ring |
| `count` | finished rings of a sequence |
| `hold` | no START until the next restart |
| `unshown` | see below |
| `owned`, `ring`, `fresh` per reader | the reader owns `ring`; `fresh`: see below |

No record carries a number, and nothing compares the age of two records: `fresh` and `unshown` say all that is needed.

`fresh` means: a record has finished that this reader has not been given. "The newest record" is always the ring
`newest`, and only while its `valid` is 1.

`unshown` (one bit) means: the last deep record has finished and no reader has been given it. The deep layout has one
ring, so the next deep record would destroy it. The bit is set at the FINISH of a deep record that is not handed to a
waiting reader in the same operation. It is cleared by any grant of that ring as a finished record, by a restart and by
every START. While it is set, a deep START waits. So a host that is busy at the end of a deep record gets that record at
its next request, and a stop in the meantime leaves the full record in place. There is no lock: while the bit is set,
NEXT and NEWEST are answered at once. If no reader ever asks, the recorder stands still with a finished record until the
next restart. One reader is enough: if XY has been given the record and has released it, the next record begins, also if
the host has not seen this one.

**FINISH.** Store the record information, set `valid`, set `newest`, set `fresh` of every reader. In the same operation
hand the record to every reader that waits for it (section 5); their `fresh` ends as 0. Set `hold` after the
last ring of a sequence, and in the other layouts if the sweep is SINGLE. In the clock of `finish` each waiting reader's
`want` is checked again (section 5); a reader that has withdrawn is treated as if it had not waited.

**GRANT.** Give the reader its ring (section 5). If it is a finished ring (NEXT, NEWEST), clear the reader's `fresh`. That
ring is `newest`, except in a held sequence with another `seg_sel`. There no FINISH can come and `fresh` is not looked at
before a restart clears it, so the manager does not compare the ring with `newest`. A LIVE grant leaves `fresh` as it is.

**START.** Only if `run` = 1, no stop request, `hold` = 0 and the writer is idle.
- Next ring of a running sequence: waits while a reader owns this ring. That happens only if the reader took it as LIVE and
  a change of `fmt` then ended the record without a result, so the sequence has to write the same ring again.
- Same layout: the ring that is not `newest`; if a reader owns it, the `newest` ring; if both are owned, wait.
- New layout, a new sequence, or a deep record after a deep record: only while no ring is owned that the new record
  would overwrite. For a new layout or a sequence that means: no ring is owned at all.
- A deep record also waits while `unshown` is set. A roll record or another layout does not wait.
- A new layout (another `n` or `sequence` than at the last START) or a new sequence clears every `valid` and `count`.
- The first record of a new layout goes to ring 0. The START clears every `fresh` and, with two rings, sets `newest` to 1,
  the ring that is not written. In the other layouts the value of `newest` is free while no `valid` is 1, after a deep
  START as well: no choice of a ring looks at it.
- Every START clears `valid` of the ring it is going to write, so a ring in flight is never granted as a finished one.
  If that ring was `newest`, `fresh` of every reader is cleared, because the record that was not read yet is gone, and in
  the layout with two rings `newest` moves to the other ring.

**Commands**
| Command | Effect |
|---|---|
| arm, run 0 -> 1, stop request 1 -> 0 | restart: a record in flight is dropped, `hold`, `unshown` and every `fresh` are cleared, the settings are applied, the next record begins with DROP |
| run 1 -> 0 without a stop request | the record in flight is dropped, also one that has ended and waits for its FINISH; a sequence ends |
| stop request, normal | a triggered record finishes, any other is dropped, AUTO included (stop rule below) |
| stop request, deep | the record ends at once with what was written. With no element written there is no record |
| stop request, sequence | the ring in flight is dropped, `hold` is set, `count` and the finished rings stay. A ring whose last element is already written is not dropped: its FINISH follows and `count` includes it |
| stop request, roll | no more elements are written; the live record stays readable |

`run` and the stop request are levels. The **run/hold command** is a strobe of its own, which the MCU sends after it has
written `run`. It acts on the host read-out only (section 5); a change of a level alone takes no record away from a
reader.

A restart does not clear `valid`. A finished record with the same layout stays readable until a START needs its ring.

**Stop rule, normal mode.** At a stop request a record that has its trigger finishes; any other record is dropped,
whatever the sweep is, AUTO included. So the recorder waits for no trigger and for no timeout. The wait is over with the
element `trig.idx + post`: at most `post` elements after the stop, one more if the trigger element was still being
formed. Until then the recorder is not held and not `stopped`: a NEXT request with `fresh` = 0 waits for this FINISH. If
the record is dropped, the recorder is held at once, and NEXT gets the newest finished record.

**`stopped`** = (`hold` or a stop request) and no record in flight that can still finish. A roll record never finishes, so
it does not hold `stopped` back. An ended ring that waits for its FINISH does, also when `hold` is already set.
`run` = 0 alone does not set `stopped`. The output is a register and shows this condition one clock later. Its only reader is
the status bit that the MCU polls (section 4.1); no block needs the earlier value.

### 4.1 What the host reads of the recorder

| Bit or row | Value |
|---|---|
| status bit 0 `stopped` | as defined above |
| status bit 1, **a record exists** (`done_any` in 46-register-map.md) | `valid` of the ring `newest` |
| `seg_count` | `count` |
| event bit 0 `record_done` | set by every FINISH; the MCU clears it by writing 1 |

**A record exists** has no register of its own to set or clear; it follows `valid` (section 4):

| Change | By |
|---|---|
| to 1 | the FINISH of any record, also of a deep record that was cut by a stop request |
| to 0 | a START that clears the last valid ring: always for `n` = 0 (deep, roll), a new layout and a new sequence |
| unchanged | arm, run 0 -> 1, stop request 1 -> 0 (they clear nothing in `valid`; the START after them may); every request, grant and release of a reader; a record that is dropped |

- `valid` of the ring `newest` is 1 exactly when `valid` of any ring is 1, and in the sequence layout exactly when
  `count` is not 0. So each of the three may be built.
- Roll with `n` = 1 leaves the other ring alone. The bit can then be 1 for the record from before the roll. In roll the
  host does not look at the bit, because it asks for LIVE.
- **Use:** if `stopped` = 1, the bit is 0 and roll is off, no record can come until the next restart. The host then does
  not send a take, because the request would wait forever (`mcu/fpgamap/src/window.rs`, `take_record`). In every other
  case it may ask. In a held sequence the bit is not enough: ring `sel` exists only if `sel < count`.
- **Order:** `stopped` = 1 is final. When it shows 1, the record of that stop (if there is one) already shows in the
  second bit and in `seg_count`, and none of the three changes before the next restart. The manager therefore never
  raises `stopped` before the other two (it comes one clock after them), and the facade passes all three through the same number of registers.
- A roll that is stopped before its first element has nothing to show: `stopped` is 1 and a LIVE request waits. A
  release or an arm ends the request.
- **`seg_count` after a stop** is final within 8 clocks of the write of `run` = 0 or of the stop request. Two bus accesses
  are further apart, so the MCU reads it in the next access and does not wait for `stopped`
  (`mcu/fpgamap/src/start.rs`, `stop`).

### 4.2 Parts and their ports

The recorder is three blocks, connected by `record_capture.py`, which has no register and no gate of its own; its ports are
the ports of the parts with the same names (`RecordCapturePorts`). The **slot manager** decides which ring is written and who owns it. The **record writer**
writes one record into one ring. The **segment table** keeps the information of each finished ring. The signatures are
in `iface.py` under "recorder parts and take port".

**Rule for all ports:** an output is a register of its block, or logic behind such registers. It does not depend on an
input of the same clock. The core clock period is 8 ns, and this rule keeps every path inside one block. The one
exception is `rd_extent`, a table read in the clock of its address; it feeds only the register `record`.

**Settings and commands**, from the facade to the parts:

| Signal | Bits | To | Rule |
|---|---|---|---|
| `run`, `stop_req` | 1, 1 | manager | levels |
| `restart` | 1 | manager | `Commands.record_start`: one clock for an arm, run 0 -> 1 and stop request 1 -> 0. In this clock `run` and `stop_req` already have their new values, and the settings below at the latest one clock later |
| `mode` (`RecordMode`: `n`, `sequence`, `roll`) | 3, 1, 1 | manager | copied in CHOOSE of a START, together with the ring that is picked for it: a change between the two would write a ring of the other layout. Not copied while a sequence is running. `sequence` together with `roll`, and an `n` that does not fit the mode (`sequence`: 1 to 4, else 0 or 1): the records are undefined until the next arm with valid values |
| `single_sweep` | 1 | manager | copied with `mode`: `hold` after one record. The recorder needs no other part of `sweep` |
| `lengths` (`RecordLengths`: `pre`, `post`) | 15, 15 | writer | copied in the clock of every `start` |
| `seg_sel` | 4 | manager, table | looked at in every clock |

**`WriterControl`**, from the manager to the writer:

| Signal | Bits | Rule |
|---|---|---|
| `start` | 1 | one clock: begin a record. Only while `busy` = 0 |
| `drop` | 1 | one clock, in the clock after a restart or after run 1 -> 0 without a stop request: end the record in flight without a result, in any state, and load the settling time of DROP again (section 3). `drop` also comes when no record is in flight |
| `finish` | 1 | one clock, only while `ended` = 1: the record goes into the table, the writer goes idle |
| `stop` | 1 | `stop_req`, delayed by the manager's register |
| `ring`, `mode` | 4, 5 | of the record in flight. They change in the clock after `start` and stay until the clock after the next `start` |

`start`, `drop` and `finish` never meet in one clock.

**`drop` and `stop` win over an element and over an event of the same clock.** Where `drop`, or the stop rule (section 4),
ends the record or freezes a roll record, the writer does not look at the element: it is not written, not counted, and
its `fmt` is not compared.

**`RecordProgress`**, from the writer to the manager and the table. All members change together:

| Signal | Bits | Rule |
|---|---|---|
| `busy` | 1 | a record is in flight. It rises in the clock after `start`. It is still 1 in the clock of `finish` or `drop` and 0 in the next. It also falls when the writer gives the record up by itself: stop rule, or a change of `fmt` |
| `live` | 1 | the record has an element and has not ended. It stays 1 in a frozen roll record |
| `ended` | 1 | the last element is written. Like `busy` it is still 1 in the clock of `finish` or `drop` and 0 in the next |
| `extent` (`RecordExtent`) | 50 | the fields of section 3; valid while `live` or `ended`, and constant while `ended` |
| `event` | 1 | one clock, the one after `trig.event`: the event of this record was accepted. It comes not later than the rise of `ended` |

**The writer is one register deep.** What `rec`, `trig` and `WriterControl` say in one clock shows in the next clock at
`store_wr`, `progress`, `trig.arm` and `trace`, all together. So `store_wr` counts as written what `extent` counts, and
the last element is at `store_wr` in the first clock of `ended`.

**`TableAccess`**, between the manager and the table, is the read port. The table also gets `progress`, `finish` and `ring`
(`WriterControl.finish` and `.ring`) and `seg_count` (the manager's status output). In the clock of `finish` it stores
`progress.extent` as entry `ring`. The entry can be read in the next clock, when `seg_count` includes it. The segment
time of the entry is taken at `progress.event`; the table may store it at once, because `seg_time` shows only entries
that `seg_count` includes.

| Signal | Bits | Driven by | Rule |
|---|---|---|---|
| `rd_ring` | 4 | manager | entry to read; valid in APPLY of a GRANT, except for a LIVE grant |
| `rd_extent` | 50 | table | entry `rd_ring`, in the same clock |

`seg_time` (40 bits) is a register of the table: one clock after `seg_sel` and `seg_count` it is the time of entry `seg_sel`
if `seg_sel < seg_count`, else 0. The event of ring 0 (`progress.event` while `ring` = 0) is the zero of the segment time.

**Status**, from the manager to the facade: `stopped`, `done_any`, `seg_count` (5 bits) as in section 4.1, and
`record_done`, one clock for each FINISH: the clock after `finish`, in which `done_any` and `seg_count` show the record.

**`TakePort`**, between a reader and the manager: section 5.

**`RecordTrace`** is for benches only; nothing in the design reads it. `finish` is `WriterControl.finish`. In this clock
`record` (`RecordDesc`) describes the finished record, `index.last` is the `idx` of its last element and `index.trig` the
`trig.idx` of its event. `index.last` always goes with the store write: in a clock with `store_wr.we` = 1 it is the
`idx` of the element being written.

**Who decides what**
- The writer alone applies the stop rule (section 4) to the record in flight, from `stop` and `mode`. `stop` is a level
  and acts on the state at the begin of the clock, so in the first clock of a record, too. The manager does not work out
  the result; it waits for `ended` = 1 or `busy` = 0.
- A record that has `ended` is not touched by `stop`. The manager answers it with `finish`, also when `hold` is set.
- The manager sets `hold` at a stop request in a running sequence, and finds run 1 -> 0 from the level `run`.
- **In flight**, for the manager, is every clock with `busy` = 1. In the clock of `start` `busy` is still 0, but no
  decision needs it there: this is an APPLY clock, and `hold` and the registered stop request are 0, or START would not
  have been chosen. So the condition of `stopped` is 0 as well.
- The manager may give up a GRANT until its last clock (live check, section 5).

**Commands act one clock later.** `run`, `stop_req` and `restart` pass one register of the manager. In the clock after a
command `drop` or `stop` reaches the writer, and `hold`, `fresh`, `unshown` and "sequence running" have their new values.
At these four the command wins over a FINISH or START that writes them in the same clock. "Held" (section 5) and `stopped`
use the registers, not the inputs. The one place where the manager looks at the inputs themselves is CHOOSE, because
`start` and `finish` would otherwise meet `drop`:

| Chosen operation | Its strobe is not set if, in the clock of CHOOSE, |
|---|---|
| FINISH | `restart` = 1, or `run` falls while `stop_req` = 0 |
| START | `restart` = 1, or `run` = 0, or `stop_req` = 1 |
| GRANT | (never: a command takes no ring from a reader) |

- A suppressed operation leaves its clock empty. It does not make room for an operation of lower priority, so the input
  goes to the strobe register only and not into the priority logic. The next clock is a CHOOSE again.
- In the clock of `drop` neither FINISH nor START is chosen: `ended` and `busy` still belong to the dropped record.
- A strobe is not taken back. A command in the clock of `start` or `finish` acts on the completed operation.

The model does the same with these three inputs one clock later, clock by clock. A restart as the example:

| `restart` = 1 in the clock of | Design | Model, restart one clock later |
|---|---|---|
| CHOOSE of a START | no `start`; `drop` in the next clock | the chosen START is cancelled before it is applied |
| CHOOSE of a FINISH | no `finish`, no entry, no `record_done`; `drop` in the next clock | the chosen FINISH is cancelled, the record is dropped |
| CHOOSE of a GRANT | the grant is made, `done` in the second clock | the same |
| `start` | the record begins with the ring and the mode of its CHOOSE; in the next clock `busy` = 1 and `drop` = 1, before it has an element | START is applied, then the record is dropped |
| `finish` | the record is finished and `record_done` comes; `hold`, `unshown` and `fresh` are 0 in the next clock; `drop` meets an idle writer | FINISH is applied, then the three are cleared |

**Settings do not pass this register.** `mode`, `single_sweep` and `lengths` are used in the clock in which they are
copied, in the design and in the model. No operation is chosen from them in the clock of `restart` and in the next one, so
they may also arrive one clock after `restart`.

**Store writes.** The writer drives `store_wr` (`iface.StoreWrite`). Byte address = ring base + (`idx` mod `capacity`) *
element bytes, as in section 2; `iface.segment_ring` gives the ring's mask and base. The write of an element comes not
later than the clock in which `extent` counts it, and the write of the last element not later than the first clock of
`ended`. With the delay of a grant, this makes every element of a granted record visible to its reader (section 2.1).

## 5. Take port (one per reader)

`iface.TakePort`. The reader drives `want` and `kind`; the manager drives `done` and `record`. **The grant** is the clock
of `done`.

| Signal | Bits | Rule |
|---|---|---|
| `want` | 1 | level. Its rise is the request; it stays 1 for as long as the reader uses the ring; its fall is the release. The reader may lower it at any time, before or after the grant. It is low for at least one clock between two requests |
| `kind` (`TakeKind`) | 2 | NEXT, NEWEST or LIVE; stable while `want` = 1 |
| `done` | 1 | one clock per request: the ring belongs to the reader from this clock on. **Void if `want` = 0 in the same clock**: the reader has just withdrawn the request and ignores it |
| `record` (`RecordDesc`) | 57 | valid only in the clock of `done`. The reader copies it there. There is one register for all readers, so the next grant changes it |

- **Ownership** lasts from `done` until `want` falls. No element is written into an owned ring, except the live
  record's own ring. In the clock after the fall the ring is free.
- **Live check:** the manager checks `want` of this very clock in CHOOSE **and** in APPLY. If it is low in either, the
  grant is not made. Without the check, a grant chosen for an old request could answer a new one. `want` can still fall
  in the clock of `done` itself; that is the void case above, and the manager then frees the ring as for any release.

| Kind | Granted |
|---|---|
| NEXT | at once with the newest record if the reader's `fresh` is 1, else with the next FINISH. While the recorder is **held**: at once with the newest record, whatever `fresh` says (in a sequence: ring `seg_sel`, if `seg_sel < count`) |
| NEWEST | at once with the newest record; if there is none, with the next FINISH |
| LIVE | at once with the record in flight, if it has an element and has not ended (`live`, section 4.2). `record` is a snapshot; the ring keeps filling |

**Held** means that no FINISH can come: `hold`, or `run` = 0, or a stop request, in each case with no record in flight
that will still finish (stop rule, section 4). The manager looks at this in every clock, not only when `want` rises. So a NEXT request that is
already waiting is answered when the acquisition stops. `stopped` (section 4) is the same without the case `run` = 0,
one clock later.

There is no answer "nothing available" and no retry: an unanswered request waits. This also holds for
`seg_sel >= count` in a held sequence. The manager looks at `seg_sel` in every clock, so the grant comes when the MCU
writes a valid value. `seg_sel` is a row that goes from the facade to the recorder; it is not part of the take port.

**`done` is the port's own answer**, not a message that some record has finished. After the last ring of a sequence, or
after a stop that drops the ring in flight, no FINISH comes any more; a reader that waited for one would wait forever.
FINISH and GRANT are operations of one manager and never overlap, so there are two cases only. A NEXT that waits at the
last FINISH gets that ring. A NEXT that comes later finds the recorder held and gets ring `seg_sel`.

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

### 5.1 Timing

One column per clock; a signal is shown with its value in that clock. The manager answers in the
first CHOOSE that sees the request; how long a reader waits for that depends on the other operations (section 8).

**A finished record is there.** The host asks (NEXT, `fresh` = 1) and the manager is idle:

    clock            0        1        2        3    ...    n       n+1
    host want        1        1        1        1           0       0 or 1 (new request)
    manager          CHOOSE   APPLY
    rd_ring          -        ring     -        -
    rd_extent        -        valid    -        -
    done             0        0        1        0
    record           -        -        valid    -
    owned            0        0        1        1           1       0
    host                               copies   reads       ends

If `want` falls in clock 1, `done` stays 0. If it falls in clock 2, `done` is 1 and void, and `owned` is 0 in clock 3.
A LIVE grant looks the same: `record` is loaded from `progress.extent` in clock 1, only if `live` is still 1 there.

**Both readers wait for a record.** The writer has written the last element, XY and host have `want` = 1:

    clock            0        1        2        3        4
    ended            1        1        0        0        0
    busy             1        1        0        0        1
    manager          CHOOSE   APPLY    CHOOSE   APPLY
                     FINISH   FINISH   START    START
    finish           0        1        0        0        0
    done (XY, host)  0        0        1        0        0
    record           -        -        valid    -        -
    valid, count     old      old      new      new      new
    record_done      0        0        1        0        0
    start            0        0        0        1        0
    ring, mode       old      old      old      old      new

- Both readers get the same record, so one register `record` is enough. `mode` and `single_sweep` are copied in clock 2, together
  with the choice of the ring, `lengths` in clock 3. The first element of the new record can come at `rec` in clock 4; it
  is at `store_wr` in clock 5.
- If only XY waits, the host's `fresh` stays 1 and its next request is granted as in the first diagram.
- START follows in clock 2 only if no command stops it and a ring is free. If `hold` or a stop request is set, `stopped`
  rises in clock 3.
- `valid` of the ring that is written next, and `newest` with it, change in the clock after `start`.

**Release and START.** In the first diagram the ring is free in clock `n + 1`. A START that waited for it is chosen there
and `start` is 1 in clock `n + 2`.

## 6. Segment time

`seg_time` is the time from the trigger of ring 0 to the trigger of ring `sel` in core clocks (40 bits). It is 0 while
`sel >= count`. It is read **without a request**, while the sequence is held; the MCU writes `sel` and reads. `sel` is
the row behind the recorder's input `seg_sel`. Row and time go between the facade and the recorder directly, not
through the host read-out. The time comes from the segment table, not from the granted record. The time is taken at the trigger event, not at the end of the
record.

## 7. Host read-out

States: IDLE, WAIT (`want` high, no `done` yet), OWNED. `ready` is a register, not a state. A command (take, release,
re-window, arm, run/hold) acts in every state and wins over anything else in the same clock. A re-window acts only in
OWNED; it places the window again on the same record.

### 7.1 Host commands

One bus write gives one command, so two commands never meet in one clock. "End" means: `want` low, `ready` 0, FIFO empty,
state IDLE.

| Row | Command | Host read-out | Recorder |
|---|---|---|---|
| 0x58 | take | in every state: the window rows are copied, `ready` 0, FIFO empty, `want` low for one clock (an owned ring is released by this), then `want` high with the `kind` below: WAIT | - |
| 0x59 | release | in every state: end | - |
| 0x5B | re-window | OWNED: the window rows are copied, `ready` 0, FIFO empty, the window is placed on the same record; `want` stays high. IDLE and WAIT: nothing, the rows of the waiting take stay | - |
| 0x10 | arm | in every state: end | restart (section 4) |
| 0x15 | run/hold | in every state: end | - |
| 0x12, 0x14 | write of `run` or of the stop request | nothing | section 4 |

`kind` of a take, chosen in the clock in which `want` rises, and kept until `want` falls:

| `roll` setting | `kind` | Answer |
|---|---|---|
| 1 | LIVE | the record in flight |
| 0 | NEXT | the slot manager decides between the next, the unread and the held record (section 5) |

- The host never uses NEWEST. `run`, the stop request, the sweep and `hold` play no part in the choice.
- A restart by run 0 -> 1 or stop request 1 -> 0 does not end a request or free the host's ring. Only the commands of
  the table do. If such a restart switches roll on while the host waits, the request stays a NEXT, which a running roll
  never answers. Therefore the MCU ends each start with an arm (`mcu/fpgamap/src/start.rs`, `start`, `resume`).
- **Nothing old after a command:** a word that was requested from the store before the command, and arrives after it,
  must not get into the FIFO. This holds for every command that empties the FIFO. The answers take up to 4 clocks
  (section 2.1), the samples in the zip stage come on top.

### 7.2 When a row takes effect

A row that was written before a command is seen by that command, and one written after it is not. Today the facade
gives this: a direct row reaches its register one clock after a command written by the same bus write would reach the
block, and two bus writes are much further apart.

| Row | Copied by | Takes effect |
|---|---|---|
| `win_offset`, `win_words`, `zip_m1` | the host read-out, all three together | at a take, and at a re-window in OWNED. A write at any other time, also between the take and the grant, changes nothing until the next take or re-window |
| `sel` | nobody; it goes to the recorder, not to the read-out | in every clock: for a waiting NEXT in a held sequence until the grant, for `seg_time` always. After the grant a change does not touch the granted record |
| `roll` | the facade; a write waits there for the next arm, run 0 -> 1 or stop request 1 -> 0 | then: for the host at the next rise of `want`, for XY at the next frame toggle (section 11), for the recorder at the next START |
| `n`, `sequence`, `pre`, `post` | the facade, as `roll` | then: for the recorder at the next START (section 3). The readers do not look at them, they use `n`, `ring` and `fmt` of the record information |
| `sweep` | the recorder | a direct row, it does not wait in the facade: for the recorder at the next START, for the trigger block at once |
| `run`, stop request | nobody | at once (section 4) |
| XY rows | the XY reader, all together | at a frame toggle (section 11) |

`seg_time` follows a change of the `sel` register within 2 clocks. The three rows of the time are copied together in the
facade, 3 clocks after each write of `sel`, and keep that value until the next write: the MCU writes `sel` (the same value,
too) and reads the time in the next bus accesses. The words then always belong together.

### 7.3 Window and FIFO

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

These four hold their value from the grant until the next grant, also after a release. In a LIVE grant they are the
snapshot of the grant. The MCU reads them after `ready` has risen. `ready` is status bit 4; each rise of it, also after a
re-window, sets event bit 1.

**Port to the bus side** (`iface.FifoRead`, core clock):

| Signal | Driven by | Rule |
|---|---|---|
| `data` (16 bits) | read-out | the oldest word of the FIFO; valid while `valid` = 1 |
| `valid` | read-out | the FIFO has a word and `data` shows it. 0 when a command empties the FIFO |
| `pop` | bus side | one clock per bus read: removes the word. With `valid` = 0 it does nothing. In the next clock `data` and `valid` belong to the next word |

The bus side takes `data` and `valid` at the start of the bus read and gives `pop` at its end, only if `valid` was 1 at
the start. A read without a valid word sets event bit 3 (underrun) and removes nothing.

`win_words` = 0 is not allowed: `ready` would rise with an empty FIFO. A window longer than the ring is allowed, and the
samples repeat after one round.

## 8. Values that the implementation may choose

The number of clocks from a request to its grant as a reader sees it (at most 8 when the record exists), the fetch
rate (at least one store word per 8 clocks), and the clock in which `ready` rises. Benches must not test these exactly. No port carries a clock count, so nothing else
depends on these values.

## 9. Differences from the design built today

Each one has a short name. The comparison runner prints these names. A difference that fits none of them is an error. No difference is left without a decision. In two cases the
runner copies today's behaviour into the model and counts it, because the recorded stimulus fits today's run only:
- `settings_at_arm`, change of the ring size or away from SINGLE: today's restart, as an arm;
- `deep_unshown`: when today's design overwrites a deep record that nobody was given, the model may start, too.

What the model does without this is checked by the self-test.

| Name | Today | This contract |
|---|---|---|
| `lossless` | 35 elements are dropped at each start, and an element is written 32 elements and a few clocks late (section 10.2) | elements are dropped only after a restart, the end is seen at once. Records can start earlier and hold more elements before the trigger; a record stopped or read live also holds the elements that today are still in the delay line; a record that was dropped just before its end now finishes |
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
| `fmt_at_start` | `fmt` changes while the start still drops its 35 elements: no element of the old `fmt` was written, the record goes on | the record was already being filled, so it restarts (section 3) and begins up to 3 elements later than today's |
| `segment_time` | the segment time belongs to a take | read at any time while held, by `sel` alone |
| `paired_fifo` | one FIFO of bytes per channel; in SINGLE both hold the same samples | one FIFO of 16-bit words, section 7 |
| `ready_threshold` | min(`win_len` + 1, 1000) values in each FIFO | min(`win_words`, 1000) words |
| `short_full_window` | a full-ring SINGLE window has the full length; the trigger moves by one sample | one sample shorter, trigger fixed |

### 9.1 Differences that the comparison does not show

The recorded benches have neither the XY picture nor the way of the data into the FIFO, so the runner prints no name for
these.

| Name | Today | This contract |
|---|---|---|
| `xy_waits` | XY asks once per frame. If no finished record is there, it goes back to rest until the next frame toggle, and the old picture stays. In the deep layout a finished record is there only for a moment, so the XY picture hardly moves while the scope runs | the request waits for the FINISH, and is renewed at each frame toggle. XY gets each deep record that finishes while it waits. The grant can come in the middle of a frame (section 11) |
| `xy_settings_waiting` | XY copies its settings at a frame toggle only when it is at rest | also at a frame toggle while it waits. `xy_on` is one of these rows: it is looked at at a frame toggle only (section 11) |
| `one_fetch` | each channel reads the store for itself, so each DUAL and PEAK word is read twice | one stream of store words fills the one FIFO |

## 10. For the model

Nothing in this section is part of the contract. File names are relative to `fpga/`.

**Names in the model.** `SlotPort` stands for the take port and for `seg_sel` (`sel`). It keeps `grant` as a level until
`want` falls; its first clock is the clock of `done`, and `info` is `record`. `Recorder.record_no` only lets the model
check that nobody writes into an owned ring.
`Recorder.op` is the operation in APPLY; for START and FINISH this is the strobe of the design. The model looks at `run`,
`stop` and the restart one clock later than the design (section 4.2): it cancels a START or FINISH where the design does
not set the strobe.

### 10.1 Rows to have in the self-test
Each row must fail when its rule is switched off. `selftest.py` has these rows (some of them as two) and does both runs.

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
| delay | an element is written 3 clocks after the arrival of the element 32 later. With one element per clock the last written `idx` is 34 behind the input; with gaps in the stream it is less, down to 32 | `hds307s/recorder.py` `_delay_line`, `_write_stage`; `SD_LAG` in `verify/recorder/tb_recorder.v:207` |
| LIVE take | the last element is the newest one that had arrived 5 clocks before `info` is valid (one clock after `ack`), minus 32 | `_take_common`, `_reader_answer` |
| dropped at the start | `SKIP` = 35 delayed elements; `GRACE` = 8 clocks after a finished record | first-design `recorder.py` (deleted FR2-D7W; the same rules: `record_writer.py`, `slot_manager.py`) |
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
| `verify/recorder/tb_recorder.v` (deleted FR2-D7W, git history) | default; `-Ptb_recorder.SLOTS=1` on the deep build; `-Ptb_recorder.DEEPRT=1` | `RESULT ok=<n> bad=<n>` (`bad=0` = pass) |
| `verify/readout/tb_readout.v` | default; row groups by `+rows=<hex mask>` | `RESULT ok=<n> bad=<n>` |

`verify/recorder/verify.sh` and `verify/readout/verify.sh` show how the Verilog and `fields.vh` are made and started
(`run_tb`). They run on the build host. Each prints a `VERDICT` line at the end.

- Stream data: lane `l` of element `x` is `h(x, l)`, `tb_recorder.v:48` and the same function in `tb_readout.v:46`.
  Neighbouring elements differ, so a value can be checked against an expected `idx`; the value alone does not give the
  `idx`.
- Trigger: `tb_recorder.v` fires 0 to 39 clocks after the arm rise (`$random`), `tb_readout.v` after 20. `idx` is the
  one of 6 clocks earlier (`hist[5]`, `Trigger.LATENCY`), so it can lie before the arm rise.
- The benches use `$random` inside, so the stimulus cannot be rebuilt in Python. It must be recorded.

### 10.4 The comparison (`verify/model/verify.sh`)
1. A second top module, `verify/model/tap.v` (deleted FR2-D7W, git history), reads the bench's signals by their hierarchical names and writes a trace
   file. The benches stay unchanged. Icarus Verilog 13 compiles two top modules with the options of `run_tb`, for the
   three builds of `tb_recorder.v` and for `tb_readout.v`. `run_tb` takes `tap.v` in its list of design files.
2. Trace: element runs (clock, first `idx`, `fmt`, count), events, changes of settings and commands, store write runs,
   finished records with their information, take answers, FIFO reads (channel, value), the reset input of the design at
   each change (`N`). The benches reset the design between their parts; the chip has no reset. The state after a reset is
   the one after power-up (section 12), and nothing counts while the reset is active. In the write clock the `idx` of
   the element being written is `dut.dut.last_idx` in `tb_recorder.v` and `rec.dut.last_idx` in `tb_readout.v`. The tap
   should also check the data against `h(last_idx, lane)`. The register has this name in all these builds.
3. A Python runner replays the trace into the model, pairs the records by the trigger's `idx`, and compares sample by
   sample index: last element, first element, content, take answers, FIFO values. Each difference gets a name of
   section 9 only if a rule for that name predicts its size; else the runner fails. Two LIVE answers are not compared by
   their distance, which depends on the gaps in the stream: each must end with the newest element its design had written. Whether a record was unread and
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
- `TRIG_AHEAD` = 1 and `TRIG_LATENCY`: `Trigger.LATENCY >= REC_D + 1` is asserted when the trigger is built, and the bench
  `verify/trig_align/` (front end and trigger connected by `raw`) checks at every event that `d = trig.idx - newest` lies in
  [-TRIG_LATENCY, TRIG_AHEAD], equals `+1` if `k > LATENCY - 2`, else `-floor((LATENCY - 2 - k) / D)`, that `trig.idx` is the
  `idx` of the first element that holds the new value, and that each of -2, -1, 0 and +1 occurs; `-TRIG_LATENCY` itself is a
  bound with a margin of 2 and is not reached.
- Roll with `n` = 0 is not covered by the recorded benches: `tb_recorder.v` and `tb_readout.v` reach roll only with depths
  that fit one of two rings. The contract and the model take `n` = 0 and 1.
- **Register rows** (closed; 46-register-map.md): `win_offset` 0x50, `zip_m1` 0x51, `win_words` 0x52, `sel` 0x53 `seg_sel`,
  `seg_time` 0x54-0x56, `length` 0x5A `take_len`, `start` 0x5C `take_start`, `ref` 0x5D bits 14:0 and `triggered` 0x5D
  bit 15, the FIFO 0x5E `record_fifo`; `roll` 0x13, `pre` 0x16, `post` 0x18, `sequence` 0x1A bit 0, `n` 0x1B `ring_log2`,
  `count` 0x1C `seg_count`. Event bit 1 is `record_ready`.

### 10.6 Port values of each clock (`verify/model/vectors.py`)
The runs of the self-test can write what each port of the recorder's parts shows in each clock. A bench of one part plays
the inputs and compares the outputs, so the parts can be built and tested apart from each other.

    python3 fpga/verify/model/selftest.py --vectors DIR [ROW ...]

- One file per model run, `DIR/<row>.<number>.vec`. Without a row name it writes all rows of the self-test, except those
  with a recorded trace, and the `PORT_RUNS`. `port_commands` puts every command in each clock around a FINISH,
  `port_restart` puts a restart in the clocks before, in and after each `start` and `finish`,
  `port_random_<seed>` mixes commands, settings, requests and formats. These are the main test of a part.
- The first line has the column names, then there is one line per clock, values separated by one space. The first column,
  `clock`, is a decimal number. The others are the ports of `SlotManagerPorts`, `RecordWriterPorts` and
  `SegmentTablePorts` with their names in `iface.py`, and their values are hexadecimal with all digits of the port. The
  emitted Verilog has the same names with `__` in place of the dot.
- Signals that connect two parts have one column. `writer.*` is `control.*` at the writer; `writer.finish` and
  `writer.ring` are `finish` and `ring` at the table. `table.*` is `access.*` at the table.
- A digit `x` is undefined. At an input the bench may drive any value there, at an output it does not compare the digit.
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
- Next to the blocks `tb_replay.v` runs the port rules of `recorder/port_rules.v` on the signals between the slot manager and
  the writer: strobes, `start` only while idle, `finish` only after the end, a stable `extent`, `ring` and `mode` change only
  after `start`. For the three blocks connected, one `owned_ring_rule` per reader adds: no `we` into a ring that a reader owns,
  unless it has it as LIVE of the record in flight (section 4, START).
- The files are made when they are needed and are not kept in the repository (all rows: about 360000 lines, 70 MB).

## 11. XY reader

XY draws one dot per element of a DUAL record into a picture of 200 x 200 screen pixels, the **plane**. It uses its own
take port (section 5) and its own store read port (section 2.1). It has no window rows and nothing in common with the
host read-out. Core clock.

**Settings**, copied together at a frame toggle in REST or WAIT:

| Row | Bits | Meaning |
|---|---|---|
| 0xD0 `xy_on` | 1 | XY picture on |
| 0xD1, 0xD4 `xy_off` CH1, CH2 | 16, signed | added to the sample |
| 0xD2, 0xD5 `xy_scale` CH1, CH2 | 16, unsigned | factor, 1024 = 1 pixel per code |
| 0xD3, 0xD6 `xy_pos` CH1, CH2 | 16, signed | position, in pixels |
| channel enables | 2 | both must be 1, else the plane stays empty |
| `roll` | 1 | chooses the `kind` |

**Port to the display** (`iface.XyPlane`): `frame` changes its level once at the start of each LCD frame and is already
synchronised to the core clock; a change is the **frame toggle**. `xy` is the copied `xy_on`; the display shows the
plane instead of the traces while it is 1. `xy_we`, `xy_addr` (0 to 19999) and `xy_bit` write one plane bit per clock.

**States**

| State | `want` | What happens |
|---|---|---|
| REST | low | at a frame toggle: copy the settings; if `xy_on` = 1, ask |
| WAIT | high; `kind` = LIVE if `roll` is 1, else NEWEST | at the grant: copy the information, go to READ. At a frame toggle without a grant: lower `want` for one clock, copy the settings, ask again (if `xy_on` = 1). A grant wins over a frame toggle in the same clock |
| READ | high | clear the plane, draw the record, then lower `want`: REST. A frame toggle in READ is ignored. The clearing starts at the grant, also in the middle of a frame (below) |

- So XY takes at most one record per frame. NEWEST gives the same record again in each frame while no newer one has
  finished; it is drawn again, with the settings of that frame.
- Only the end of READ and the renewal in WAIT lower `want`. `xy_on` is copied at a frame toggle like every XY row and is
  not looked at in between: a write of `xy_on` = 0 while a record is read changes nothing. The record is read to its end;
  XY rests at the next frame toggle and asks no more. While XY waits, the write takes effect at the renewal: `want` falls
  and XY rests. An arm or a run/hold command does not. A START that needs the ring waits until XY has drawn it
  (section 4).
- **Clear and draw at the grant.** XY clears the plane and draws when the grant comes, also in the middle of a frame; it
  does not wait for the next frame toggle. A deep recorder never waits for a frame toggle. The plane has one buffer, so
  the LCD frame in which this happens can show a partly drawn picture.
- Clearing takes 20000 clocks, one bit each. Drawing takes about 5 clocks per element today, 1.3 ms for 32768 elements.
  Together they are much shorter than one LCD frame.

**Dots.** For `i` = 0 to `length - 1` the element at ring position `(start + i) mod capacity` gives one dot. All
elements of the record are drawn, also those before `pre`. If `start` is odd, the first store word holds one element of
the record only.

    y(c) = (((sample(c) + xy_off(c)) * xy_scale(c)) >> 10) + xy_pos(c)       (exact; >> rounds down)
    column = 100 + y(CH1) ,  row = 99 - y(CH2)                               (CH1 up = to the right, CH2 up = up)
    xy_addr = row * 100 + (column >> 1) ,  xy_bit = 1

- There is no dot if `y` of either channel is outside -100 to +99. The dot is left out, not moved to the edge.
- `sample + xy_off` needs 18 bits, the shifted product 20 bits (it is cut to them, as today), the sum with `xy_pos` 21
  bits, all signed.
- One plane bit covers two columns.
- SINGLE or PEAK record, or a DUAL record with a channel off: XY takes the record, clears the plane, draws no dot and
  releases the ring. The plane stays empty.
- In a LIVE record the ring keeps filling while XY reads. In a full ring the oldest elements can be overwritten by the
  newest ones before they are drawn. Roll is used at slow time bases only, so this touches a few dots at most.

## 12. State after power-up and after a restart

The core has **no reset signal**. Registers get their power-up value when the FPGA is loaded, and the core clock starts
only after the PLLs have locked. A new load of the FPGA is the only way back to this state; after it the MCU writes all
rows again. A restart (section 4) changes only what the last column says.

| Register | After power-up | A restart |
|---|---|---|
| all rows in the facade | 0: `run` = 0, stop request 0, `roll` 0, `xy_on` 0 | `roll`, `n`, `sequence`, `pre` and `post` take the values written last |
| writer state | IDLE | IDLE; the record in flight is dropped |
| `trig.arm` | 0 | 0 |
| DROP counter | any value: the first record can only start after run 0 -> 1, and that is a restart | `SETTLE_CLOCKS` and one element |
| `valid` of all rings, `count` | 0 | unchanged; the next START may clear them |
| layout of the last record | none: the first START is always one of a new layout | unchanged |
| `newest` | any value, because `valid` is 0. The model uses 1, so that the first record of the normal layout goes to ring 0. A new layout sets it to this value again | unchanged |
| `hold`, `unshown`, `fresh` of each reader | 0 | 0 |
| "sequence running" | 0 | 0 |
| record information, segment times | undefined; never shown while `valid` = 0 or `sel >= count` | unchanged |
| `owned` of each reader | 0 | unchanged (the host lowers `want` at an arm, section 7.1) |
| `done` at the take port, `start`, `drop`, `finish` | 0 | `drop` is 1 for one clock; a grant already in APPLY is still made |
| `busy`, `live`, `ended` | 0 | 0 |
| `record` at the take port, `extent` | undefined; valid as in sections 4.2 and 5 | unchanged |
| `want` of each reader | 0 | host: 0 at an arm; XY: unchanged |
| `kind` at the take port | undefined while `want` = 0 | unchanged |
| host state, `ready` | IDLE, 0 | at an arm IDLE, 0; else unchanged |
| copied window rows | undefined until the first take | unchanged |
| FIFO | empty | at an arm empty; else unchanged |
| `start`, `length`, `ref`, `triggered` for the MCU | 0 | unchanged |
| XY state, copied `xy_on` | REST, 0 | unchanged |
| plane | all bits 0; not shown while the copied `xy_on` is 0 | unchanged |
| status bits `stopped`, "a record exists", `ready`; all event bits | 0 | they follow their registers; event bits stay until the MCU clears them |
| store | undefined | unchanged |
| turn of the store read ports | any reader | unchanged |

"Undefined" is a permission for the implementation. Today these registers are 0 as well.
