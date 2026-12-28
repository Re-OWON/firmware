# drivers

The chip drivers the app and the own bootloader share, one source. No state of its own; the host doubles are behind the
feature `test-support`. Tests: `adc` has its own in `src/adc.rs`; the user drive, the NOR transfer and the mass storage are
tested on the host doubles in `fw`.

## Modules

- `adc`: the battery ADC and the external-power sense
- `clock`: 120 MHz set-up, cycle counter, watchdog kick
- `config_flash`: SPI1, the FPGA configuration flash (id, read and CRC only; pin release)
- `drive_flash`: the SPI0 user drive
- `gpio`: pin modes, port A with its power key and power hold
- `host`, `nor_host`: host doubles of the register blocks and the NOR chip (feature `test-support`)
- `msc`: USB mass storage (feature `mass-storage`); the guard of the calibration file (feature `table-guard`, app only)
- `nor`: the SPI0 NOR transfer and its commands
- `ports`: GPIO ports, RCU
- `power`: the watchdog start and the power key, shared with the RAM loader
