/* Own bootloader. build.rs fills in ORIGIN and the reset entry. Every reserved length below is asserted against
   boot::layout by the host tests. */
MEMORY
{
  FLASH : ORIGIN = @ORIGIN@, LENGTH = 0x5800
  /* FLASH = the 0x6000 bytes below the app base less one 2 KB page of reserve */
  /*@REGIONS@*/
  /* 0x2000FF00-0x2000FFFF = the app's .preserved fault record, the restart count and the SWD trampoline: outside this
     RAM; only run.rs writes there, the restart count at 0x2000FFE8 (8 bytes, settings crash_count) */
  RAM   : ORIGIN = 0x20000000, LENGTH = 0xFF00
}
ENTRY(@RESET@)
EXTERN(BOOT_VECTORS boot_start)
_boot_stack_top = ORIGIN(RAM) + LENGTH(RAM);
SECTIONS
{
  /*@PLACED_FIRST@*/
  .vectors ORIGIN(FLASH) : { KEEP(*(.boot_vectors)) } > FLASH
  /* the fixed address the reset stub continues at (its STOCK_RESET = 0x08000145): our start-up code sits there */
  .start ORIGIN(FLASH) + 0x144 : { KEEP(*(.boot_start)) } > FLASH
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
