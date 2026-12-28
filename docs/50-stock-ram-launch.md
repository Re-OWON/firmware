# Stock RAM launch (V8.8.2) — provided by the owner, 2026-12-26

Provenance: the owner of the unit pasted this verbatim on 2026-12-26 (~22:50), as information for the RAM loader and
WebUSB page developers. It was tried on the owner's own unit on stock firmware V8.8.2. This is the
stock-firmware launch path for the RAM loader (how host-chosen bytes reach RAM and get executed on stock), and the
project IMPLEMENTS it in one place: `toolchain/ramlaunch/stock_stream.js`, used by the Web Serial page `reowon_launcher.html` and
by the Node.js driver `launch.mjs` beside it, the only way to load our RAM loader on stock (user, 12-27; the earlier host senders are removed). Both take the loader image as built; the start code behind it is part of the library (source: `starter.S`). The tool paths below (`~/.cache/ri_probe/`) are the owner's reference scripts, not in this repo.

The unit is available for testing (user 12-26 lifted NO-CONNECT). Safety rules still hold: never bare `#`/set-only `?`
to stock, chip reset under stock = scope OFF, and the flash/battery/power-off/write-cycle/SWD-write rules.

---

# How to run your own code in RAM on a stock OWON HDS307S (firmware V8.8.2)

A how-to for the RAM loader and WebUSB developers. Owner's own unit, open-firmware project.
Status 2026-12-26: tried on a real unit, two runs back to back. Each run starts a small program in
RAM, and the scope answers `*IDN?` again afterwards. Works only on stock V8.8.2; the addresses belong to that firmware.

## 1. What you need

- A scope on stock firmware V8.8.2, connected by USB (`/dev/ttyUSB0` on Linux).
- Python 3 with pyserial.
- The sender: `~/.cache/ri_probe/tools/send_sequence.py`.
- For your own code: an ARM assembler (`arm-none-eabi-as`).

## 2. Run it

    S=~/.cache/ri_probe/tools/send_sequence.py

    python3 $S                                   # dry run: checks all packets, sends nothing
    python3 $S --mode clean --send               # run the built-in 32-byte stub, the scope keeps running
    python3 $S --stub mycode.bin --send          # run your own stub (1..36 bytes) at 0x200035D4
    python3 $S --mode loop --send                # test stub that loops forever: power-cycle the scope afterwards
    python3 $S --port /dev/ttyUSB0 ...           # default port

One run takes about 1.7 s. The sender prints every packet it sends and the `*IDN?` reply after the run.

## 3. What the sender does, step by step

| Step | Send | Bytes | Then |
|---|---|---|---|
| 1 | `*IDN?` | `2a49444e3f` | wait for `OWON,HDS307S,<serial>,V8.8.2` |
| 2 | start-of-transfer packet | `3a444f574e6c6f61643a54585420233439393939` + `61` x 44 (64 bytes) | wait 0.5 s |
| 3 | filler, 39 times | `5a` x 64 | no pause, one after the other |
| 4 | code packet | `5a` x 20, `ffff`, your 36 bytes, `d5350020`, `5a5a` (64 bytes) | wait 3 ms |
| 5 | start packet | see below (60 bytes) | no pause |
| 6 | `*IDN?` | `2a49444e3f` | reply expected within 1.5 s |

Start packet (fixed, use it as is):

    3a444f574e6c6f61643a5458546161616161616161616161616161616161616111111111e424ef0ec19f010851515151525252521906010861233141

Packet rules: one USB write per packet, at most 64 bytes each, nothing in between. Steps 3 and 4 go out back to back.
The waits after steps 2 and 4 are required; for step 4, 2 to 20 ms is the allowed range.

What each step does on the scope:

- Step 2 switches the stock firmware's receive path into a raw mode: from now on it copies every packet to a RAM buffer.
- Steps 3 and 4 place your code at 0x200035D4, in the part of that buffer that stays intact.
- Step 5 makes the stock firmware jump to your code.
- Your code runs, and with the return sequence from section 4 the scope continues normally.

