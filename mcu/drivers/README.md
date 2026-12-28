# drivers

The chip drivers the app and the own bootloader share, one source. No state of its own; the host doubles are behind the
feature `test-support`. Tests: host tests in `fw` and `boot`.

## Modules

- `clock`: 120 MHz set-up, cycle counter, watchdog
- `fmc`: register steps of the internal flash (the range check is the caller's)
- `ports`: GPIO ports, RCU; `gpio`: pin modes, port A with its power key and power hold
- `nor`: the SPI0 NOR transfer and its commands; `drive_flash`: the SPI0 user drive
- `adc`: the battery ADC and the external-power sense; `config_flash`: SPI1, the FPGA configuration flash (id, read and CRC only; pin release)
- `msc`: USB mass storage (feature `mass-storage`); the guard of the calibration file (feature `table-guard`, app only)
