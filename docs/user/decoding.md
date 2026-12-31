# Reading a bus

The scope reads the bytes of a serial bus and writes them below the trace. Try it with the test signal of the
generator, from the start state of [a first signal](first-signal.md#5-why-2-v).

## Read the test signal

1. Press Mode twice for the generator screen, then F1 (Wave) until it reads Arb.
2. Go to the row Type with F4 and press Down until it reads UART.
3. Leave the row Frequency as it is: Type has set it for 9600 baud.
4. Press Mode for the oscilloscope.
5. Press Auto, then HOR, and set 1 ms per division with Up and Down.
6. Press Measure, F4 for page 2, F1 (Decode). Press F1 (Decode) until it reads UART.
7. Press F3 (Setup), then F1 (Baud) for 9600, F2 (Bits) for 8 and F3 (Parity) for None.

![Trig, 500 mV and 1 ms per division: the bytes 55 A7 3C E1 below the trace](img/decode-uart.png)

"Timebase too slow" below the trace asks for a shorter time per division.
While the scope runs with a length of 32K or 64K, only a part of the screen is decoded. It begins a little before the
trigger and is about a quarter of the screen at 32K and an eighth at 64K, more at some times per division. Two grey brackets
on the row below the trace enclose this part. After Run/Stop the whole screen is decoded.
A byte or frame that does not fit into this part is complete only after Run/Stop.
SPI without a pause of the clock in this part, and 1-Wire without a reset in it, show nothing until Run/Stop.
The row holds at most 64 items after Run/Stop and 32 while the scope runs: with more on the screen, a bracket stands after the
last one, and the List has all.
"No signal" means a flat line: check the probe and the channel. "No frames" comes only after Run/Stop and means a signal
without a whole frame: check Baud and Invert, or set a longer time per division so that a whole frame is in the record.

## Your own bus

Connect the ground of the probe to the ground of the circuit, and set Probe to the value of your probe.

| bus | connect | set in Setup |
|---|---|---|
| UART | the line to channel 1 | Baud, Bits, Parity |
| I2C | SCL to channel 1, SDA to channel 2 | nothing |
| SPI | clock to channel 1, data to channel 2 | Clock edge, Bit order |
| CAN | CAN_H to channel 1 | Bit rate |
| LIN | the line to channel 1 | Baud |
| Modbus RTU | the line to channel 1 | Baud, Parity |
| DMX512, 1-Wire, DALI | the line to channel 1 | nothing |
| NEC | the output of the infrared receiver to channel 1 | nothing |
| WS2812 | the line to channel 1 | RGB or RGBW |

With the two lines swapped, change Inputs (F2) instead of the cables. SPI is read without the chip select, so
connect the bus while only one chip is in use. The words start after a pause of the clock.

UART, Modbus and DMX512 are read with the line high at rest. If it rests low, as with RS-232, line B of RS-485 or D- of DMX512,
set Invert of the channel to On.

Wrong bytes or errors on a UART mostly mean a wrong Baud, or a line that needs Invert. If you do not know the baud rate, press Find (F4) in
the UART setup. Find needs a signal that triggers: it reads two records, and gives up after 5 s without them. While a
decode log runs, Find is refused. Find chooses from the rates of Baud: for a line at another rate it can name the nearest
one, and the bytes are wrong. Or measure the shortest pulse with a cursor: the rate is 1 / its length.

## Find one frame in a long record

1. Press Run/Stop.
2. Set Measure > Decode > List (F2 on page 2) to On, and close the menu with Return.
3. Up and Down choose a row, Left and Right a page. An entry with an error is red.
4. Press Left and Right together: the chosen frame moves to the centre of the screen, or as near as the ends of the record
   allow, behind the list. Set List to Off to see it.

![Stop: 55 A7 3C E1 in rows 2 to 5. Row 1, 0A, is wrong: the record begins in the middle of a message. The scope cannot tell, so it is not red](img/decode-list.png)

Return, with no menu open, goes to the next entry with an error. Measure > Decode > Export (page 2) writes the list to
`DECODE.CSV`. With Format ASCII the file still writes the data as hex.
Its times count from the trigger position. A record stopped before its trigger, or a rolling one, has no event there.

## Stop at one value

The trigger can wait for a byte or an address. Example: the byte A7 of the test signal.

1. Choose UART in the Decode menu as above, and press Return until no menu is open.
2. Press Trigger, F3 (Type) until it reads Normal. Press F4 twice for page 3, then F1 (Mode) until it reads Serial.
3. Press F4 twice for page 5, then F1 (Serial). Press F4 for the next page, F1 (Digit 1) for A and F2 (Digit 0) for 7.
4. The box at the top left reads Trig, and the trigger point is at the end of A7.

An address has more digits, and CAN and I2C have the fields ID or R/W on the first page.

This works for UART, Modbus RTU, I2C, SPI, CAN, LIN and DMX512, not for 1-Wire, NEC, WS2812 and DALI.

SPI compares only the first word after a pause of the clock. With LIN the value is the ID of the
frame. With DMX512 every slot of that value stops the scope.
On UART, Modbus RTU or DMX512 without pauses between the bytes, the scope can stop at a wrong place until the first pause.
