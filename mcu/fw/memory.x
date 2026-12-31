/* GD32F303 (512 KB flash, 64 KB SRAM) behind the own bootloader mcu/boot. Flash layout: docs/developer/17-dualboot-mcu.md
     0x08000000 up to the FLASH origin  bootloader, never written by the app
     FLASH                              app region; the bootloader erases and writes only here
     0x0807CFF0-0x0807CFFF              the bootloader's app record (magic, length, CRC-32)
     0x0807D000-0x0807D7FF              status page of the bootloader, never written by the app
     0x0807D800-0x0807FFFF              identity + calibration, read only
   The FLASH line is the only place the app base is set. */

/* Placement is by module, never by function and never with a `link_section` attribute.
   - A module named `cold` lies in the slow flash, a module named `hot` in the fast flash. Code
     that differs from the rest of its module moves into such a submodule.
   - Modules that are cold or hot as a whole are named below.
   - An input section goes to the first matching statement of this script: the cold list comes
     first and wins. Code that no statement names follows the fast block, on either side.
   - Literals and outlined code have no module in their name: toolchain/flash/link_cold.py sorts
     them by who refers to them (cold_auto.x).
   toolchain/check/mcu_arch.sh checks each cold pattern on the linked image, and
   toolchain/flash/stack_frames.sh the hot symbols. */
MEMORY
{
  FLASH : ORIGIN = 0x08006000, LENGTH = 0x76FF0
  /* 0x20000000-0x2000FEFF = stack (bottom, MPU guard at the RAM base) + statics (top).
     The bootloader runs in the same RAM: mcu/boot/build.rs takes this line. */
  RAM   : ORIGIN = 0x20000000, LENGTH = 0xFF00
  /* Survives a system reset: starts where RAM ends (mcu/boot/build.rs checks it).
     0x2000FFE0-0x2000FFE7 = what the FPGA loaded (fw/src/loaded_image.rs); 0x2000FFE8-0x2000FFEF =
     restart count shared with the bootloader; 0x2000FFF0-0x2000FFFF = free for the reset code of a
     debugger. */
  PRESERVED : ORIGIN = 0x2000FF00, LENGTH = 0xE0
}
/* The ends of the two memories of the chip: what the console command MEM? may read
   (fw/src/console_cmd/probe.rs `readable_memory`). */
_chip_flash_start = 0x08000000;
_chip_flash_end = _chip_flash_start + 512K;
_chip_ram_end = ORIGIN(RAM) + 64K;

/* Stack below the statics: RAM = [guard | stack | .data .bss .uninit]. The statics end at the top of
   RAM, less than __stack_align bytes below it. The stack grows down from _stack_start (the start of
   the statics) to _stack_end = the RAM base, where mcu/fw/src/stack_guard.rs puts the MPU no-access
   guard (_stack_guard_size, a power of two >= 32): it is aligned there at any size. An overflow
   faults on the guard; an access below it leaves RAM and never reaches the statics. Every byte of
   statics is a byte less of stack (toolchain/flash/stack_frames.sh checks the total); statics larger
   than RAM are a link error. __stack_align = the largest alignment of the statics, so their layout
   is that of a start at the RAM base. Both _stack_* symbols override the defaults of cortex-m-rt. */
_stack_guard_size = 1024;
SECTIONS
{
  .stack (NOLOAD) :
  {
    _stack_end = .;
    /* += from the RAM base (asserted below): the same in lld and GNU ld */
    . += ALIGN(ORIGIN(RAM) + LENGTH(RAM) - (__euninit - __sdata) - (__stack_align - 1), __stack_align)
         - ORIGIN(RAM);
    _stack_start = .;
  } > RAM
} INSERT BEFORE .data;
__stack_align = MAX(8, MAX(ALIGNOF(.data), MAX(ALIGNOF(.bss), ALIGNOF(.uninit))));
ASSERT(_stack_end == ORIGIN(RAM),
       "stack below the statics: the stack (and its guard) must start at the RAM base");
