/* Own bootloader. build.rs fills in the RAM region (the RAM line of mcu/fw/memory.x). A host
   test checks the FLASH length against boot::layout. */
MEMORY
{
  FLASH : ORIGIN = 0x08000000, LENGTH = 0x5800
  /* FLASH = the 0x6000 bytes below the app base less one 2 KB page of reserve */
  /* Behind this RAM: the app's .preserved fault record, the restart count and the SWD trampoline.
     Only run.rs writes there: the restart count (8 bytes, settings crash_count). */
  RAM   : ORIGIN = @RAM_ORIGIN@, LENGTH = @RAM_LENGTH@
}
ENTRY(reset_hold)
EXTERN(BOOT_VECTORS boot_start)
_boot_stack_top = ORIGIN(RAM) + LENGTH(RAM);
SECTIONS
{
  .vectors ORIGIN(FLASH) : { KEEP(*(.boot_vectors)) } > FLASH
  /* the marker of our bootloader (boot::layout::BOOT_MARKER_AT), behind the vector table */
  .marker ORIGIN(FLASH) + 0x40 : { KEEP(*(.boot_marker)) } > FLASH
  .start : ALIGN(4) { KEEP(*(.boot_start)) } > FLASH
  .stub : ALIGN(4) { KEEP(*(.text)) } > FLASH
  .text : ALIGN(4) { *(.text.*) } > FLASH
  .rodata : ALIGN(4) { *(.rodata .rodata.*) . = ALIGN(4); } > FLASH
  .data : ALIGN(4) { _sdata = .; *(.data .data.*) . = ALIGN(4); _edata = .; } > RAM AT > FLASH
  _sidata = LOADADDR(.data);
  .bss (NOLOAD) : ALIGN(4) { _sbss = .; *(.bss .bss.* COMMON) . = ALIGN(4); _ebss = .; } > RAM
  /DISCARD/ : { *(.ARM.exidx .ARM.exidx.* .ARM.extab.*) }
}
_boot_reset = reset_hold;
ASSERT(_ebss + 4096 <= _boot_stack_top, "less than 4 KB stack");
/* The region the RAM loader image is linked for (start.rs) is free RAM: the bootloader's statics end
   below it, and at least 4 KB of its stack sit above it. */
ASSERT(_ebss <= _loader_ram_start, "the bootloader statics reach into the RAM loader image region");
ASSERT(_boot_stack_top - 4096 >= _loader_ram_end, "less than 4 KB between the RAM loader image and the bootloader stack");
