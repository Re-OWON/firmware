# Starting our code on the original firmware

How our installer gets the Re:OWON RAM loader running on a unit that still carries the original firmware, version
V8.8.2. The loader never touches flash by itself; it is a program that the host streams into RAM and starts, and from
there the host reads and writes the flash to install, update or remove our firmware. This page describes the launch
path, the numbers it uses and the small pieces of machine code that carry it. Found by studying the original firmware
and by running the sequence on a unit on V8.8.2.

The whole path is implemented for this one firmware version in `installer/common/stock_v8_8_2.js`. The version table
`installer/common/rl_stock.js` (`identifyStock`) picks that module by the scope's `*IDN?` answer, before a single byte
is sent; it is the only file that tests a version. The sequence is driven from the installer web page (Web Serial) and
from the command line with `node installer/cli/reowon.mjs start FILE` (which calls `rl_start_node.mjs`). The loader image
and its own protocol are described in `installer/ramloader/README.md`.

The addresses and the fixed packet bytes below are the ones that ship in `installer/common/stock_v8_8_2.js`; they belong
to the application of V8.8.2. V4.7.1 and V2.5.1 of the `_LS` models hold the same application, but the start was never tried
there, and the installer refuses them.

## The device on the original firmware

- USB id `5345:1234`. Linux binds its serial driver (`/dev/ttyUSB0`); WebUSB sees one interface, class `0x05`, bulk
  endpoints OUT `0x01` and IN `0x81`, 64 bytes, full speed.
- `*IDN?` answers `OWON,HDS307S,<serial>,V8.8.2`. The launch confirms this answer first and sends nothing else if it is
  missing or from another version.
- A transfer is one command: the original firmware reads each USB transfer as one packet, so every packet below is one
  `transferOut`/write, at most 64 bytes, with nothing joined into the same transfer.

The safety rules of [USB and SCPI](usb-scpi.md) still hold while a scope runs the original firmware: never a bare `#`
or a set-only `?`, both of which hang it until the cable is pulled.

## Outline of the launch

The original firmware has a text-download handler (`:DOWNload:TXT`) that copies incoming bytes into a RAM buffer. The
launch turns that handler into a raw copy of a large, chosen region of RAM, fills that region with an image built on the
host, and then jumps into it:

1. Confirm `*IDN?`.
2. Arm the download handler and place a first, small stub in a guaranteed window of RAM.
3. Start that stub; it switches the copy path to cover the whole working region of RAM (the "stream").
4. Stream the image: a trampoline in the window, the loader, the starter right behind it, and zeros over the variables
   of the original firmware that lie behind them.
5. Jump. The trampoline runs the starter, which copies the loader to its link address and enters it.

From there the scope runs our loader, which brings up its own USB serial port; the host then speaks the loader protocol
of `installer/ramloader/README.md`. Nothing hands control back to the original firmware: the loader offers RESET and OFF,
and the return to the original firmware is a flash operation the loader performs (its "Way back" streams), not a step of
this launch.

## The write sequence

`buildSequence` in `installer/common/stock_v8_8_2.js` produces this ordered list; `launch` sends it over a transport
(`send` one transfer, `receive` for the reply):

| step | packet | bytes | then |
|---|---|---|---|
| 1 | `*IDN?` | `2a49444e3f` | expect `OWON,…,V8.8.2`, wait 200 ms |
| 2 | ARM | `:DOWNload:TXT #49999` + `0x61` x 44 (64 B) | wait 500 ms |
| 3 | filler, 39 times | `0x5a` x 64 | back to back |
| 4 | window | the entry stub in a 64-byte window packet | wait 3 ms |
| 5 | command | `:DOWNload:TXT ON` (16 B) | — |
| 6 | start | the start packet (60 B) | wait 300 ms |
| 7 | stream | the image, split into 64-byte packets | back to back |
| 8 | start | the start packet again (60 B) | the jump |

The fixed ARM and start packets, as they ship:

    ARM   = 3a444f574e6c6f61643a545854202334393939396161…616161   (64 B, ":DOWNload:TXT #49999" + 0x61*44)
    START = 3a444f574e6c6f61643a5458546161…616161111111 11e424ef0ec19f010851515151525252521906010861233141   (60 B)

The last `start` (step 8) is the one that transfers control; its own transfer failing is normal, because the program it
starts takes the USB port away.

## The image that is streamed

