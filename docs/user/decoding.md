# Decoding

Measure, page 2, Decode. The scope reads a bus from the trace and writes the values under it.

| bus | inputs | setup |
|---|---|---|
| UART | one channel | baud rate, 7 or 8 bits, parity |
| I2C | SCL and SDA, one channel each | none |
| SPI | clock and data, one channel each | clock edge, bit order; there is no chip select |
| CAN | one channel | bit rate, 10k to 1M |
| LIN | one channel | baud rate |
| Modbus RTU | one channel | baud rate, parity |
| DMX512, 1-Wire, NEC infrared, DALI | one channel | none |
| WS2812 | one channel | RGB or RGBW |

Page 2 of the menu:

- **Format:** Hex, ASCII or Dec.
- **List:** the decoded frames of a stopped record as a table. Up and Down choose a row, Left and Right a page, Left + Right together move the screen to
  that frame. Return, with no menu open, goes to the next frame with an error.
- **Export:** writes the list to `DECODE.CSV`.

## Trigger on a value

1. Choose the bus in the Decode menu and switch its channels on.
2. Trigger, page 3, Mode: Serial. The last page then has "Serial" with the protocol and the value.

There is no serial trigger for 1-Wire, NEC, WS2812 and DALI; Modbus uses the one of UART.
