@ The first code after a reset (vector[1] = reset_hold): IRC8M 8 MHz, no stack, no RAM.
@ (1) PA1 holds the power on, before anything else.
@ (2) Save (PC13, low = pressed) held at power-on: PB14 (flash SO, read by the FPGA) is pulled low
@     once at GLITCH_AT, so the FPGA drops its image slot A and loads slot B.
@     The FPGA runs on through any other reset of this chip, so those get no pulse and no wait.
@ Save not held: only PC13 is read, after a pull-up settle of about 75 us.
@ RCU_APB2EN, GPIOB, GPIOC, SysTick and PRIMASK are put back as found. The wait of (2) is bounded:
@ GLITCH_AT lies below one SysTick turn (0x00FFFFFF, 2.1 s); a dead SysTick means no pulse.
    .syntax unified
    .thumb
    .section .text,"ax"

    .equ RCU_APB2EN,   0x40021018      @ bit2 PAEN, bit3 PBEN, bit4 PCEN
    .equ RSTSCK,       0x0C            @ RCU_RSTSCK, from RCU_APB2EN: the reset flags
    .equ PORRSTF_BIT,  27              @ power-on; 28..31 = software, watchdogs, low power
    .equ GPIOA_BASE,   0x40010800      @ PA1 = power hold
    .equ GPIOB_BASE,   0x40010C00      @ +4 CTL1 (PB14: bits 27:24), +0x0C OCTL, +0x10 BOP, +0x14 BC
    .equ GPIOC_BASE,   0x40011000      @ +0x04 CTL1 (PC13 = bits 23:20), +0x08 ISTAT, +0x0C OCTL
    .equ SYST_CSR,     0xE000E010      @ +0x04 RVR, +0x08 CVR
    .equ GLITCH_AT,    3080000         @ cycles after sample 0, 385 ms: the FPGA is reading slot A
    .equ GLITCH_HALF,  14              @ NOPs per pulse half (low, then high): ~16 cycles = 2 us
    .equ PIN_SAVE,     0x2000          @ PC13
    .equ PIN_MISO,     0x4000          @ PB14

    .global reset_hold
    .type reset_hold,%function
    .thumb_func
