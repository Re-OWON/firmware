/* GD32F303 (512 KB flash / 64 KB SRAM) behind the own bootloader mcu/boot (docs/17 flash layout):
   0x08000000 up to the FLASH origin below: bootloader (never written by us)
   FLASH below = app region: the bootloader erases only pages of this range and writes the app at its origin; this FLASH line is the ONLY place the
   app base is set (flashmap.py and boot/build.rs read it; handover.rs takes the linker symbol __vector_table; flashmap_test.py fails on any other spelling)
   FLASH ends 16 B below the status page: 0x0807CFF0-0x0807CFFF = the own bootloader's app record (magic, length, CRC-32; status_page.rs app_record), never linked over
   0x0807D000-0x0807D7FF status page (app record + bootloader parameter block): the app writes only word 2 (updata_flag,
   rescue ARM) by a full-page RMW in status_page.rs (the only FMC writer; the SWD flash script guards the same words)
   0x0807D800-0x0807FFFF identity + calibration master: READ-ONLY for the app, never erased

   Placement by module pattern (architecture rule 9, see README; gate check 6): no `link_section` attribute in a module the
   patterns below cover. Input sections go to the first matching statement of this script (ld INSERT semantics), so the
   order is: (1) .preserved (RAM above the statics, survives a reset); (2) .text_fmt_slow = the COLD list, placed after
   .text (above 0x08040000): core::fmt, the cold ui / fpgamap / app modules (scpi_tree, gen_screen, dmm_screen,
   fpgamap gen + scope_core::gen / csv, ui::screen::draw_gen, the body of pass::files::pass_files), the console command handlers (console_cmd), console reply, the console grammar's literals (named `lit!` statics of console::parse / console::args), app::scpi_link + fw pass::scpi_link, cold app::controls
   functions, the SCPI run and the console FFT borrow; (3) .rodata_fast = the HOT zone right after the vector table:
   read-only tables, then the hot crates (fpgamap, scope-core, regs, app::controls, builtins, core, libm, embedded_graphics, ui), the per-pass
   loops (TakeRunner::poll, Sweep::step, usb_device, main, draw_screen) and the app pass functions (`pass_*`), the USBD
   interrupt entry. The hot zone must end below 0x08040000 with >= 4096 B margin (was 8192) (GD32F303 zero-wait flash is its first
   256 KB); toolchain/flash/stack_frames.sh checks the margin, the hot symbols and that the checked part of the cold list lies
   above it. New cold code: add its module pattern to the cold block, not a hot-zone entry. No `.text.slow.<name>` link_section
   attribute: no statement here names `.text.slow*` (such an attribute only dodged the hot globs; the last four went in
   a code audit, their fns are named in the cold block instead). Cold-only literals and outlined code are placed by
   `link_cold.py` (cold_auto.x); hand patterns only for code. */
MEMORY
{
  FLASH : ORIGIN = 0x08006000, LENGTH = 0x76FF0
  /* RAM 0x20000000-0x2000FEFF = stack (bottom, MPU guard at the RAM base) + statics (top); the .stack block below. */
  RAM   : ORIGIN = 0x20000000, LENGTH = 0xFF00
  /* Survives a system reset: the own bootloader's RAM ends at 0x2000FEFF (mcu/boot/link.x, layout.rs PRESERVED). 0x2000FFE8-0x2000FFEF = restart count shared with the bootloader (settings crash_count). 0x2000FFF0-0x2000FFFF = SWD reset trampoline of the SWD flash script, kept free. */
  PRESERVED : ORIGIN = 0x2000FF00, LENGTH = 0xE8
}

/* Stack BELOW the statics (flip-link layout): RAM = [guard | stack | .data .bss .uninit], the
   statics end at the top of RAM (0x2000FF00 minus < __stack_align bytes). The stack grows down from _stack_start (=
   start of the statics) towards _stack_end = the RAM base; mcu/fw/src/stack_guard.rs puts the MPU no-access guard
   (_stack_guard_size, power of two >= 32) at the RAM base, so its base is aligned to any size by construction and no RAM
   is lost to rounding. An overflow faults on the guard; an access below it leaves RAM (0x1FFFxxxx), never the statics.
   The stack size follows the statics: every statics byte cut is a stack byte (toolchain/flash/stack_frames.sh checks the
   total); statics larger than RAM = link error (location counter moved backward). __stack_align = the largest static
   alignment, so the statics keep the same internal layout as at a RAM-base start. Both _stack_* symbols override the
   PROVIDE defaults of cortex-m-rt link.x (vector table SP, paint-stack range _stack_end.._stack_start). */
