# Power, battery and charger

"Found by" and "sure" are used as in [Board and chips](board.md); **open** = used by our code, not proven. Paths of the code are
below `mcu/`.

## Switching on and off

| fact | found by | sure | code |
|---|---|---|---|
| PA0 is the power key, high while pressed. PA1 holds the power: low = the scope is off once the key is let go | original firmware; in use | yes | `drivers/src/gpio.rs` |
| a reset of the MCU drops PA1, so the scope goes off unless the start code raises it at once | original firmware; seen on an HDS307S | yes | `boot` |
| choices of the power-off time: 10, 30, 60 minutes, never. The original firmware counts from the last key press; USB does not count as use | original firmware; seen on an HDS307S | yes | `app/src/timers.rs`, `SHUTDOWN_MS` |

## Battery

| fact | found by | sure | code |
|---|---|---|---|
| one lithium cell, size 18650 | seen on an HDS307S | yes | |
| the MCU measures it on PC5 (ADC channel 15) behind a divider, against its internal reference | original firmware; in use | yes | `drivers/src/adc.rs` |
| divider ratio 1.459. Our readings are about 3 % high | one comparison with a meter | open: not calibrated against the cell | `drivers/src/adc.rs`; `app/src/low_battery.rs`, `READING_HIGH_PERMILLE` |
| the original firmware says "Low Battery" and switches off at about 3.48 V at the cell | original firmware; one meter reading | likely | |
| the original firmware does not check the battery while external power is present | original firmware | yes | |

## Charger

The charger is an SGM41511. It could be set over I²C, but nothing on the board does so: neither the original firmware nor the original FPGA
image has such a bus. So it runs with the values it has after power-on.

| fact | found by | sure |
|---|---|---|
| no program sets the charger | original firmware and FPGA image | yes |
| charges to 4.208 V with up to 2.04 A; pre-charge and end current 180 mA; safety timer 6 h | data sheet, power-on values | likely: not measured |
| cuts the battery off below 2.0 to 2.45 V | data sheet | likely: not measured |
| input limit 500 mA or 2.4 A, chosen by the level of one pin of the charger | data sheet | likely |
| what drives that pin; it is neither the MCU nor the FPGA | not traced | open |
| PB0 of the MCU is low with external power | original firmware; in use | yes |
| PB0 comes from a status output of the charger | guess | open |

With a limit of 500 mA the scope can use as much as the port gives, so the battery may not charge while it runs.

## Consumption

One HDS307S with our firmware, oscilloscope mode, generator off, battery nearly full. Read by eye from a USB power meter in
the cable; running from the battery was not measured.

| state | brightness | power |
|---|---|---|
| running | 10 % | 2905 mW |
| running | 50 % | 3088 mW |
| running | 100 % | 3333 mW |
| ADC clocks off | 10 % | 2585 mW |

The backlight takes 45 to 50 mW per 10 % of brightness, the clocked ADC about 320 mW.
