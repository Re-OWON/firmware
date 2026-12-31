# Checks of the compositor

`fpga/scope/verify/compose/verify.sh` runs the testbench `tb_compose.v` on the emitted block, then on
one copy per row of `damages.tsv` (each must fail), then a quick synthesis. The block is described
in `docs/developer/39-compose.md`. The testbench holds its own model of the picture and compares each pixel
of a frame with it, so a `BAD lcd` line means that the wrong layer, color or position was drawn.

The rows of the span upload (`span_ptr` 0x68, `span_data` 0x69, `cmd_span_swap` 0x6A):

- (a) One pointer write and 900 data words fill the three lanes; the pointer goes from column 299 to
  column 0 of the next lane. The spans are shown from the next frame start.
- (b) `span_pending` is 1 from the strobe until the swap. `span_swap` is 1 for one clock per swap, at a
  frame start.
- (c) A second strobe while a swap is pending changes nothing: one swap, the same picture.
- (d) The next pass goes to the other buffer: the shown picture stays until its swap.
- (e) A pointer write to the middle of a lane (lane 1 column 150) places the next word there, and
  the pointer goes on to lane 2 and from lane 2 to lane 0.
- (f) `stream_overrun` is 1 for one clock after a pointer write beyond the memory (`overlay_ptr`
  19200, `span_ptr` column 300 of a live or a reference lane, lane 7, or a bit above the pointer
  register), and stays 0 for the last legal value and for a full overlay upload.
- (g) A start of the settings hand-over in the clock in which the word is sent, and one more while
  the next pass waits for its acknowledge, each give one more pass.

Further checks:

- Picture timing: 375 clocks per line, 264 lines per frame; the picture starts 49 clocks after the
  rising hsync edge and 16 lines + 50 clocks after the rising vsync edge.
- A setting written in the middle of a frame shows from the next frame on.
- `shot_valid` is 0 before the first capture, after the last word of a read-back, after a strobe
  with a start beyond the last pixel, and in every clock in which `shot_ready` is 0.
- A second screenshot strobe while a request is open changes nothing. A start beyond the last pixel
  (76799) is ignored: `shot_ready` stays 1, `shot_valid` is 0, and the next strobe works.
- The XY plane that is not shown can be written while the other one is shown.
- In the XY figure CH2 = 0 at position pos is on screen row 119 - pos, the row of the CH2 marker and
  of the time view: a plane with these lines for pos = 50, 0 and -100 shows them on rows 69, 119 and
  219, the last row of the plot, and on no other row.