_stack_guard_size = 1024;
SECTIONS
{
  .stack (NOLOAD) :
  {
    _stack_end = .;
    /* += from the RAM base (asserted below): the same in lld (absolute .) and GNU ld (section-relative .) */
    . += ALIGN(ORIGIN(RAM) + LENGTH(RAM) - (__euninit - __sdata) - (__stack_align - 1), __stack_align) - ORIGIN(RAM);
    _stack_start = .;
  } > RAM
} INSERT BEFORE .data;
__stack_align = MAX(8, MAX(ALIGNOF(.data), MAX(ALIGNOF(.bss), ALIGNOF(.uninit))));
ASSERT(_stack_end == ORIGIN(RAM), "stack below the statics: the stack (and its guard) must start at the RAM base");
ASSERT(_stack_guard_size >= 32 && (_stack_guard_size & (_stack_guard_size - 1)) == 0,
       "stack below the statics: the MPU guard size must be a power of two >= 32");
ASSERT(_stack_start >= _stack_end + _stack_guard_size, "stack below the statics: no stack above the guard");

SECTIONS
{
  .preserved (NOLOAD) : ALIGN(4)
  {
    KEEP(*(.preserved .preserved.*));
  } > PRESERVED
} INSERT BEFORE .uninit; /* not AFTER: _stack_end = "." after .uninit must stay in RAM */
/* core::fmt (number/str formatting of console + SCPI replies, panic messages) and the cold ui/fpgamap modules are
   reply-path/menu code, not per-pass work:
   kept out of the hot zone below although .rodata_fast matches core. This block must stay textually BEFORE
   .rodata_fast: input sections go to the first matching statement of this -T script (ld INSERT semantics), and
   INSERT AFTER .text puts the output section in the slow region after the rest of .text. */
