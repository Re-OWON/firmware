# decode

The bus decoders of the scope: one per protocol, pure (`no_std`, no heap, fixed RAM), fed with
the samples of a record in order and in chunks of any size. The sections below hold the rules of
the decoders; the module headers in the sources give the short form. The rules of `dali` are in
`dali.rs` itself.

## Modules

- `byte`: the byte sampler shared by the UART, LIN, DMX and Modbus decoders (Schmitt level,
  falling-edge frame start, per-bit centre sampling)
- `can`, `dali`, `dmx`, `i2c`, `lin`, `modbus`, `nec`, `onewire`, `spi`, `uart`, `ws2812`: the
  protocol decoders
- `edges`: the level-edge tracker of the timing decoders (1-Wire, NEC, WS2812, DALI)
- `level`: the record's range, the Schmitt threshold made from it, the two-lane level tracking
  and the bit period
- `job`: the decode job that feeds a decoder from the take runs' reads (RUN and hold)
- `list`: the one result list, `Entry` and `EntryList`
- `menu`: the Measure > Decode options and their stored word
- `table`: the event list's table (page, row moves, time column, CSV row)
- `text`: the bus-row label, the entry text and the `DECODE?` tokens
- `patterns`: the bit patterns of the test stimulus, shared by the generator and the host tests
- test builds only: `garbage_tests` (random input into every decoder), `options_tests` (the
  options against their stored word), `test_support` (the signal generator of the timing
  decoders' tests)

## Rules of the decoders

### uart

UART decode of one record: pure, `no_std`, no heap, fixed RAM.

Use, two passes over the same record in sample order (the take path reads a record in chunks,
see the module header of `mcu/fpgamap/src/take_run/mod.rs`):
 1. `decode::level::Range::add_pops` over the whole record -> `Range::threshold()` = 50 % of the
   record's min..max
    with a hysteresis band (None for a flat record: nothing to decode);
 2. `Uart::new(cfg, threshold)`, then `feed_pops` per chunk in order into the caller's
    `decode::list::EntryList` (the job owns the one list), any chunk size (the result does not
    depend on how the record is cut); the list's `entries()` = the decoded bytes (`Kind::Data`),
    at most `MAX_ENTRIES`.

Why the threshold is a caller-supplied pass and not a running min/max: the threshold must be the
WHOLE record's 50 % before the first bit is judged; a running min/max would judge the first
frames with a threshold of the samples seen so far (a record starting on the idle-high line has
no low level yet), and the output would depend on where the record starts. The job (section
"job") does both passes in one read: it decodes with the thresholds of a read before.

Line model: idle high, start bit low, data LSB first (8 or 7 bits), optional parity bit, one
stop bit (high). A frame starts at a falling edge seen while waiting (a start bit that is high
at its centre was a glitch); every bit is judged by the first sample at or after its centre
(fractional samples per bit in 1/256 sample); after the stop bit's centre the decoder waits for
the next falling edge, so each frame re-syncs (a real UART's tolerance: a square at 5000 Hz read
as 9600 baud is still 0x55 without error, see tests). Errors: stop bit low = Framing (the byte
as sampled is kept), parity mismatch = Parity; Framing wins when both. A frame cut by the record
end is not listed. Once a frame finds the list full decoding stops (a frame start is
refused), so the caller may stop reading the record early (`EntryList::is_cut`).

RAM: `size_of::<Uart>()` = 32 B state on the target and the host (const assert in `uart.rs` and
test `ram_size`; the list is `decode::list::EntryList`), `Range` = 4 B.

### i2c

I2C decode of one record. Pure, `no_std`, no heap.

Lanes: lane A (CH1) = SCL and lane B (CH2) = SDA, swapped when the options' lane swap bit is set
(`DecodeOptions::lanes_swapped`, read in `new`).

Bus model (judged per sample pair on the two Schmitt levels, thresholds from the record's range
with hysteresis):
 - START = SDA falling while SCL is high (SCL high in the previous and the current sample), STOP
   = SDA rising while SCL is high; both are entries `Kind::Start` / `Kind::Stop` at that sample
   (a repeated START is a START while in a transfer);
 - a bit = SDA at the sample of SCL's rising edge; 8 bits MSB first, then the 9th = ACK (SDA low
   = ACK);
 - the first byte after a START is `Kind::Address` with value = the byte as sent (7-bit address
   << 1 | R/W: bit 0 = 1 reads), every later byte `Kind::Data`; a 10-bit address is shown as two
   bytes (the 11110xx R/W byte as the address, the second address byte as data);
 - a byte entry spans the sample of its first bit's SCL rising edge to the ACK bit's SCL rising
   edge;
 - NAK (9th bit high) flags the byte `Fault::Nak` (also a master's NAK that ends a read);
 - a byte is listed when SCL falls after the ACK bit, or when the read ends there; a byte the
   record's end cuts earlier is not listed;
 - a START / STOP before that lists the bits so far as an entry flagged `Fault::Misplaced`
   (value = those bits, last bit received = LSB; end = the condition's sample), then the START /
   STOP entry. A STOP and a repeated START both raise SCL first, so the last rising edge before
   a condition is the condition's own clock, not a data bit: it is no part of the value (after 8
   bits it is the rise that looked like the ACK bit's), and a condition after that one edge only
   is no fault;
 - clock edges before the first START of the window are ignored (a window starting inside a
   transfer), and a STOP outside a transfer is not listed.

Once the list is full decoding goes on without storing (the entries past the list are dropped;
`EntryList::is_cut`).

A record with too few samples per clock is refused at its end (`CfgError::TooFewSamplesPerBit`, no
list): at least 8 clock runs (the samples between two SCL changes), and at least half the runs of
the high or of the low level, are one sample long (`level::ClockRuns`), as with an even clock of
1.5 to 3 samples per period. Limit: an SCL near a whole multiple of the sample rate (within a
third of the sample rate) looks like a slow clock and is not refused.

RAM: `size_of::<I2c>()` (const assert in `i2c.rs`, test `ram_size`) fits `decode::job::DECODER_MAX`.

### can

CAN decode of a record, single-ended CAN_H: high = dominant (logical 0), low = recessive
(logical 1, idle). One lane (the `Input` channel). The bit rate is the 3-bit Baud field
read as `decode::menu::CAN_RATES` (10k .. 1M).

Frame start: a recessive-to-dominant edge after 9.5 recessive bit times (the run is counted from
the last dominant-to-recessive edge inside the window, or from the window's first sample: a
record starting inside a frame gives no SOF until a real idle). Timing: the SOF edge sets the
bit clock (sample point = half a bit later); every later recessive-to-dominant edge re-sets it
(the edge starts the bit whose sample point is pending) unless a bit is read at that very
sample, so a bit rate off by 1 % keeps in step (host tests). Bits are read at the first sample
at or after their centre. A level counts from its second sample on, so a glitch of one sample is
no edge and no bit.

Frame: SOF, ID 11, RTR / SRR, IDE, (extended: ID 18, RTR), FDF (r0 / r1 of classic frames),
(extended: r0), DLC 4, data 8 x min(DLC, 8) (none when RTR), CRC 15, CRC delimiter, ACK slot,
ACK delimiter. Stuffing (a bit of the opposite level after 5 equal) runs from SOF to the end of
the CRC sequence (including a stuff bit after the last CRC bit); six equal bits are a stuff
error. The CRC-15 (polynomial 0x4599) over SOF .. data is a running register: no frame buffer.
The frame ends after the ACK delimiter; the 9.5 recessive bits before the next SOF count from
the trailing edge of a dominant ACK slot, so the ACK delimiter (1), EOF (7) and two of the three
intermission bits satisfy them.

Entries (decode::list): `Id` (value = the 11 / 29-bit identifier, spans the ID bits), `Control`
(spans the DLC bits; value = DLC | RTR << 4 | IDE << 5), `Data` per byte, `Check` (the received
CRC, `Fault::Crc` when it differs from the computed one), `Ack` (value 1 = dominant slot; 0 +
`Fault::NoAck`). A failed frame is ONE `Error` entry on the offending bit (`Fault::Stuff`,
`Fault::Form` = CRC / ACK delimiter dominant, `Fault::Fd` = FDF recessive: an FD frame is not
decoded) and the decoder waits for the next idle. A frame cut by the record end lists only its
completed fields. Once the list is full, `feed_pops` ignores the rest.

RAM: `size_of::<Can>()` = 48 B (test `ram_size`); no heap, no `core::fmt`.

### dmx

DMX512 decode of a record: pure, `no_std`, no heap, fixed RAM. One lane (the `Input`
channel, the line as a single-ended level: idle high).

The line is 250 kbit/s, 8 data bits LSB first, 2 stop bits, read by the UART's byte sampler
(`decode::byte::ByteSampler`, shared: the second stop bit is idle high and costs nothing). Frame
= BREAK (line low; the standard asks for `BREAK_BITS` = 22 bit times = 88 us, a low run is taken
as a break from `BREAK_MIN_BITS` = 20 on), MAB (mark after break, high >= `MAB_BITS` = 2 bit
times = 8 us), the start code (one byte, 0x00 = dimmer data) and up to `MAX_SLOTS` (512) slot
bytes. The break is told by the line's own low run (a break is longer than any byte); the
sampler meanwhile reads its first 9.5 bit times as a byte 0x00 with the stop bit low, which is
dropped (as in decode::lin: a 0x00 slot with a framing error is not listed). A frame ends at the
next break or after slot `MAX_SLOTS`; a record needs >= 3 samples per bit = 750 kS/s (else
`CfgError`: no list).

Entries (start / end = first / last sample): `Break` (value 0; fault `Form` = the break is
shorter than 22 bit times or the MAB shorter than 2, by more than the one sample a run may lack:
the entry is listed when the MAB ends, i.e. at the start bit of the start code; a break the
record starts in is not called short), `Code` (the start code), `Data` (one per slot, slot 1
first); both have the fault `Framing` when the stop bit is low. Bytes before the first break are
ignored.

### lin

LIN decode of a record: pure, `no_std`, no heap, fixed RAM. One lane (the
`Input` channel).

Bytes: 8N1 at the Baud item (decode::menu), read by the UART's byte sampler
(`decode::byte::ByteSampler`, shared, not copied). The break is told by the line's own level
run: a low run of at least `BREAK_BITS` (11) bit times (a run counts one sample longer than it
was seen, its true length may be that much more), closed by the rising edge; the sampler
meanwhile reads its first 9.5 bit times as a byte 0x00 with the stop bit low, which is dropped
(a 0x00 byte with a framing error is never listed: it cannot be told from a break before the
line rises).

Frame = break, sync 0x55, protected identifier, up to 8 data bytes, checksum. The record has no
header giving the data length, so the checksum is the LAST byte of the frame: the end of a frame
is the 9th byte after the PID, the next break or an idle line (`IDLE_BITS` bit times after the
end of the last byte). The last byte is held back until the end is known; a record that ends
before that lists it as `Data`, without a checksum verdict (`finish`). A response may start any
time after the PID: until its first byte an idle line ends nothing. After a break an idle line
ends the wait for the sync byte. Bytes after the end are ignored up to the next break.

Entries (start / end = first / last sample): `Break`, `Sync` (value = the byte; fault `Sync` =
not 0x55, or no byte before the next break / idle: value 0, one sample), `Id` (value = the 6-bit
identifier; fault `PidParity`), `Data` (up to 8), `Check` (value = the received byte; fault
`Checksum` unless it equals the classic OR the enhanced checksum). A byte whose stop bit is low
gets `Framing` (the byte as sampled is kept). Bytes before the first break are ignored.

RAM: `Lin` fits the job's `DECODER_MAX` (const assert in `job.rs` on the `Decoder` enum).

### modbus

Modbus RTU decode of a record, a view on the UART: pure, `no_std`, no heap, fixed RAM. One
lane (the `Input` channel, the TTL line of the RS-485 transceiver: idle high).

The bytes are the UART's (`decode::byte::ByteSampler`, shared) at the Baud and Parity items, 8
data bits, 1 stop bit. A frame is the bytes between two silences of at least
max(`SILENCE_BITS_X2` / 2 bit times (38.5 = 3.5 characters of 11 bits), `SILENCE_MIN_US`) on the
line (the line standard fixes this time t3.5 at 1.75 ms above 19200 Bd). Silence is an idle
(high) line: a line held low starts it anew. A frame is the station address, the function code,
the data and a CRC16 (poly 0xA001, init 0xFFFF, low byte first). The frame has no length field
the decoder could use: the last two bytes are held back; when the silence ends the frame they
are its CRC, the one `Check` entry, and a byte that follows them makes the older one data. A
running CRC over the whole frame is 0 when the received CRC is right. The first frame of a
record is only taken after a silence of that length inside the record (a record that starts
inside a frame lists nothing of it); a record that ends inside a frame lists the held bytes by
their place in the frame, without a `Check` (`finish`).

Entries (start / end = first / last sample): `Device` (the station address), `Command` (the
function code; 0x80 or more = an exception response: shown as is), `Data` (each byte between
function and CRC), `Check` (value = the received CRC as the 16-bit word low byte first; fault
`Crc` = it differs from the computed one). A byte with the stop bit low or a wrong parity gets
`Framing` / `Parity`; on a CRC byte this fault is the one of `Check`, before `Crc`. A frame
shorter than 4 bytes has no CRC: its bytes list as `Device`, `Command`, `Data`.

### nec

NEC infrared remote decode of a record: pure, `no_std`, no heap, fixed RAM. One lane (the
`Input` channel: the demodulated output of an IR receiver module, idle high, the burst = low).

Timing (read from the level runs, nominal in us, accepted band in brackets): leader burst low
9000 [7000, 11000], then high 4500 [3500, 5500] = a frame, or high 2250 [1500, 3000] = a repeat
code; then 32 bits, each a low burst of 562 [300, 900] followed by a high of 562 [300 to under
1125] = 0 or 1687 [1125, 2500] = 1; the frame's 33rd burst (stop) is the end. Bits LSB first:
address, inverted address, command, inverted command (the 16-bit extended address replaces the
first two bytes when the second is not the inverse of the first). A repeat code is the leader,
the short high and a stop burst.

Entries (start / end = first / last sample): `Start` (the leader and its high), `Device` (value
= the address: 8 bits, or 16 bits (high byte = the second byte) for an extended address),
`Command` (value = the command byte; fault `Checksum` = the second command byte is not the
inverse), `Repeat` (the repeat code, leader through its stop burst). A run outside its band ends
the frame: an `Error` entry (fault `Framing`) from the leader to that run's last sample; a new
leader burst inside a frame does the same, up to the sample before it, and starts the next
frame. `Start` is listed at the first bit's burst, `Device` and `Command` when the last bit has
been read (at the stop burst's start); a record that ends between them lists only the `Start`.
The sample rate must be at least 20 kS/s (`MIN_RATE`, else `CfgError`: no list).

### onewire

1-Wire decode of a record (Dallas / Maxim, standard speed): pure, `no_std`, no heap, fixed
RAM. One lane (the `Input` channel, the open-drain bus as a level: idle high).

Timing (standard speed, read from the low pulses): a low pulse of >= `RESET_MIN_US` (400 us; the
bus standard asks for 480 us) is the master's reset; the device answers with the presence pulse,
a second low pulse, shorter than a reset, starting within `PRESENCE_WINDOW_US` (300 us) after
the reset ends. Every other low pulse of <= `SLOT_MAX_US` (200 us) starts a bit slot: low for
less than `ONE_MAX_US` (15 us) = bit 1, longer = bit 0 (the line level the master samples 15 us
after the falling edge: a write-1 or a read-1 slot, and a write-0 or a read-0 slot, look the
same on the wire). Bits come LSB first, eight make a byte. A low pulse between `SLOT_MAX_US` and
`RESET_MIN_US` is none of them and cuts the byte in progress.

Entries (start / end = first / last sample): `Reset` (value 1 = presence pulse seen, 0 = none:
fault `NoAck`; spans the reset pulse through the presence pulse), `Data` (a byte; fault
`Partial` = a reset or an odd pulse cut it: value = the bits so far, spans their slots). A low
pulse the record start cuts is no slot (with 400 us of it in the record it is a reset); it may
be a reset, so the presence pulse after it is none either; nor is a first pulse near the record
start with the recovery time of a presence pulse after it (a master that pauses 150 us after a
first 0 loses that bit). A live read that starts inside the record (`Key::starts_inside`) lists
nothing before its first reset (`OneWire::wait_reset`).

The first byte after a reset is a `RomCommand` entry when it is one (`rom_command`: 33h READ,
55h MATCH, CCh SKIP, F0h SEARCH, ECh ALARM), else `Data`. After READ and MATCH come the eight bytes
of a ROM code: seven `Data`, the last one `Check` (fault `Crc` when the CRC-8 over the eight is not
0). A reset ends the ROM code; after an odd pulse the bytes are `Data` up to the next reset. After
SEARCH and ALARM the bus carries 64 groups of three slots (a bit, its complement, the direction the
master takes), not bytes: they are listed as the 24 `Data` entries of eight slots they fill, so the
function command after them starts on an entry of its own. Function commands are not decoded: their
bytes and all after them are `Data`.
A record that ends inside a byte does not list it. The sample rate must be at least `MIN_RATE`
(else `CfgError`: no list).

### spi

SPI (clock / data, no chip select) decode of a record. Lane A = CLK (CH1), lane B = DATA
(CH2), swapped by the options' lane swap bit.

Rules:
- a word is 8 bits; each bit is the DATA level at the sample *before* the selected CLK edge
  (Rising / Falling, `DecodeOptions::spi_edge`), MSB or LSB first (`DecodeOptions::spi_order`);
- the clock period is measured from the CLK edges seen last: the median of the last 3 intervals
  between consecutive selected edges (with fewer than 3 intervals seen, the shortest of them;
  none = no period yet), so one glitch edge or one fast burst does not fix the period for the
  rest of the record, and a clock that really changes speed is followed after 2 intervals. A
  pause between two selected edges longer than 4 clock periods (the period before that interval)
  restarts the word: the bits shifted in before it become a `Fault::Partial` entry (value = the
  bits so far, right-aligned in either bit order), the edge after the pause is bit 0 of a new
  word;
- the first interval has no period to be judged by: when the second one shows it was a pause
  (longer than 4 of it: the samples start at a word's last bit), the word restarts at the edge
  after it in the same way;
- words follow each other with no pause needed (no CS): the 8th selected edge closes a word, the
  next edge opens one;
- a word still open at the record's end is not listed (no pause seen);
- a live read that starts inside the record (`Key::starts_inside`) lists nothing before its first
  pause (`Spi::wait_pause`); the samples before the first edge are a pause when they are longer
  than 4 of the first interval;
- a record with too few samples per clock is refused at its end by the rule of I2C (section "i2c":
  at least 8 clock runs, and at least half the runs of one CLK level, are one sample long), with
  the same limit: a CLK near a whole multiple of the sample rate looks like a slow clock and is
  not refused.

Entry: `Kind::Data`, start = the first selected edge's sample, end = the last (8th) one's; value
= the word.

### patterns

Bit patterns of the decode test stimulus: one constant table (`PATTERNS`) used by both the
generator and the host decoder tests, so a decoder is checked against exactly what the generator
plays. The generator's shape is `gen::Shape::Bits(p)`. The generator Types UART, LIN and CAN
play the patterns 0, 1 and 3, the SCPI words `:FUNCtion BITS2` and `:FUNCtion BITS4` the other
two; the console command `GEN BITS<p> ...` (feature `debug-cmds`) plays all five.

| p | Name | Content | Bits | Bit rate | `table_hz` |
|---|---|---|---|---|---|
| 0 | `uart_4b` | bytes 55 A7 3C E1 | 96 | 9600 | 100 Hz |
| 1 | `lin_good` | ID 0x2A, data 11 22 80 | 96 | 9600 | 100 Hz |
| 2 | `lin_bad_checksum` | as 1, bit 0 of the checksum inverted | 96 | 9600 | 100 Hz |
| 3 | `can_good` | ID 0x100, data A5 00 FF 3C | 125 | 125000 | 1000 Hz |
| 4 | `can_bad_crc` | as 3, bit 3 of the CRC inverted | 125 | 125000 | 1000 Hz |

Every pattern is a line-level bit sequence of exactly `nbits` bits (`Pattern`: protocol, bit
rate, bit count, levels). Its decoded meaning as plain fields (`Meaning`, `MEANINGS[p]`: name,
data, ID, CRC ...) is read by the host tests and the dump example only; no firmware code names
it, so the image holds none of it. The generator renders table word i (0..8192) = level of bit
floor(i * nbits / 8192), high = the table's maximum, low = its minimum. The pattern has its bit
rate when the table repeats at `table_hz` = bit rate / nbits: a Type sets this frequency when it
is selected and leaves it editable, the console command gives its own. The pattern repeats; the
idle padding at both ends makes the wrap-around idle.

Line levels (`Pattern::level`): UART / LIN idle = high, start bit low, data LSB first, stop bit
high. A LIN frame is a break of 13 low bits, a delimiter of 1 high bit, the sync byte 0x55, the
protected ID, the data and the checksum. CAN: the level is CAN_H, HIGH = DOMINANT (logical 0),
LOW = recessive (logical 1, idle). Its fields in logical bits: SOF 0, 11 ID bits, RTR 0, IDE 0,
r0 0, 4 DLC bits, the data, 15 CRC bits (polynomial 0x4599), each MSB first; then CRC delimiter
1, ACK slot 0 (acknowledged), ACK delimiter 1, EOF 7 x 1, intermission 3 x 1. A stuff bit
(opposite of 5 equal bits) is inserted from SOF to the end of the CRC.

LIN uses the ENHANCED checksum (LIN 2.x: PID + data with end-around carry, inverted). The
classic checksum of the chosen data differs (test `lin_classic_differs`), so a decoder that
knows only the classic one reports an error on pattern 1; `decode::lin` accepts either.

The patterns are built by const fns from the constants beside the table (`UART_BYTES`, `LIN_ID`,
`LIN_DATA`, `CAN_ID`, `CAN_DATA`, `CAN_BAD_CRC_BIT`). The host tests derive stuffing, CRC,
parity and checksum again with a separate implementation, and
`mcu/scope-core/examples/decode_patterns_dump.rs` prints the patterns and their meanings as JSON
for a check outside Rust.

### ws2812

WS2812 / SK6812 (RGB, RGBW) LED strip decode of a record: pure, `no_std`, no heap, fixed
RAM. One lane (the `Input` channel: the strip's data line, idle low): `new` once the input
lane's threshold is known, then `feed_pops`, and `finish` at the end of the read.

Timing (read from the level runs): a bit is a high pulse and the low after it, 1 or 0 by their
ratio (`is_one`) or 1 by a low too short for a 0 (`ZERO_LOW_NS`) after a high of `ONE_HIGH_NS`
or more; nominal WS2812 0.8 / 0.45 us and 0.4 / 0.85 us, SK6812 0.6 / 0.6 us and 0.3 / 0.9 us,
each +-0.15 us. Before a low over `PAUSE_NS` the high alone counts, 1 from `ONE_NS` on. A low of
`RESET_US` or more ends the frame (the strip latches). 24 bits per LED, MSB first, in the order
G, R, B; 32 with RGBW LEDs (`LedType`), W last.

Entries (start / end = first sample of the LED's first pulse / last sample of its last pulse):
`Led` (value = the LED's number in the frame, counted from 0, in bits 24..31, and its colour
0xRRGGBB below) or `LedRgbw` (value = the colour 0xRRGGBBWW), listed when the low after its last
pulse ends. An LED whose last low the read cuts short at `PAUSE_NS` or less is not listed, as that
low does not tell the bit. From LED 255 on bits 24..31 are 255 and the text is the colour without a
number. The bits of a last LED that are too few for one are one `Error`
entry (fault `Framing`), listed when the line rises after the reset low. A high pulse of
`RESET_US` or more (no strip sends it) ends the frame too, with the same entry when it comes
inside an LED, and the decoder waits for the next reset. A frame starts only after a reset low:
a record that starts inside a frame shows nothing of it.

Rates from 5 MS/s on (`MIN_RATE`, else `CfgError`: no list). At every one the nominal bits and
all of a WS2812 1 read right. Inside +-0.15 us the widths below can read wrong, by the phase of
the samples. The list is the table `RATE_LIMITS` of the test
`the_widths_that_read_wrong_are_the_table_of_rate_limits` (`ws2812.rs`), which tries every width in
steps of 10 ns at every phase:

| Rate | Bit | High, ns | Low, ns | Reads |
|---|---|---|---|---|
| 5 MS/s | 0 | 150 to 190 | 750 to 1050 | not at all: the pulse can lie between two samples, its LED is lost |
| 5 MS/s | 0 | 410 to 550 | 700 to 790 | 1 |
| 5 MS/s | 1 | 450 to 590 | 450 to 750 | 0 |
| 5 MS/s | 1 | 600 to 750 | 610 to 750 | 0 |
| 10 MS/s | 0 | 410 to 550 | 700 to 790 | 1 |
| 10 MS/s | 0 | 510 to 550 | 760 to 890 | 1 |
| 10 MS/s | 1 | 450 to 490 | 610 to 690 | 0 |
| 10 MS/s | 1 | 560 to 590 | 710 to 750 | 0 |
| 12.5 MS/s | 0 | 410 to 440 | 700 to 710 | 1 |
| 12.5 MS/s | 0 | 490 to 550 | 760 to 870 | 1 |
| 12.5 MS/s | 1 | 450 to 470 | 570 to 690 | 0 |
| 12.5 MS/s | 1 | 480 to 550 | 650 to 690 | 0 |
| 25 MS/s | 0 | 410 to 440 | 700 to 710 | 1 |
| 25 MS/s | 0 | 530 to 550 | 760 to 790 | 1 |
| 25 MS/s | 1 | 450 to 510 | 690 | 0 |
| 50 MS/s | 0 | 550 | 760 to 770 | 1 |
| 50 MS/s | 1 | 450 to 510 | 690 | 0 |
| 100 MS/s | none | | | |

A high of 450 to 550 ns with a low of 700 to 750 ns is allowed as a 0 and as a 1: it has no right
reading and is left out, also inside the ranges above. Up to 25 MS/s a bit of the other value gives
the same samples as each of these: no rule reads both.

Before a pause a high up to the first width never reads 1, from the second on never 0, and between
them by the phase: 400 / 600 ns at 5 MS/s, 500 / 600 at 10, 480 / 560 at 12.5, 520 / 560 at 25,
540 / 560 at 50, 540 / 550 at 100. So a 0 of over 400 ns can read 1 there at 5 MS/s, and a 1 of
under 600 ns can read 0 at 5 and 10 MS/s.

### job

Decode job (every protocol; one path for RUN and hold): the decoder fed from the take runs'
decode reads (take::Purpose::Decode, fpgamap::take_run `DecodeSink`). Pure state, host-tested in
`job.rs`. `want` gives the key while the decode is on (RUN too: a live key); a key change
restarts the job without thresholds, but a live key with only a new record keeps them until a
setting of a channel changes (V/div, position ..: `DecodeJob::drop_thresholds`). A read is
the shown window plus a pre-roll (`Key::preroll`, at most `LIVE_PREROLL` live); live, of a window
longer than a read, the part at the trigger (`Key::around`). It is popped in
take::TIMING_CHUNK_POPS steps; one pass decodes with the Range thresholds of the last whole read
that was not flat and collects this read's Range. Held: Range read, decode read, then nothing
until the key changes; live: at most one read per LIVE_PERIOD_MS. Entry indices count from the
window's first sample.
Lanes: UART, CAN, LIN, DMX, 1-Wire, NEC, Modbus, WS2812, DALI read the input channel (`feed`);
I2C and SPI read both as pairs (`feed_pairs`). RAM: one `EntryList` and one `Decoder` enum
within the 928 B bound (test `ram_size`); a held list key reads the whole record and pages
(`set_page`).

### list

The one result list of a decode, live or held: `Entry` = one decoded item of any protocol (UART
byte, I2C address / data, SPI word, CAN identifier / field, LIN break / PID / data / checksum),
12 B; `EntryList` = at most `MAX_ENTRIES` of them, owned by `decode::job::DecodeJob` (not by a
decoder: one list whichever protocol runs).

Sample indices count from the shown window's first sample: entries that start in the pre-roll
before it are not listed (`set_floor`). On an event list page they count from the first sample
fed. A decoder advances its index with a plain `+= 1`: a read is at most one record (far below
2^32 samples). RAM: `Entry` 12 B, `EntryList` 784 B (64 x 12 + the count, fill half, shown
count, the event list page with its entry and fault counters), test `ram_size`.

Halves: a live decode (RUN) fills one half of the same bytes (`LIVE_ENTRIES`) while the other
half keeps the last finished live list (`shown`), so the bus row never goes blank between two
live decodes; a held decode uses all `MAX_ENTRIES` (`clear`).

Event list pages (`clear_paged`): a held whole-record decode lists entry numbers
[page x MAX_ENTRIES, + MAX_ENTRIES) of the record and counts every entry (`seen`, the list
total) instead of stopping at a full list; the next page is the same decode again (no list of
the whole record in RAM).

