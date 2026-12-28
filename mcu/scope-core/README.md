# scope-core

Model and pure analysis of the app. No bus access and no row address: register values and the generated field packers
(`regs::gen_mode` / `fe_ch` / `ser_cfg`) only, held by mcu_arch check 3 (no path to `fpgamap`, so `Bus` is not in reach).
Tests: per module, `cargo test -p scope-core`; test data: `mcu/README.md`.

## Modules

- acquisition / front-end / trigger / window settings, the held-record take plan and its readers
- measurements, channel math (`chan_math`), hold modes (`hold`)
- MCU FFT, UART decode, autoset, self-calibration, reference-waveform format, span types
- the generator model: `gen`, `gen_field`, `gen_settings`, `wave_math` (shapes, calibration record, register values, modulation steps, file preview)
- the key focus model
- the one `crc32`