The stream fills one contiguous RAM region and is cut into packets no longer than 64 bytes, with boundaries chosen so no
packet begins with a prefix the original firmware's command filter would divert (`DMM`, `CLCG`, `STARTCL`). The region
and what lies in it (`nowinStream`):

| address | constant | content |
|---|---|---|
| `0x20002BD2` | `NOWIN_BASE` | start of the stream |
| `0x200035D2` | `NOWIN_WIN` | the window image, holding the trampoline |
| `0x200053D2` | `RES` | the loader image, then the starter right behind it |
| `0x2000C1D2` | `PRES_LO` | zeros over a region the original firmware uses |
| `0x2000E848` | `PRES_HI` | end of that region, the last byte of the stream: the raw-mode flag, 0 |

Everything between these parts is filled with `0x5a`. Nothing of the original firmware is sent.

Derived sizes: the region of zeros is `PRES_HI − PRES_LO = 0x2676` (9846) bytes; the whole stream is
`PRES_HI − NOWIN_BASE + 1 = 0xBC77` (48247) bytes; the loader plus its starter must fit in
`PRES_LO − RES = 0x6E00` (28160) bytes, which the loader image header is checked against.

## The entry stub and the trampoline

Two short pieces of machine code carry the handover; the bytes below ship in `installer/common/stock_v8_8_2.js`.

The window packet (`windowPacket`) is 64 bytes: 20 bytes `0x5a`, `ffff`, the code padded with `0xff` to 36 bytes, the
address `0x200035D5` of that code (Thumb bit set), 2 bytes `0x5a`.

**Entry stub** (`PATCH2`, 32 B). It is placed in the guaranteed window by the window packet (step 4) and run by the
command and first start (steps 5 and 6). It reconfigures the download handler's copy path so the stream of step 7 is
copied across the whole working region of RAM instead of the single small window. Bytes:

    05490020 c8800138 088040f2 5067c2f2 0007024b 184700bf 4ae80020 41020308

**Trampoline** (20 B). It sits in the window image inside the stream. Its template is
`002002490860024b184700bf3c050020 d3530020`; the host overwrites the last word with the address of the starter,
`(RES + loader length) | 1` (Thumb bit set). The second start (step 8) jumps into the window; the trampoline branches to
the starter.

## The starter

The starter is Re:OWON code; its assembly is below and its assembled bytes are `STARTER_HEX` (108 B) in
`installer/common/stock_v8_8_2.js`. It runs after the trampoline, stops interrupts and every DMA channel so nothing can
write into the copy area, copies the loader image from the stream to its link address `0x20002000`, and enters it. The
image is not at a 4-byte boundary in the stream, so addresses are built with `movw`/`movt`; a PC-relative literal load
would read the wrong word.

Assemble it with the source address of the image in the stream as `SRC`:

    arm-none-eabi-as --defsym SRC=0x200053D2 -o starter.o starter.S
    arm-none-eabi-objcopy -O binary starter.o starter.bin

```
    .syntax unified
    .thumb
    .cpu cortex-m4
    .macro  set reg, value
    movw    \reg, #:lower16:\value
    movt    \reg, #:upper16:\value
    .endm
    .global _start
_start:
    cpsid   i
    set     r0, 0x40021014              @ RCU AHBEN: DMA0EN | DMA1EN (clocks before the channel registers)
    ldr     r1, [r0]
    orr     r1, r1, #3
    str     r1, [r0]
    movs    r1, #0
    set     r0, 0x40020008              @ DMA0 CH0CTL, 7 channels, 0x14 apart
    movs    r2, #7
2:  str     r1, [r0]
    adds    r0, r0, #0x14
    subs    r2, r2, #1
    bne     2b
    set     r0, 0x40020408              @ DMA1 CH0CTL, 5 channels
    movs    r2, #5
3:  str     r1, [r0]
    adds    r0, r0, #0x14
    subs    r2, r2, #1
    bne     3b
    set     r0, SRC                     @ image source in the stream
    set     r1, 0x20002000              @ its link address, below the source: a low-to-high copy is safe
    ldr     r2, [r0, #16]               @ header: image length
    add.w   r2, r2, #3
    bic.w   r2, r2, #3
4:  ldrb    r3, [r0], #1
    strb    r3, [r1], #1
    subs    r2, r2, #1
    bne     4b
    set     r0, 0x20002000
    ldr     r1, [r0, #12]               @ header: entry offset with the Thumb bit
    add     r0, r1
    bx      r0
```

The same 108 bytes come out of `objcopy`, so the block above and `STARTER_HEX` are the same code.
