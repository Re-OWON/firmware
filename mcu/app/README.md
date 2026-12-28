# app

Application layer. Tests: host tests.

## Modules

One line per module of `src/lib.rs`, in its order.

- `acquisition`: the acquisition port the fw implements and the start paths keys, SCPI and console share
- `autoset`: the AUTO key autoset run (pass timing, `autoset_step`)
- `bode`: the frequency-response sweep
- `command`: the one `Command` -> `App::apply(cmd, &mut impl Bus, ports)` path keys and SCPI share, with the `Acquisition` / `FftView` ports; the console goes beside it (`gen_console`, `Start::*`, `console_fft_view`, `list_jump`)
- `controls`: key policy (menu choices / arrows / chords -> Setup)
- `crash_record`: fault record words and their decode
- `diag`: step and stage times of `LOOP?`, stack paint
- `frame_hold`: the `FRAME?` hold while a Math lane-2 upload is owed
- `key_route`: one menu key from the press to the menu step (`App::key`, `App::key_after_menu`)
- `keyrep`: held-key repeat
- `keyscan`: keypad debounce by time span
- `loophold`: take-run-loop hold on the DMM and GEN screens (`RunGaps` is in `take_loop`)
- `low_battery`: low-battery power-off decision
- `ram_loader`: the take of a RAM loader image over the console
- `readout_view`: measure readout decisions of the measure tick
- `run_light`: what the light of the Run/Stop key says per screen (live or held)
- `save_guard`: save refusal (flash floor, host write, unsafe drive)
- `scangate`: entry gate of the capture-phase scan paths
- `scpi_link`: the SCPI snapshot link
- `scpi_tree`: the SCPI command tree
- `selfcal`: the Self-cal run
- `sleeptest`: the sleep-current test of the console `SLEEPTEST` (debug set only)
- `take_loop`: the `SHADOW LOOP` runner and its pass decisions (the console argument types `TakeLoop` / `FftRequest` are in scope-core `take_loop_args`)
- `timers`: backlight time, auto dim, auto power-off, uptime

## Key use

The HDS300 has no knobs. In `controls`:

- Channel selected (its menu open, or the last channel menu opened while another or no menu is open): Up / Down = vertical position, Left / Right = V/div.
- HOR menu open: Up / Down = timebase, Left / Right = horizontal (trigger) position (`STEP_PX` columns of the current timebase per press; kept in time across timebase changes, re-clamped to the record after every change by `window::Window::h_range_ps`; Hor Center = 0).
- Trigger menu open: Up / Down = trigger level, Left / Right = horizontal position as in the HOR focus, Up+Down = Trigger Center.
- Held Up / Down (channel position, trigger level) accelerate with `step_mult(repeat)` (x1 / x5 / x25).
- Up and Right = the larger value (higher position / level, larger V/div, slower timebase, larger `:HORizontal:OFFSet?`); a press moves 5 px (0.2 div).

## Key events

`keyrep` turns the one held keypad pattern into presses:

| pattern change | result |
| --- | --- |
| idle -> key | press (repeat 0) |
| single key -> chord | press of the chord (Up+Down = `Key::UpDown`, Left+Right = `Key::LeftRight`; manual p12 / p13) |
| arrow held | repeats after `REPEAT_DELAY_MS`, then every `REPEAT_PERIOD_MS` (repeat = 1, 2, ..) |
| anything else (chord -> single, key -> other key, unknown pattern) | nothing until idle, so releasing a chord one key at a time does not press the remaining key |

Only the four arrows repeat, never the F-keys (their 400 ms confirm) or the other one-shot keys.

## Low battery

Chain: battery monitor -> settings save -> power hold (PA1) off. Cutoff 3.2 V, on battery and on external power. The decision uses the mean of the last `WINDOW` valid readings (none before the window is full), so one load dip does not switch the unit off; a missing ADC reading is skipped and never switches off. The reading is ~3 % high, so the mean is divided by `READING_HIGH_PERMILLE`. The verdict latches. The divider ratio and the 3 % are a hypothesis until a unit reading against a meter proves them (tagged at the constant).

## Timers

- Backlight time (30 / 60 / 120 s / Unlimited): dark that long after the last key press or change of this setting by SCPI, which also relights. A key press while dark only relights; it and its auto-repeats do not act.
- Auto dim (Off / 15 / 30 / 60 s, default Off): on battery only; any key restores the duty and acts. A dark backlight wins over the dim.
- Lit duty: 100 to 1000 per mille in ten even steps of Brightness. On a display with kind letter 'U' the duty is
  `step * (step / 10) + 190` (step = 10 to 100 %), at most 1000, so never below 200 (`Timers::with_curve`).
- Shutdown time (10 / 30 / 60 min / Unlimited, default Unlimited): power-off that long after the last activity: a key press or remote use (SCPI / console, mass-storage transfer, Self-cal).

## SCPI reply spelling

One rule: a query of a node of our own answers the short form (the generator modulation mode -> `SWE`, `AM`; the sweep spacing
-> `LIN`; the DMM function -> `RES`; `short_form` in `scpi_tree/gen.rs`). A query of a node that the original firmware has
answers the long keyword it answers, because a host program written for that instrument compares
the reply text. These words stay long: `:ACQuire:MODe?` / `:ACQuire:TYPE?` (`SAMPle`, `PEAK`, `HRES`), `:FUNCtion?` (`SINe`,
`SQUare`, ..), `:TRIGger:STATus?` (`READy`, ..) and `:TRIGger:SWEep?` (`AUTo`, `NORMal`, `SINGle`). Keywords are written in
the IEEE 488.2 form (upper-case part = short form) for both spellings in the set; the input accepts either. No reply text or
node spelling changes with this rule; a new node follows it.