reset_hold:
    ldr   r0, =RCU_APB2EN
    ldr   r1, [r0]
    orr   r1, r1, #4           @ PAEN
    str   r1, [r0]
    ldr   r0, =GPIOA_BASE
    movs  r1, #2
    str   r1, [r0, #0x10]      @ BOP: PA1 latch high first
    ldr   r1, [r0]             @ CTL0
    bic   r1, r1, #0xF0
    orr   r1, r1, #0x30        @ PA1 MD=0b11 (out 50 MHz), CTL=0b00 (push-pull)
    str   r1, [r0]
    @ Save key: PC13 as an input with pull-up
    ldr   r0, =RCU_APB2EN
    ldr   r12, [r0]            @ APB2EN as found (after the hold)
    orr   r1, r12, #0x10       @ + PCEN
    str   r1, [r0]
    ldr   r1, [r0]             @ read back: the clock is on before the first GPIOC access
    ldr   r0, =GPIOC_BASE
    ldr   r2, [r0, #4]         @ CTL1 as found
    ldr   r3, [r0, #0x0C]      @ OCTL as found
    orr   r1, r3, #PIN_SAVE
    str   r1, [r0, #0x0C]      @ OCTL13 = 1: pull-up
    bic   r1, r2, #0x00F00000
    orr   r1, r1, #0x00800000  @ PC13 CTL = 0b10 (input pull-up/down), MD = 0b00
    str   r1, [r0, #4]
    movs  r1, #200             @ settle ~75 us (3 cycles per pass)
1:  subs  r1, r1, #1
    bne   1b
    ldr   r4, [r0, #8]         @ ISTAT
    str   r2, [r0, #4]         @ put back CTL1, OCTL, APB2EN
    str   r3, [r0, #0x0C]
    ldr   r0, =RCU_APB2EN
    str   r12, [r0]
    tst   r4, #PIN_SAVE
    beq   save_held            @ PC13 low = Save held
no_pulse:
    b.w   boot_start

save_held:
    @ A power-on clears all flags and sets PORRSTF (and EPRSTF, the reset pin, bit 26). PORRSTF
    @ stays set until software clears it, so a flag above it tells of a later reset. The flags are
    @ only read here: the bootloader and the app read them after this.
    ldr   r1, [r0, #RSTSCK]
    lsrs  r1, r1, #PORRSTF_BIT
    cmp   r1, #1               @ PORRSTF alone
    bne   no_pulse
    @ GPIOB clock on (the PB14 pulse needs it); r0 = RCU_APB2EN, r12 = as found
    orr   r1, r12, #8          @ + PBEN
    str   r1, [r0]
    ldr   r1, [r0]             @ read back
    @ SysTick: counter on HCLK, no interrupt, 0x00FFFFFF .. 0. CSR and RVR as found are put back
    @ below.
    ldr   r0, =SYST_CSR
    ldr   r8, [r0]             @ CSR as found
    ldr   r9, [r0, #4]         @ RVR as found
    ldr   r1, =0x00FFFFFF
    str   r1, [r0, #4]         @ RVR
    movs  r1, #0
    str   r1, [r0, #8]         @ CVR = 0 (any write clears; the first tick reloads RVR)
    movs  r1, #5
    str   r1, [r0]             @ CSR = ENABLE | CLKSOURCE(HCLK)
    movs  r2, #8               @ sample 0 = first CVR read other than 0; at most 8 tries
2:  ldr   r10, [r0, #8]
    cmp   r10, #0
    bne   3f
    subs  r2, r2, #1
    bne   2b
    b     5f                   @ SysTick does not run: no wait, no pulse
3:  ldr   lr, =GLITCH_AT
4:  ldr   r5, [r0, #8]
    sub   r5, r10, r5          @ cycles since sample 0 (CVR counts down)
    bic   r5, r5, #0xFF000000
    cmp   r5, lr
    blo   4b

    @ The pulse: PB14 push-pull low ~2 us, then high ~2 us, then back to its CTL1 as found
    @ (floating input). Straight-line code with interrupts masked: the driven interval is
    @ 2 x GLITCH_HALF NOPs + 2 stores, ~34 cycles (~4.3 us at 8 MHz); no branch inside.
    ldr   r1, =GPIOB_BASE
    ldr   r6, [r1, #4]         @ CTL1 as found
    ldr   r4, [r1, #0x0C]      @ OCTL as found
    bic   r5, r6, #0x0F000000
    orr   r5, r5, #0x03000000  @ PB14 MD = 0b11 (out 50 MHz), CTL = 0b00 (push-pull)
    mov   lr, #PIN_MISO
    str   lr, [r1, #0x14]      @ BC: PB14 latch low (the pin is still an input)
    mrs   r7, primask
    cpsid i
    str   r5, [r1, #4]         @ PB14 drives low
    .rept GLITCH_HALF
    nop
    .endr
    str   lr, [r1, #0x10]      @ BOP: PB14 drives high
    .rept GLITCH_HALF
    nop
    .endr
    str   r6, [r1, #4]         @ PB14 a floating input again (CTL1 as found)
    msr   primask, r7          @ PRIMASK as found
    str   r4, [r1, #0x0C]      @ OCTL as found

5:  movs  r1, #0               @ SysTick back as found: off first, RVR, CVR, then CSR
    str   r1, [r0]
    str   r9, [r0, #4]
    str   r1, [r0, #8]
    str   r8, [r0]
    ldr   r0, =RCU_APB2EN
    str   r12, [r0]            @ APB2EN as found
    b.w   boot_start
    .ltorg