ASSERT(_stack_guard_size >= 32 && (_stack_guard_size & (_stack_guard_size - 1)) == 0,
       "stack below the statics: the MPU guard size must be a power of two >= 32");
ASSERT(_stack_start >= _stack_end + _stack_guard_size,
       "stack below the statics: no stack above the guard");

/* The RAM loader's start copies the staged image from STAGING (pass::state) to its link address
   0x20002000 (settings::loader_image::LINK_ADDR) with a register-only forward copy; the source and
   the target overlap, so a forward copy is correct only when the source lies at or above the
   target. STAGING is in the statics, above the stack, so this holds today; the check fails a future
   move of it below the target. */
ASSERT(STAGING >= 0x20002000,
       "RAM loader: the staging static must lie at or above the loader link address 0x20002000");

SECTIONS
{
  .preserved (NOLOAD) : ALIGN(4)
  {
    KEEP(*(.preserved .preserved.*));
  } > PRESERVED
} INSERT BEFORE .uninit;

/* The cold list: code and tables that run on an event (a key press, a message, a file action, a page
   without the trace), never in every pass. INSERT AFTER .text puts it behind all other code, in the
   slow flash. It stays before .rodata_fast in this file, whose patterns name whole crates. */
SECTIONS
{
  .text_fmt_slow : ALIGN(4)
  {
    /* literals and outlined code that only cold code uses, listed per link */
    INCLUDE cold_auto.x
    /* the mark of the board for the release tools: no code refers to it */
    KEEP(*(.rodata.*_10hds307s_fw10board_mark*));
    /* every module named `cold`; the class in front keeps out a hot generic function that has such a
       module only in a type argument (a back reference, `B5_`, stands there) */
    *(.text.*[0-9a-z]4cold[0-9A-Z]* .rodata.*[0-9a-z]4cold[0-9A-Z]*);
    /* number and text formatting of the replies and panic messages */
    *(.text.*4core3fmt*);
    /* sin / cos / Bessel, exp, log, atan: the generator's sample table and the Bode phase */
    *(.text.*10scope_core9wave_math*);
    *(.text.*4libm4math4expf* .text.*4libm4math4logf* .text.*4libm4math5atanf*);
    /* SCPI: the message engine, the command tree, the link to the passes */
    *(.text.*_4scpi* .text.*_3app9scpi_tree* .text.*4pass9scpi_link*);
    *(.rodata.*_3app9scpi_tree*);
    /* the console: commands, replies, grammar */
    *(.text.*11console_cmd* .text.*7console5reply*);
    *(.rodata.*11console_cmd* .rodata.*_7console5reply* .rodata.*_7console5parse*
      .rodata.*_7console4args* .rodata.*_7console4line*);
    /* the generator: page, table build, modulation ramp */
    *(.text.*2ui10gen_screen* .text.*7fpgamap3gen* .text.*10scope_core3gen*
      .text.*10scope_core7gen_mod4ramp*);
    *(.rodata.*2ui10gen_screen* .rodata.*10scope_core3gen*);
    /* the multimeter page */
    *(.text.*2ui10dmm_screen* .text.*3dmm4text* .text.*3dmm5stats*);
    *(.rodata.*2ui10dmm_screen*);
    /* tone and Bode results (once per sweep point) */
    *(.text.*10scope_core4tone* .text.*10scope_core4bode*);
    /* the parts of the 1-Wire, NEC, Modbus RTU, WS2812 and DALI decoders outside `Decoder::feed_cold`,
       entered only while one is selected, and the event list (List On). HYPOTHESIS: the slow
       fetch costs a few us per decode pass; the pass time in the DECODE? reply would prove it */
    *(.text.*_10scope_core6decode7onewire* .text.*_10scope_core6decode6modbus*
      .text.*_10scope_core6decode5edges* .text.*_10scope_core6decode6ws2812*
      .text.*_10scope_core6decode4dali*);
    *(.text.*2ui10event_list* .text.*10scope_core6decode5table*);
    *(.rodata.*2ui10event_list* .rodata.*10scope_core6decode5table*);
    /* the file system and the stores of the settings: start-up and file work. `_3fatNtB` = a method
       of the crate, not a type of it in the name of another function */
    *(.text.*_3fat5write* .text.*_3fat7journal* .text.*_3fatNtB* .text.*_3fat9fat12_set*);
    *(.rodata.*_3fat7journal*);
    *(.text.*_8settings4nref* .text.*_8settings5store* .text.*_8settings10fixed_file*);
    /* files, reference waveforms, stored settings, the guard of the table file on the drive */
    *(.text.*_5files8csv_text* .text.*_5files4refs* .text.*_5files5calib*);
    *(.rodata.*_5files8csv_text*);
    *(.text.*_8settings5table* .text.*_8settings5calib* .text.*3fat11table_guard*);
    *(.rodata.*_8settings5table*);
    /* texts of the note line and of a file result */
    *(.text.*_10scope_core11file_result*);
    *(.rodata.*_10scope_core11file_result* .rodata.*_2ui4note*);
    /* screen dumps, memory dumps, FPGA configuration, the display setup at the start */
    *(.text.*_7fpgamap5glass5lines* .text.*_7fpgamap5glass10frame_dump*
      .text.*_7fpgamap8take_run11debug_reads* .text.*_7fpgamap5glass11panel_setup*);
    *(.text.*_10hds307s_fw11fpga_reload*);
    /* the clock-phase calibration at the start of an acquisition */
    *(.text.*7fpgamap5phase*);
    . = ALIGN(8);
  } > FLASH
} INSERT AFTER .text;
/* The fast block, right behind the vector table: read-only data that the cold list does not name,
   then the code of every pass. */
