# port_rules/ - port rules of the record writer, as a checker

`port_rules.v` holds two checkers, plain Verilog-2001, that only watch and drive nothing in the design: `port_rules` (the ports of
WriterControl and RecordProgress) and `owned_ring_rule` (one per reader). `errors` counts every clock in which a rule is broken
(one count per rule and clock); the name of each rule and the time of its first break are printed once.

| rule of `port_rules` | meaning |
|---|---|
| strobes | `start`, `drop` and `finish` are never 1 in the same clock |
| start | `start` only while `busy` = 0 |
| finish | `finish` only while `ended` = 1 |
| extent | `extent` is the same in every clock of `ended`, the clock of `finish` or `drop` included |
| ring | `ring` and `mode` change only in the clock after `start`: they stay from there until the clock after the next `start` |

A digit x in a signal is a value like any other (the comparison is `!==`): an input that is x in one clock and defined in the next
counts as a change. `start`, `drop`, `finish`, `busy` and `ended` count only when they are 1.

**Use.** The replay bench (`../model/tb_replay.v`) and the slot manager bench instantiate it once, next to the block under test, on
the signals between manager and writer. The bench clock is the block's clock; `errors` is read at the end of a run, or of a row,
and must not have grown. While `rst` = 1 nothing is checked and the next clock counts as the first one: a bench that resets the
block between two rows gives the same reset here. The inputs are sampled at the rising edge of `clk`, so a bench must drive them
away from the edge.

## Proof that the checkers can fail (`verify.sh`)

- good: the model writes the vector files of `port_commands` and `port_random_0`; no checker may count an error on any.
- broken: for each rule `port_rules_edit.py` changes one line of a vector file. The run must print the message of that rule only, at
  the time of the changed clock (8 * clock + 4 ns), and count 1 error, in the checker of that rule. ring and mode are two inputs
  of one rule, own_xy and own_host the instances of `owned_ring_rule` for the two readers.

| RULE | what the script changes |
|---|---|
| strobes | a line with start = 1 also gets drop = 1 |
| start | a line in flight (busy = 1, no strobe) gets start = 1 |
| finish | a line without ended and without strobe gets finish = 1 |
| extent | the last clock of an ended record (the clock of finish, after at least one more clock of ended) gets a changed extent |
| ring, mode | the last line of the file gets another ring or mode (it is the line after a clock without start) |
| own_xy, own_host | the clock after the grant of a finished record to that reader, while the other reader asks for nothing, gets a store write to the first address of the granted ring (not ring 0) |

`tb_port_rules.v` reads one line per clock: the clock number and 18 signals in binary. The inputs of a line change at the time 8 * n
and are sampled at 8 * n + 4 (ns), n = the clock number, which is the time the checkers print. The file must be read to its end:
a missing file, a read that stops early, a clock number that does not count up from 0 and a file with no line print BAD.
