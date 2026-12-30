# prefetch/ - bench of the window reader of the host read-out

`tb_prefetch.v` runs the prefetch block (window position to FIFO words) with the real store and compares it with the host reader
of the record model (`docs/developer/47-record-contract.md`, host read-out). `../model/readers.py` writes the steps (`bench.txt`); numbers
are hexadecimal:

    window LOW N RING FMT FIRST ZIP_M1   `run` is 0 for LOW clocks, then 1 with this window. The
                                         inputs hold random values until the block may look at
                                         them: 2 clocks before `run` rises, `first` 1 clock. LOW =
                                         1: the window that is there already
    idle CLOCKS                          no word is read
    full LIMIT                           no word is read for LIMIT clocks; then the FIFO holds 1000
                                         to 1024 words
    words ...                            ../model/fifo_reader.vh

In every clock: level 0 and no word from the clock after `run` falls until it rises; never more than 1024 words.
