# fpga-model

Host-only recording model of the FPGA register file (interface v3) for the host tests of the
HDS307S app: one `regs::Bus` double instead of a hand-written one per test file. Never a
firmware dependency.

`RegFile` does three things on every access:

1. It checks the access against the row's kind from the generated table (`regs::ROW_KIND`,
   built from `regmap_v3` by `mcu/regs/build.rs`). A write to a read or FIFO row (other than a
   `regs::KEYED_WRITES` key), a read of a settings, strobe, pointer or stream row, or any access
   to an address without a row panics with the row's address, name and kind. On the FPGA such
   a read returns 0 and such a write is lost, so it is a program bug.
2. It logs the access (`log`: `('w' | 'r', row, value)`, the value written or the value the read
   returned) and keeps the last value written to every row (`written`: what the FPGA holds, the
   readback a behaviour may use).
3. It hands the access to the test's `Behaviour`: the scenario's FPGA (status bits, FIFO words,
   fixed ID rows, a record, eye or take model). A read no behaviour answers returns 0.

`RegFile<B>` dereferences to its behaviour, so a test reads and sets the scenario state as
fields of the model (`eye.records`, `eye.zone_a = false`).

## Modules

- `adc_link`: the link rows of the link boards and the ADC behind them, on request with the clock chip
  of its sample clock (`LinkModel`, `Adc`, `ClockChip`).
- `burst`: `regs::Burst` on the take model (a FIFO burst is pops of its FIFO row).
- `shared`: `Shared`, a register file shared by reference (`&Shared<B>` is a bus).
- `take`: the take model (`Take`, `Record`, `Request`, `Window`, `Fmt`, `HostState`).
- `trigger`: the clock model of the trigger (`fpga/scope/trigger.py`).