SECTIONS
{
  .text_fmt_slow : ALIGN(4)
  {
    /* Cold link list: anonymous literals / switch tables / outlined code, generated per link by toolchain/flash/link_cold.py. Rule: moves unless a referrer lies in the hot zone, the vector table or .data; unlisted .text does not keep it hot */
    INCLUDE cold_auto.x
    *(.text.*4core3fmt*);
    /* cold ui/fpgamap/app modules (SCPI tree, GEN and DMM screens, GEN arb, CSV export), see stack_frames.sh cold list; of
       scope_core::gen_mod only the free fns (length digits + lower-case name) and POW2_Q16, not the GenMod / ModMode methods */
    *(.text.*_3app9scpi_tree* .text.*2ui10gen_screen* .text.*2ui10dmm_screen* .text.*3dmm4text* .text.*7fpgamap3gen* .text.*10scope_core3gen* .text.*5files8csv_text* .text.*10scope_core4text7rounded* .text.*10scope_core7gen_mod[1-9][a-z]* .text.*10scope_core7gen_mod[1-9][0-9][a-z]*);
    *(.rodata.*_3app9scpi_tree* .rodata.*2ui10gen_screen* .rodata.*2ui10dmm_screen* .rodata.*10scope_core3gen* .rodata.*5files8csv_text* .rodata.*10scope_core7gen_mod[1-9][a-z]* .rodata.*10scope_core7gen_mod[1-9][0-9][a-z]* .rodata.*10scope_core7gen_mod8POW2_Q16*);
    /* ui::screen::draw_gen (the GEN page view, a mode change away from the scope screen) and the cold
       body of pass::files::pass_files (`files_body` + its helpers: runs only when file work waits, the hot stub
       `pass_files` returns early otherwise) */
    *(.text.*2ui6screen8draw_gen*);
    /* fast-flash margin: ui::screen::draw_dmm (the DMM page view, mode change away
       from the scope screen, same rule as draw_gen; hot_calls.py ALLOW names it) */
    *(.text.*2ui6screen8draw_dmm*);
    /* Fast-flash margin: the FFT peak table (scope_core::fft_peaks::build, ui::screen::fft_table: run only with the
       Peaks item On, once per FFT screen update) and the DMM Min / Max / Average statistics (dmm::stats: DMM mode only) */
    *(.text.*10scope_core9fft_peaks* .text.*2ui6screen9fft_table* .text.*3dmm5stats*);
    /* the label side of the peak table, each runs only with the Peaks item On (the hot passes call `fft_label_table` /
       `draw_table` only when `fft_table` built a table): ui::screen::fft_label_table and fft_label::draw_table (FftLabel::set_table
       and the table row / THD text writers inline into these two; their `FftLabel::line1` title call stays the hot symbol) */
    *(.text.*2ui6screen15fft_label_table* .text.*2ui9fft_label10draw_table*);
    /* The fresh-look DMM value face (FACE_XL, ~2.2 KB): its only user is the DMM page (ui::dmm_screen, cold above),
       drawn on a mode change away from the scope screen, never per scope pass */
    *(.rodata.*2ui11face_tables12FACE_XL_BITS* .rodata.*2ui11face_tables14FACE_XL_GLYPHS*);
    /* GEN arb sample math: scope_core::wave_math (sin / cos / Bessel J1, Y1) and the libm expf / logf (+ scalbnf, their
       only user; no powf anywhere: its sqrtf would pull the software sqrt) are called only from scope_core::gen Sampler::at (the arb table build of a GEN arb change, cold module above) */
    *(.text.*10scope_core9wave_math* .text.*4libm4math4expf* .text.*4libm4math4logf*);
    /* Gain / Phase / Delay, Bode: the bin math (scope_core::tone gain_mdb / phase_mdeg / delay_ps / pair; the per-pop Acc
       stays hot), measure::pair_value (once per readout refresh), bode::freq_uhz (once per sweep point), take_run::pops::tone_cfg
       (once per lane and take: tone::Cfg::of), the libm atanf they pull, and App::bode_tick_cold (the body behind
       App::bode_tick's hot idle check) */
    *(.text.*10scope_core4tone10phase_mdeg* .text.*10scope_core4tone4pair*
      .text.*10scope_core7measure10pair_value* .text.*10scope_core4bode8freq_uhz* .text.*7fpgamap8take_run4pops8tone_cfg*
      .text.*4toneNt*3Acc6finish* .text.*2ui4menu5state*10field_step* .text.*4libm4math5atanf* .text.*3app4bode*14bode_tick_cold*);
    /* UserSettings: the menu choices (choices), the lane 1 rule, *RST and the Setup follow-up. The callers (App::new at
       boot, controls::menu_choices, a key's menu step, a SCPI message) are all cold, so the outlined bodies stay out of the hot zone */
    *(.text.*10scope_core4user*12UserSettings7choices* .text.*10scope_core4user*12UserSettings10take_lane1*
      .text.*10scope_core4user*12UserSettings5reset* .text.*10scope_core4user*12UserSettings12follow_setup*
      .text.*10scope_core4user*12UserSettings14serial_allowed* .text.*_3app8controls*choices_under*);
    /* scope_core::gen_settings accessors of the GEN page / SCPI / key path (callers: draw_gen, AppPorts GEN setters, scpi_tree gen,
       all in the cold zone; set_burst_period_us: key / SCPI / console / GenSettings::set); `shape` and the GenMod PartialEq stay hot (Drawn::update / pass_draw call them per pass) */
    *(.text.*10scope_core12gen_settings*11GenSettings3get* .text.*10scope_core12gen_settings*11GenSettings14reclamp_levels*
      .text.*10scope_core12gen_settings*11GenSettings8ampl_max* .text.*10scope_core7gen_mod*6GenMod9set_count*
      .text.*10scope_core7gen_mod*6GenMod19set_burst_period_us*
      .text.*10scope_core12gen_settings*11GenSettings3gen* .text.*10scope_core12gen_settings9load_gate* .text.*10scope_core12gen_settings9type_name*);
    *(.rodata.*10scope_core12gen_settings9type_name*);
    /* files::FileSave::poll (one dyn-Source instance since M2): called only from files_body (cold) */
    *(.text.*5files*8FileSave4poll*);
    /* the PC-write guard of SYSTEM/TABLE.BIN: find + arm at each attach of the drive, check only for a block that differs */
    *(.text.*5files6logger7recover* .text.*3fat11table_guard* .text.*3mscNt*4Disk11write_phase* .text.*5drive19table_guard_session*);
    /* the page of a start that scans the capture phase, and of the FPGA update */
    *(.text.*4pass6screen*8ScanPage4show* .text.*4pass6screen14show_busy_page*);
    *(.text.*4pass5files10files_body* .text.*4pass5files14mask_band_step* .text.*4pass5files8log_step* .text.*4pass5files12arb_requests* .text.*4pass5files8arb_step* .text.*4pass5files10arb_revert* .text.*4pass5files11render_step* .text.*4pass5files13render_failed*);
    /* files::refs RefIo::mask_band_show / mask_band_end: called only from mask_band_step (Mask band upload / take-back, once per Mask
       entry / exit). Symbol-specific globs: a generic instance (mask_band_show::<.., mask_band_step closure>) names mask_band_step only
       in its type arguments, and the old `.text.slow.ref_*` link_section names matched no statement here (placed in hot .text) */
    *(.text.*5files4refs*5RefIo14mask_band_show* .text.*5files4refs*5RefIo13mask_band_end*);
    /* files::refs RefIo: the Reference menu / save / REF? / SHADOW? paths, once per key press, boot or console command (every caller is a
       cold fn: files_body, apply_ref_menu, console_cmd). Named here since the `.text.slow.ref_*` attributes went (STORE-74 / 75); the
       attributes matched no statement, so these ten stayed in the hot .text. load_shown / not_loaded are show_slot's own callees */
    *(.text.*5files4refs*5RefIo4open* .text.*5files4refs*5RefIo9sync_menu* .text.*5files4refs*5RefIo11menu_closed* .text.*5files4refs*5RefIo12image_loaded*
      .text.*5files4refs*5RefIo9key_event* .text.*5files4refs*5RefIo9show_slot* .text.*5files4refs*5RefIo10load_shown* .text.*5files4refs*5RefIo10not_loaded*
      .text.*5files4refs*5RefIo12request_save* .text.*5files4refs*5RefIo9poll_save* .text.*5files4refs*5RefIo20ref_words_into_arena* .text.*5files4refs*5RefIo5query*);
    /* fw console-only fns (RELOAD; S1E / S1W) and the settings saver's per-pass note (C20, ex `.text.slow.*`
       attributes). Saver::note (200 B: one compare of the saved form) runs once per pass from the hot pass_files stub;
       kept cold: a few us of slow-flash fetch in a 4.5 ms pass target (HYPOTHESIS, not measured) vs 200 B fast flash */
    *(.text.*11fpga_reload6reload* .text.*12config_flash*9Spi1Flash8bus_gate* .text.*12config_flash*9Spi1Flash10sample_bus*
      .text.*11settings_io*5Saver4note*);
    /* cold key-policy fns of app::controls (setting change / SCPI / chord / one arrow press): symbol-specific, the module
       itself stays in the hot block below (this statement is textually first, so it wins) */
    *(.text.*_3app8controls*clamp_ranges*
      .text.*_3app8controls*10CentreWait* .text.*_3app8controls*arrow* .text.*_3app8controls*9put_h_pos*
      /* moved from app::command (default placement there): menu / Trigger Center glue of the key path */
      .text.*_3app8controls*menu_choices* .text.*_3app8controls*source_extremes*);
    /* cold fns of the hot crates (menu / note / dump / selfcal / refwave paths, once per key press or file action, not per pass).
       Symbol-specific like the controls fns above: the module stays in the hot block below (this statement is textually first).
       These fns carried `.text.slow.<name>` attributes until an architecture review (no statement here names `.text.slow*`: the attribute only dodged the hot globs and placed nothing in the cold zone). */
    /* app::flashwin */
    *(.text.*_3app8flashwin*3crc* .text.*_3app8flashwin*5erase* .text.*_3app8flashwin*17power_off_blocked* .text.*_3app8flashwin*7program*);
    /* fpgamap::glass */
    *(.text.*_7fpgamap5glass*10abort_line* .text.*_7fpgamap5glass*5bytes* .text.*_7fpgamap5glass*9end_start* .text.*_7fpgamap5glass*8end_line* .text.*_7fpgamap5glass*5flush* .text.*_7fpgamap5glass*3num* .text.*_7fpgamap5glass*4pair* .text.*_7fpgamap5glass*3put* .text.*_7fpgamap5glass*3row* .text.*_7fpgamap5glass*4dec3* .text.*_7fpgamap5glass*10send_lines*);
    /* fpgamap::take_run (compare_bufs: the SHADOW? console compare only; split over the arena, +88 B; timing_state in
       take_run::pops, raw_store in take_run::debug_reads: the `*` after `8take_run` spans the submodule; fft_peak left this list: pass_draw's
       screen_view! calls it every pass, so it takes the hot `_7fpgamap` pattern below) */
    *(.text.*_7fpgamap8take_run*8raw_page* .text.*_7fpgamap8take_run*9raw_store* .text.*_7fpgamap8take_run*12timing_state*
      .text.*_7fpgamap8take_run*12compare_bufs*);
    /* fpgamap::screen_wait::ScreenWait abort: once per device clear (pass::usb_io); its per-pass poll stays hot.
       Was cold by default placement in fw::instrument until it was moved here */
    *(.text.*_7fpgamap11screen_wait*10ScreenWait5abort*);
    /* fpgamap::spi1bus */
    *(.text.*_7fpgamap7spi1bus*5quiet*);
    /* fpgamap::phase (fast-flash margin): the acquisition-start clock-phase calibration (Choice traced / establish, take, centre,
       scan_offsets, the fw ClockScanHost trait impl). Caller chains: App::start_shown in app::acquisition (slow flash) <- pass_tasks; the console PHASE n / PHASE?
       (console_cmd/selfcal.rs, cold); never reached from screen::draw / Sweep::step / TakeRunner::poll (hot_calls.py walk + ELF caller check) */
    *(.text.*7fpgamap5phase*);
    /* app::controls apply_menu (fast-flash margin): one menu value applied per key / recall / SCPI / console call; every caller is a slow-flash fn */
    *(.text.*_3app8controls*10apply_menu*);
    /* scope_core::decode::menu DecodeItem::put and UserSettings::set_decode (SCPI decode settings): their callers are the menu's field_step (one key press) and the
       three :DECode SCPI setters, all slow-flash fns; called from three places it is no longer inlined, and stayed 276 B in the hot zone */
    *(.text.*10scope_core6decode4menu*10DecodeItem3put* .text.*10scope_core4user*12UserSettings10set_decode*);
    /* app::controls fft_math_guard (fast-flash margin): one key press (Math off / FFT source), caller is app::command key handling */
    *(.text.*_3app8controls*14fft_math_guard*);
    /* usb_device UsbDevice::get_descriptor: no glob while the fw crate is at opt-level "z" (the glob returns when fw is back
       at opt-level s): its one caller UsbDevice::poll (instantiated in fw, minsize) inlines it, a glob would match no symbol */
    /* scope_core::hold widen (once per Mask entry) */
    *(.text.*10scope_core4hold5widen*);
    /* scope_core::trig_align with_place (+ the inlined ets_place, the 16-tap windowed-sinc bisection): once per
       record, on the trigger lane's read in Acquisition ETS only (fpgamap spans ets_lane); a Sample read never calls it */
    *(.text.*10scope_core10trig_align10with_place*);
    /* scope_core::trig_align crossing_at (the line fit of the drawn edge, ~0.9 KB: sums, band, column walk, i64 solve):
       phase_of calls it once per trigger-lane read of an aligned INTERP window (a few us per column of glue; the per-point
       8-tap work stays hot in drawn_point). Its closures (crossing_at*) go with it */
    *(.text.*10scope_core10trig_align11crossing_at*);
    /* scope_core::gen_settings GenSettings::set (fast-flash floor): one GEN field per key / SCPI / recall; every
       caller (app::command apply_inner, app::scpi_tree) is a slow-flash fn */
    *(.text.*10scope_core12gen_settings*11GenSettings3set .text.*10scope_core12gen_settings*11GenSettings7set_mod*);
    /* F4 serial trigger (a-c): the per-event bodies the branch grew, none reachable from the hot_calls.py roots: fpgamap::start::start
       (the acquisition start of a key press / SCPI message; scope_core::start::same_record is HOT, no pattern here:
       TakeRunner::poll calls it on every step, from slow flash it cost the 16K FFT 0.3 frames/s), and
       the settings sector codec (check / get_state / put_state: one settings load or save, generic over the 54 slots) */
    *(.text.*_7fpgamap5start13start_at_mean*
      .text.*_8settings5check* .text.*_8settings9get_state* .text.*_8settings9put_state*);
    /* fw pass::keys::menu_act_run (split from the hot pass_menu_act stub = host-write stamp + `ui.act.take()`): runs once per menu
       action (save / recall / self-cal / file saves). Moved for the fast-flash margin (3216 B were left, < 4096 B) */
    *(.text.*4pass4keys12menu_act_run*);
    /* the copy of the factory calibration (SYSTEM/CALIB.BIN): once at boot and per CALIB?; the master's parser: boot and
       one acquisition start (out of line since the copy calls it too) */
    /* SYSTEM/TABLE.BIN (settings::table: `keep` for STAT?, `seal`): console query and one menu action, never in a pass */
    *(.text.*_8settings5table*);
    /* its menu action (System page 2 Restore): restore_table with the table rules (`defaults`, `RUNS`) and the action's body */
    *(.rodata.*_8settings5table* .text.*5drive13restore_table* .text.*4pass4keys11restore_act*);
    *(.text.*_8settings5calib* .text.*_5files5calib* .text.*10scope_core2fe*3Cal12parse_master*);
    /* the cold bodies of the hot pass_* stubs, each runs only on its own event: keys_press_run (one accepted
       key press), tasks_store_phase (a clean phase scan to store), tasks_reboot (a due REBOOT), usb_resume_read (a message is
       suspended: the screen read-out resumes), screen_start (a CHn? query
       starts its read-out). tasks_steps and loop_start left this list for the hot block (per pass / per take) */
    *(.text.*4pass4keys14keys_press_run* .text.*4pass3acq17tasks_store_phase* .text.*4pass3acq12tasks_reboot*
      .text.*4pass6usb_io15usb_resume_read* .text.*4pass6usb_io12screen_start*);
    /* the per-press bodies below keys_press_run, each runs once per accepted key press or menu action, never every pass:
       key_press (panel + console key), file_act (Save -> File / Shot), setting_act (Save -> Setting / Call / Default / Factory) */
    *(.text.*4pass4keys9key_press* .text.*4pass4keys8file_act* .text.*4pass4keys11setting_act*);
    /* the four bus decoders, DMX512, 1-Wire, NEC and Modbus RTU (scope_core decode::dmx / decode::onewire /
       decode::nec / decode::modbus, and decode::edges, the level-edge tracker only the 1-Wire and NEC decoders use). Their entries
       (feed_pops, #[inline(never)]) are called from the hot Decoder::feed of decode::job only while that protocol is selected; the five
       older decoders (UART, I2C, SPI, CAN, LIN) stay hot. The shared ByteSampler (decode::byte) and threshold code (decode::level) stay hot.
       The cold fetch costs a few us per decode pass of the selected decoder (HYPOTHESIS, not measured: the unit row reads the live
       pass time from the DECODE? reply) */
    *(.text.*_10scope_core6decode3dmx* .text.*_10scope_core6decode7onewire* .text.*_10scope_core6decode3nec*
      .text.*_10scope_core6decode6modbus* .text.*_10scope_core6decode5edges*);
    /* the arms of the four new protocols that the hot decode code would inline (flash-margin win-back of the M10 merge):
       decode::job Decoder::new_s7 (the decoder set-up; a run read of the selected protocol), decode::text label_s7 (bus-row label)
       and entry_text_s7 (box text of the 1-Wire / NEC entry kinds), each `#[inline(never)]`, called from the hot fn only while one of
       the four is selected / shown; and the named page statics of their Decode / Setup menus (ui::menu::defs COLD_DECODE_*), read only
       while such a menu is open. The five older protocols stay hot. */
    *(.text.*_10scope_core6decode3job*7Decoder6new_s7* .text.*_10scope_core6decode4text8label_s7*
      .text.*_10scope_core6decode4text13entry_text_s7*);
    *(.rodata.*2ui4menu4defs*COLD_DECODE_*);
    /* The Baud name table (16 &str, 8 of them for LIN) of the Decode / Setup menus, read only while such a menu is open */
    *(.rodata.*2ui4menu4defs*DEC_BAUD_NAMES*);
    /* the decode event list (M2), each part runs only while Decode > List is On or on its own key: the table (ui::event_list,
       drawn per band while shown; hot_calls.py ALLOW), the table model scope_core::decode::table (time / CSV / cursor), the job's list and page
       fns (decode::job Key::listing / listing_part, DecodeJob::set_page / page), fw keys list_act and App::list_jump (one key press) */
    *(.text.*2ui10event_list* .text.*10scope_core6decode5table* .text.*10scope_core6decode3job*3Key12listing_part*
      .text.*10scope_core6decode3job*9DecodeJob8set_page* .text.*10scope_core6decode3job*9DecodeJob4page*
      .text.*4pass4keys8list_act* .text.*3app7command*9list_jump*);
    *(.rodata.*2ui10event_list* .rodata.*10scope_core6decode5table*);
    /* generic fns (mangled _RINv..., instantiated in fw): formerly .text.slow attributes; the per-module patterns above
       were generated from the non-generic symbols and missed them */
    *(.text.*_7fpgamap5glass12shot_compare15capture_compare* .text.*_7fpgamap6window17screen_points_cut*
      .text.*_7fpgamap6window11screen_take*
      .text.*_7fpgamap7spi1bus6sample* .text.*_7fpgamap7spi1bus10write_gate*);
    /* app::selfcal App::half_sweep: a console command, its only caller is console_cmd::selfcal. selfcal_apply and the
       sweep position step run once per Self-cal / sweep step (seconds apart), called from selfcal_step / half_step */
    *(.text.*_3app7selfcal*3App10half_sweep* .text.*_3app7selfcal*3App13selfcal_apply* .text.*_3app7selfcal*3App10sweep_step*);
    /* fpgamap::take_run::pops::capture_run_means is HOT (no pattern here): once per take, three to four takes per FFT run */
    /* scope_core::meas_stream Timing::add_pairs is HOT (no pattern here): the per-pop loop of every
       PEAK Timing measure (8192 pops per lane and run). In the cold list it ran from slow flash at 0x08068e78, 170 B:
       tag 9 = 1.5-2.1 us per pop in PEAK (24 ms of a 42 ms run) */
    /* scope_core::meas_stream Fit::rel_wide: the i128 line-fit crossing of an edge whose fit
       episode is too long for the i64 form (Fit::small: >= 512 steps, a slow slope: <= 16 such edges per 8192-step
       record); the short-episode i64 form stays hot in Timing::close */
    *(.text.*10scope_core11meas_stream*3Fit8rel_wide*);
    /* scope_core::acq */
    /* acq peak_fits: hot (reached from screen::draw) */
    /* scope_core::fft */
    *(.text.*_10scope_core3fft*11with_option*);   /* option_of: hot (screen::draw) */
    /* scope_core::fft_mcu */
    /* fft_mcu Run::peak_dbfs: hot (TakeRunner::fft_peak per pass while an FFT run is done) */
    /* scope_core::focus */
    *(.text.*_10scope_core5focus*5after*);
    /* scope_core::measure */
    *(.text.*_10scope_core7measure*19mean_gnd_milli_code*);
    /* scope_core::selfcal */
    *(.text.*_10scope_core7selfcal*4step*);
    /* ui::cursor */
    *(.text.*_2ui6cursor*6centre*);
    /* ui::cursor Cursors::key_repeat (fast-flash margin): one cursor key step per press, called only from app::command key handling */
    *(.text.*_2ui6cursor*10key_repeat*);
    /* ui::menu */
    *(.text.*_2ui4menu*14fft_item_press* .text.*_2ui4menu*8list_key* .text.*_2ui4menu*13selfcal_panel* .text.*_2ui4menu*10panel_draw*
      .text.*_2ui4menu*4Menu3key* .text.*_2ui4menu*11load_values* .text.*_2ui4menu*10field_step*);   /* fast-flash margin: Menu::key (one key press), load_values (recall / boot / SCPI apply); also Menu::field_step (one value step, called from Menu::key paths only) */
    /* ui::note */
    *(.text.*_10scope_core11file_result*10FileResult4word* .text.*_2ui4note*4show* .text.*_2ui4note*3put* .text.*_2ui4note*7Message* .text.*_2ui4note*5Milli* .rodata.*_2ui4note*);
    /* scope_core::decode::text */
    /* decode::text label: hot (decode_view::draw per band) */
    /* scope_core::refwave */
    *(.text.*_10scope_core7refwave*8classify* .text.*_10scope_core7refwave*6encode*);
    /* ui::about */
    *(.text.*_2ui5about*4draw*);
    /* ui::fpga_image */
    *(.text.*_2ui10fpga_image*4draw*);
    /* ui::measure_view, fft_label, cursor draw_stacked / readout_area, main_screen ref_info, menu panel / list draw,
       decode_view draw: none cold. Draw functions reached from screen::draw are hot while shown (they run per band per
       pass) */
    /* cold fw pass modules: console command dispatch, SCPI snapshot / apply */
    *(.text.*11console_cmd* .text.*7console5reply* .text.*4pass9scpi_link*);
    /* the reload path (moved out of console_cmd: once per RELOAD / lost PLL lock; restore_normal is inlined into its cold callers) */
    *(.text.*4pass5image12after_reload* .text.*4pass5image12reload_image*);
    /* The console grammar's command / error literals (console crate `lit!`: one named static per literal,
       .rodata.<path> sections; console::args SELFCAL_CELLS, the keyword table console::parse::table::GRAMMAR). A plain literal is anonymous rodata
       (.rodata..Lanon.<hash>.N, no module in its name under fat LTO) and so matched the hot `.rodata.*` glob below:
       DMMUI? cost the hot zone 24 B. Parsing runs once per received console line, never per pass.
       The fixed-text replies too (`reply_lit(lit!(..))` in console::reply::* and fw console_cmd). */
    *(.rodata.*_7console5parse* .rodata.*_7console4args* .rodata.*_7console5reply* .rodata.*11console_cmd*);
    /* the two literals of `<Reply as ReplyText>::write` (console crate root, lib.rs: the ID? text and the line end): their symbol
       `_RNv..ReplyText5write3LIT` names no console module, so the globs above miss it (it sat at 0x08007532 in the hot zone, 19 B) */
    *(.rodata.*9ReplyText5write3LIT*);
    /* the SCPI engine's message run (scpi crate Scpi<I>::run, generic over the instrument: the instance is emitted in the fw crate) */
    *(.text.*_4scpi*4Scpi*3run*);
    . = ALIGN(8);
  } > FLASH
} INSERT AFTER .text;
/* GD32F303 flash runs zero-wait only in its first 256 KB (0x08000000-0x0803FFFF); above it every fetch
   stalls (HYPOTHESIS from the datasheet; device evidence = LOOP? shmax of the FFT pre step). Read-only tables
   (fft SIN_Q, fonts, SCPI tree) go first, right after the vector table, then the hot crates' code; the rest of
   .text (main, console, SCPI, USB, FAT ...) follows and its tail lands above 0x08040000 (slow-flash list in
   toolchain/flash/stack_frames.sh). */
