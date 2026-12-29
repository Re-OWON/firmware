# readout/ - bench of the host read-out

`tb_readout.v` runs the read-out block (take port, window placement, `ready`, FIFO words) with the real store and compares it
with the host reader of the record model (`docs/developer/47-record-contract.md`, host read-out). `../model/readers.py` writes the steps
(`bench.txt`); numbers are hexadecimal:

    clock CMD SETTINGS DONE RECORD WANT KIND EMPTY HELD
                        one clock with these inputs. After its edge: `want`, `kind` (if `want` is
                        1), with EMPTY = 1 no FIFO word and `ready` 0; from then on the read rows
                        show the record HELD (the bits outside HELD_MASK are `ready`)
    idle CLOCKS EMPTY   nothing happens: `want` and `kind` as before; with EMPTY = 1 no FIFO word
                        and `ready` 0 in each clock
    ready LIMIT         `ready` rises within LIMIT clocks; no word is read before
    words ...           ../model/fifo_reader.vh

Settings and record hold random values in each clock in which the block has no reason to look at them. In every clock:

- `want` and `kind` stay as the last step left them, also while the words are read;
- the read rows show the held record, their unused bits are 0;
- no store read while `want` is 0, or before the grant of the request;
- `ready` rises only in the clock after a `record_ready` pulse, which lasts one clock; it falls with a command and only then.

When the pulse comes is not checked to the clock: LIMIT bounds it above, and the BURST of the words that follow bounds it below.