SECTIONS
{
  .rodata_fast : ALIGN(4)
  {
    *(.rodata .rodata.*);
    . = ALIGN(4);
    /* every module named `hot` */
    *(.text.*[0-9a-z]3hot[0-9A-Z]*);
    /* fpgamap: every module, but not the bare type argument `_7fpgamap5image5Gated`: the bus type of
       fw is Gated<FpgaBus>, so each fw function generic over the bus carries that text in its name.
       The methods of Gated itself (`5imageINtB..`) still match. */
    *(.text.*_7fpgamap[0-46-9]* .text.*_7fpgamap5[!i]* .text.*_7fpgamap5i[!m]*
      .text.*_7fpgamap5image[!5]*);
    /* DSP, CRC32, registers, key policy, readouts, drawing */
    *(.text.*_10scope_core[0-9]* .text.*_5crc32[0-9]* .text.*_4regs[0-9]* .text.*_3app8controls*
      .text.*_3app12readout_view* .text.*_3app7keyscan* .text.*_12SelfCalState6active*
      .text.*4pass3acq13loop_fft_take*);
    *(.text.*_2ui[0-9N]* .text.*17embedded_graphics* .text.*22embedded_graphics_core*);
    /* core, float and integer helpers, memory copies */
    *(.text.*4core[0-9]* .text.*4libm[0-9]* .text.*17compiler_builtins* .text.mem*
      .text.__aeabi* .text.__divmoddi4 .text.__udivmoddi4);
    /* fw: the crate root (the main loop), the function `pass_*` of each pass module, the measuring
       pass, the DMA driver of the screen, the clock read of the sweep's band budget */
    *(.text.*4pass6screen10sweep_step*);
    *(.text._RNvCs*_10hds307s_fw* .text.*4pass*pass_* .text.*4pass7measure*
      .text._RN*_10hds307s_fw3dma*);
    /* fw: the keypad, the multimeter link, the USB classes, the clock, the ports of the passes. A
       pass function that no line here names lies behind this block and turns slow when the block
       grows: toolchain/flash/hot_pass.py fails on it. */
    *(.text.*_10hds307s_fw6keypad* .text.*_10hds307s_fw8dmm_link* .text.*_10hds307s_fw3tmc*
      .text.*_10hds307s_fw6cdc_tx* .text.*_10hds307s_fw6uptime* .text.*4pass7battery*
      .text.*4pass6timers8key_acts* .text.*4pass5state6kicker* .text.*4pass5state*5Store5drive*
      .text.*4pass5state*8AcqState9math_take* .text.*4pass5state*8AcqState11math_choice* .text.*_fw11settings_io10saved_form*
      .text.*_3dmm*4Plan3new* .text.*_3app4bode*10bode_label*);
    *(.text.*_7drivers5ports* .text.*_7drivers11drive_flash* .text.*_7drivers3nor*8deselect*);
    /* USB: the stack, its bus driver (`[!6]`: not each function with the bus as a type argument),
       the serial port, the poll of the USB drive, the interrupt entries (vector names carry no
       module) */
    *(.text.*10usb_device* .text.*_4usbd3bus[!6]* .text.*_11usbd_serial11serial_port* .text.USBD_*
      .text.*_6usbmsc9transport* .text.*_6usbmsc6buffer* .text.*_6usbmsc8subclass* .text.*_6usbtmc*
      .text.*_8usb_disk* .text.*_4usbd*10Peripheral* .text.*_11usbd_serial6buffer*);
    /* outlined code that link_cold.py leaves here because hot code uses it */
    *(.text.OUTLINED_FUNCTION_*);
    . = ALIGN(8); /* .text needs 8 */
  } > FLASH
} INSERT AFTER .vector_table;
/* The slow-flash functions that the per-band draw code may call: each runs only on its own event.
   Generated by `python3 toolchain/flash/hot_calls.py ELF --memx mcu/fw/memory.x --write`, never
   edited by hand; toolchain/flash/stack_frames.sh fails when the list differs from the image. */
