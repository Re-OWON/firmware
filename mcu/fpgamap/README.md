# fpgamap

The FPGA side of the app: the sequences over `regs::Bus`. Tests: `src/tests.rs`, per module and `tests/`; test data: `mcu/README.md`.

## Modules

- sequences over `Bus`: acquisition start / stop / phase scan, front-end writes, take reads
- `take_run`: the take-run step machine, generic over `Bus + Burst`
- `FrameUpload`: spans upload
- generator bus sequences: table upload `Upload`, `apply` / `retune` / `stop`, the modulation writes `mod_hw` / `mod_trigger`. The generator model `gen` (with the pure modulation steps `mod_step` / `burst_regs` and `TablePreview`) and `gen_settings::GenSettings` are in `scope-core`, re-exported
- slot switch, image check
- `glass`: the register side of the overlay frame = palette, band upload, backlight, progress word, pixel read-back, screenshot `shot` / `shot_stream`, `compose`, `trace_compare`, `frame_dump`, the `BandFrame` trait that `ui::Frame` implements
- the `WriteRegs` / `WriteFe` / `HeldRecord` traits write the `scope-core` values to the bus
- re-exports `regs` and the Bus-free `scope-core` modules
