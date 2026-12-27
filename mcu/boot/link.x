/* Own bootloader. build.rs fills in the FLASH origin, the RAM region (the RAM line of
   mcu/fw/memory.x) and the reset entry. The host tests check the lengths against boot::layout. */
MEMORY
{
  FLASH : ORIGIN = @ORIGIN@, LENGTH = 0x5800
  /* FLASH = the 0x6000 bytes below the app base less one 2 KB page of reserve */
  /*@REGIONS@*/
  /* Behind this RAM: the app's .preserved fault record, the restart count and the SWD trampoline.
     Only run.rs writes there: the restart count (8 bytes, settings crash_count). */
  RAM   : ORIGIN = @RAM_ORIGIN@, LENGTH = @RAM_LENGTH@
}
ENTRY(@RESET@)
EXTERN(BOOT_VECTORS boot_start)
_boot_stack_top = ORIGIN(RAM) + LENGTH(RAM);
SECTIONS
{
  /*@PLACED_FIRST@*/
  .vectors ORIGIN(FLASH) : { KEEP(*(.boot_vectors)) } > FLASH
  /* the fixed address the reset stub (src/reset_stub.S) branches to: our start-up code sits there */
  .start ORIGIN(FLASH) + 0x144 : { KEEP(*(.boot_start)) } > FLASH
  /* the marker of our bootloader (boot::layout::BOOT_MARKER_AT): the padding behind the vector table */
  .marker ORIGIN(FLASH) + 0x40 : { KEEP(*(.boot_marker)) } > FLASH
  .stub : ALIGN(4) { KEEP(*(.text)) } > FLASH
  .text : ALIGN(4) { *(.text.*) } > FLASH
  .rodata : ALIGN(4) { *(.rodata .rodata.*) . = ALIGN(4); } > FLASH
  .data : ALIGN(4) { _sdata = .; *(.data .data.*) . = ALIGN(4); _edata = .; } > RAM AT > FLASH
  _sidata = LOADADDR(.data);
  .bss (NOLOAD) : ALIGN(4) { _sbss = .; *(.bss .bss.* COMMON) . = ALIGN(4); _ebss = .; } > RAM
  /DISCARD/ : { *(.ARM.exidx .ARM.exidx.* .ARM.extab.*) }
}
_boot_reset = @RESET@;
ASSERT(boot_start == ORIGIN(FLASH) + 0x144 || boot_start == ORIGIN(FLASH) + 0x145, "boot_start is not where the reset stub jumps");
ASSERT(_ebss + 4096 <= _boot_stack_top, "less than 4 KB stack");
/* The RAM loader's image region (settings::loader_image: LINK_ADDR .. LINK_ADDR + MAX_LEN) must be
   free RAM: the bootloader's statics end at or below LINK_ADDR, and at least 4 KB of its stack sit
   above the region end. Only the variants that start the loader (not swap) are checked (build.rs). */
/*@LOADER_RAM_ASSERT@*/
