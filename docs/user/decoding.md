# Reading a bus

The scope reads the bytes of a serial bus from the trace and writes them below it. Try it first with the test
signal of the generator: connect GEN Out to channel 1. After that you connect your own bus.

## Read the test signal

1. On the generator screen press F1 (Wave) until it reads Arb.
2. Go to the row Type with F4 and press Down until it reads UART. From the first entry these are three presses.
3. Leave the row Frequency as it is: Type has set it for 9600 baud.
4. Set Load to High Z, press Run/Stop for the output, and Mode for the oscilloscope.
5. Press Auto, then HOR, and set 1 ms per division with Up and Down.
6. Press Measure, F4 for page 2, F1 (Decode). Press F1 (Decode) until it reads UART.
7. Press F3 (Setup) and set Baud to 9600, Bits to 8 and Parity to None.

![The UART test signal and its bytes 55 A7 3C E1](img/decode-uart.png)

The line below the trace reads 55 A7 3C E1. "Timebase too slow" there asks for a shorter time per division.

## Your own bus

Connect the ground of the probe to the ground of the circuit, and set Probe to the value of your probe.

| bus | connect | set in Setup |
|---|---|---|
| UART | the line to channel 1 | Baud, Bits, Parity |
| I2C | SCL to channel 1, SDA to channel 2 | nothing |
| SPI | clock to channel 1, data to channel 2 | Clock edge, Bit order |
| CAN | one line to channel 1 | Bit rate |
| LIN | the line to channel 1 | Baud |
| Modbus RTU | the line to channel 1 | Baud, Parity |
| DMX512, 1-Wire, NEC, DALI | the line to channel 1 | nothing |
| WS2812 | the line to channel 1 | RGB or RGBW |

With the two lines swapped, change Inputs (F2) instead of the cables. SPI is read without the chip select, so
connect the bus while only one chip is in use.

Wrong bytes or errors on a UART mostly mean a wrong Baud. Measure the shortest pulse with a cursor: 1/ΔT is the baud
rate.

## Find one frame in a long record

1. Press Run/Stop: the record stands still.
2. Set Measure > Decode > List (page 2) to On, and close the menu with Return.
3. Up and Down choose a row, Left and Right a page. An entry with an error is red.
4. Press Left and Right together: the trace moves to the chosen frame.

![The list of the decoded bytes](img/decode-list.png)

Return, with no menu open, goes to the next entry with an error. Measure > Decode > Export (page 2) writes the list to
`DECODE.CSV`.

## Stop at one value

The trigger can wait for a byte or an address, so that the scope shows only the frame you look for.

1. Choose the bus in the Decode menu as above.
2. Set Trigger > Mode (page 3) to Serial.
3. Press F4 until the page with Serial shows, and open it. Set the value with the fields "Digit".

This works for UART, Modbus RTU, I2C, SPI, CAN, LIN and DMX512, not for 1-Wire, NEC, WS2812 and DALI.