/* HOT-ALLOWLIST-BEGIN
   <dmm::stats::Stats>::shown
   <scope_core::decode::job::DecodeJob>::page
   <ui::gen_screen::preview::PreviewCache>::fill::<ui::band_work::Direct>
   hds307s_fw::pass::screen::seg_sync::<fpgamap::image::Gated<hds307s_fw::fpga_bus::FpgaBus>>
   scope_core::decode::text::cold::entry_text_cold::<scope_core::text::Text<24: usize>>
   ui::about::cold::draw
   ui::event_list::draw::<ui::band_work::Direct>
   ui::event_list::drawn_key
   ui::event_list::view
   ui::fpga_image::cold::draw
   ui::menu::draw::cold::panel_draw
   ui::menu::draw::cold::selfcal_panel
   ui::screen::cold::draw_dmm
   ui::screen::cold::draw_gen::<ui::band_work::Direct>
HOT-ALLOWLIST-END */
/* The GD32F303 reads flash without wait states only below _fast_flash_end; toolchain/flash/flashmap.py
   takes the limit from this line. The fast block ends at least _fast_flash_reserve bytes below it.
   link_cold.py links twice. In its first pass (_link_cold_first_pass, set on its command line) the
   fast block still holds the literals that cold_auto.x moves out of the second, so only the second
   pass, the image, is checked. */
_fast_flash_end = 0x08040000;
_fast_flash_reserve = 4096;
ASSERT(DEFINED(_link_cold_first_pass)
       || ADDR(.rodata_fast) + SIZEOF(.rodata_fast) + _fast_flash_reserve <= _fast_flash_end,
       "fast flash: .rodata_fast ends too close to _fast_flash_end: move code that does not run in every pass into a module `cold`");
/* cortex-m-rt places .text at _stext (PROVIDE default = end of .vector_table) */
_stext = ALIGN(ADDR(.rodata_fast) + SIZEOF(.rodata_fast), ALIGNOF(.text));