## 4. Write a stub

- It is loaded at 0x200035D4: Thumb, privileged, running inside the stock USB interrupt, at most 36 bytes.
- Leave the last four bytes of the code packet (`d5350020`) as they are.
- On entry: r0 = 0x200035D5, lr = 0x08019FC9 (not a return address), sp = the stock stack (about 0x2000FD38).
  r2, r3, r7..r12 and the flags are unknown; set them before use.
- Assemble with `.cpu cortex-m4`, `.thumb`, `.syntax unified`.

To hand control back and keep the scope running, end the stub like this (the built-in stub, 32 bytes):

      ldr   r0, =0x20000650        @ USB handle
      mov   r7, r0
      movs  r0, #0
      sub.w r1, r7, #0x114
      str   r0, [r1]              @ 0x2000053C = 0
      ldr   r1, =0x2000E848
      strb  r0, [r1]              @ 0x2000E848 = 0
      ldr   r3, =0x08030241
      bx    r3                    @ the stock code re-arms USB and returns from the interrupt

Two writes in this ending are required in every stub that returns:

- `0x2000053C = 0`. Without it the stock firmware rewrites its calibration page about 3 s after the run.
- `0x2000E848 = 0`. Without it the scope keeps copying packets raw and ignores commands until it is power-cycled.

A stub without the ending keeps the scope hanging until a power cycle. No stub writes flash by itself.

Test a stub before the first run: `python3 ~/.cache/ri_probe/asm/unit_clean2.py` (put your file name in the script).

## 5. Check a run

Without hardware: `python3 $S` after the run shows the `*IDN?` reply. Reply there: the run was good.

With an ST-Link (optional): after a returning run, `CFSR` (0xE000ED28) = 0, `HFSR` (0xE000ED2C) = 0,
`0x20000538..0x2000053F` = 0, `[0x2000E848]` = 0, PC somewhere in stock code (0x0800xxxx). Scripts are in
`~/.cache/ri_probe/hw/`: `postc2.tcl` reads these values, `fix.tcl` restores command parsing on a scope that was left
in raw mode. End every ST-Link script with `resume`.

    openocd -f interface/stlink.cfg -c 'transport select swd' -c 'set WORKAREASIZE 0x4000' -c 'set CPUTAPID 0x2ba01477' \
      -f target/stm32f1x.cfg -c 'reset_config none' -c 'adapter speed 1800' -c 'gdb port disabled' \
      -c 'tcl port disabled' -c 'telnet port disabled' -f <script.tcl>

If there is no reply or `CFSR` is not 0: the stub did not run or did not return. Power-cycle the scope and try again.

## 6. From a browser (WebUSB)

- Device: VID:PID `5345:1234`, one interface, class `0x05`, bulk endpoints OUT `0x01` and IN `0x81`, 64 bytes, full speed.
- Each row of the table in section 3 is one `transferOut(1, bytes)`. The `*IDN?` reply arrives with `transferIn(1)`.
- Read the IN endpoint after the `*IDN?` steps so it stays free.
- Access per operating system (from the earlier research report, not tried in a browser): macOS and Android can claim the
  interface with WebUSB; Linux has the kernel serial driver bound to it (Web Serial, `/dev/ttyUSB0`); Windows needs a
  one-time WinUSB driver bind.

## 7. What is not there yet

- More than 36 bytes per run, and streaming a larger loader into the scope, are not implemented.
- Facts for that step: after a returning run the scope is in its normal state, so the next run can follow at once.
  RAM 0x200053D2..0x2000C76B (28 KB) is unused by the stock firmware after boot. The stock raw-copy destination pointer is
  `0x2000E84C`, its counter `0x2000E850`, its declared length `0x2000E84A`. While `[0x2000E848]` is 1, every packet is
  copied raw to pointer + counter and no command is parsed.