SECTIONS
{
  .rodata_fast : ALIGN(4)
  {
    *(.rodata .rodata.*);
    . = ALIGN(4);
    /* hot code next (v0-mangled section names: FFT/DSP, the key policy (app::controls, ex fpgamap::controls), builtins mem and float, core, libm, drawing, UI renderers) */
    /* fpgamap: every module, but not the bare type argument `_7fpgamap5image5Gated`: the fw's bus type is Gated<FpgaBus>, so each
       fw function generic over the bus carries that text in its name (cold ones filled the hot zone, 18 KB over). The methods of
       Gated itself are `5imageINtB..` = still matched. */
    *(.text.*_7fpgamap[0-46-9]* .text.*_7fpgamap5[!i]* .text.*_7fpgamap5i[!m]* .text.*_7fpgamap5image[!5]* .text.*_10scope_core[0-9]* .text.*_4regs[0-9]* .text.*_3app8controls* .text.*17compiler_builtins* .text.mem* .text.__aeabi* .text.__divmoddi4 .text.__udivmoddi4 .text.*4core[0-9]*);
    /* _2uiN: inherent impl methods of the ui crate root (Frame::text / set / fill_solid, mangled _2uiNtB.._5Frame..)
       miss the [0-9] form (concrete Frame::text ran from slow flash, text bands 2x slower) */
    /* _22embedded_graphics_core: Rectangle::intersection / contains (per glyph and per fill_solid) */
    *(.text.*4libm[0-9]* .text.*17embedded_graphics* .text.*22embedded_graphics_core* .text.*_2ui[0-9]* .text.*_2uiN*);
    /* per-pass fw loops: take_run steps (FIFO pops), sweep driver, USB device poll, the main loop, screen draw */
    *(.text.*10TakeRunner4poll* .text.*5Sweep4step* .text.*10usb_device* .text.*cortex_m_rt_main* .text.*11draw_screen*);
    /* the main loop pass functions (fw pass modules) and their closures */
    *(.text.*3app*pass_* .text.*4pass*pass_*);
    /* the per-pass screen helpers of pass_draw / draw_screen, `#[inline(never)]` (own frame): sweep_track
       (Sweep::track inlined, ~0.8 KB) and its overlay inputs image_note / about_input; hot_calls.py roots them */
    *(.text.*4pass6screen11sweep_track* .text.*4pass5image10image_note* .text.*4pass5image11about_input*);
    /* pass_draw's per-pass callees: held_refresh (every pass) and Dma::wait (the end of every band push; TakeRunner::fft_peak,
       every pass via screen_view!, left the cold fpgamap::take_run list above; ~0.3 KB together). Its conditional callees scope_check (progress bar due) and seg_sync
       (idle passes, early return) stay slow (hot_calls.py ALLOW). Dma::run and its read / write_fixed16 are out of line
       since the console commands call them as well: every band push goes through them. */
    *(.text.*4pass6screen12held_refresh* .text.*3dmaNtB*_3Dma4wait .text.*3dmaNtB*_3Dma3run .text.*3dmaNtB*_3Dma*_fixed16);
    /* per-pass / per-take fns that ran from
       the unlisted .text above 0x08040000: Saver::poll, ReadoutShown::readout (+ closures), readout_view counter / trend,
       pass decode_want / loop_start (take_run), timers_poll, bode_tick (not bode_tick_cold) / mask_tick (measure), tasks_steps (acq),
       trigger_centre_pending (keys), files Logger::poll, usbd_serial SerialPort::write (its read is inlined into the callers) */
    *(.text.*11settings_io*5Saver4poll* .text.*3app12readout_view*12ReadoutShown7readout* .text.*3app12readout_view5trend*
      .text.*3app12readout_view7counter* .text.*4pass8take_run11decode_want* .text.*4pass8take_run10loop_start*
      .text.*4pass6timers11timers_poll* .text.*4pass7measure9bode_tick* .text.*4pass7measure9mask_tick* .text.*4pass3acq11tasks_steps*
      .text.*4pass4keys22trigger_centre_pending* .text.*6logger*6Logger4poll* .text.*11usbd_serial11serial_port*E5writeCs*);
    /* USB bus driver (usbd crate) and its interrupt entry */
    /* (opt-level z): machine-outlined helpers of hot code (LLVM OUTLINED_FUNCTION_N, shared code sequences) */
    *(.text.OUTLINED_FUNCTION_*);
    *(.text.USBD_LP_CAN0_RX0);
    . = ALIGN(8); /* .text needs 8 */
  } > FLASH
} INSERT AFTER .vector_table;
/* Hot-path allow-list (HOT-ALLOWLIST), generated by `python3 toolchain/flash/hot_calls.py ELF --memx mcu/fw/memory.x --write`, never hand-edited:
   the slow-flash (>= 0x08040000) callees the hot_calls.py walk reaches from the per-band roots and permits (its ALLOW table: each runs only on its
   own event, cold by design). stack_frames.sh FAILs, naming the lines of the block, when the list differs from the walk. A comment: no flash byte. */
/* HOT-ALLOWLIST-BEGIN
   <dmm::stats::Stats>::values
   <scope_core::decode::job::DecodeJob>::page
   <scope_core::fft_peaks::PeakTable>::row
   <ui::gen_screen::preview::PreviewCache>::fill::<ui::band_work::Direct>
   scope_core::decode::text::entry_text_s7::<scope_core::text::Text<24: usize>>
   scope_core::decode::text::label_s7::<scope_core::text::Text<24: usize>>
   ui::about::draw
   ui::event_list::draw::<ui::band_work::Direct>
   ui::event_list::drawn_key
   ui::event_list::view
   ui::fft_label::draw_table::<ui::band_work::Direct>
   ui::fpga_image::draw
   ui::menu::draw::selfcal_panel
   ui::screen::draw_dmm
   ui::screen::draw_gen::<ui::band_work::Direct>
   ui::screen::fft_label_table
   ui::screen::fft_table
HOT-ALLOWLIST-END */
/* cortex-m-rt places .text at _stext (PROVIDE default = end of .vector_table) */
_stext = ALIGN(ADDR(.rodata_fast) + SIZEOF(.rodata_fast), ALIGNOF(.text));
