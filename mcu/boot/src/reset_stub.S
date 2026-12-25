@ Reset stub of the own bootloader: the first code after a reset (vector[1] = reset_hold, linked first in the image).
@ Own source; no address of any other bootloader. Runs at IRC8M 8 MHz, before the clock set-up, with no stack and no RAM.
@ (1) PA1 power hold, before anything else.
@ (2) Failsafe (asked for by the user): Save (PC13 to GND, low = pressed) held at power-on pulls PB14 (= flash SO, which the FPGA
@     reads in its configuration) low once, GLITCH_AT cycles after sample 0 of SysTick = 385 ms. That corrupts the read of
@     FPGA image slot A, the FPGA drops it and loads slot B. Then boot_start.
@ Save not held: PC13 is read (about 75 us pull-up settle), nothing else is written but the power hold and what is put back
@ at once (RCU_APB2EN, GPIOC CTL1 and OCTL). No backup register, no wait.
@ Save held: RCU_APB2EN (PBEN), SysTick CSR/RVR/CVR and PB14 (GPIOB CTL1, OCTL) are written and put back as found; PRIMASK is
@ masked for the pulse only and put back as found. The wait is bounded: SysTick counts down from 0x00FFFFFF (2.1 s), the
@ count since sample 0 reaches GLITCH_AT (< 2.1 s) before it wraps; if the counter does not leave 0 within 8 reads
@ (SysTick not running) there is no wait and no pulse.
    .syntax unified
    .thumb
    .section .text,"ax"

    .equ RCU_APB2EN,   0x40021018      @ bit2 PAEN, bit3 PBEN, bit4 PCEN
    .equ GPIOA_BASE,   0x40010800      @ PA1 = power hold
    .equ GPIOB_BASE,   0x40010C00      @ +0x04 CTL1 (PB14 = bits 27:24), +0x0C OCTL, +0x10 BOP, +0x14 BC
    .equ GPIOC_BASE,   0x40011000      @ +0x04 CTL1 (PC13 = bits 23:20), +0x08 ISTAT, +0x0C OCTL
    .equ SYST_CSR,     0xE000E010      @ +0x04 RVR, +0x08 CVR
    .equ GLITCH_AT,    3080000         @ 385 ms at 8 MHz after sample 0: middle of slot A's frame block (A's read ends 884.9 ms)
    .equ GLITCH_HALF,  14              @ NOPs per pulse half: ~16 cycles = 2 us at 8 MHz (low half, then high half)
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
    orr   r1, r1, #0x30        @ PA1 MD=0b11 (out 50 MHz), CTL=0b00 (push-pull) = handover.rs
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
    b.w   boot_start

save_held:
    ldr   r0, =RCU_APB2EN      @ GPIOB clock on (the PB14 pulse needs it); r12 = as found
    orr   r1, r12, #8          @ + PBEN
    str   r1, [r0]
    ldr   r1, [r0]             @ read back
    @ SysTick: counter on HCLK, no interrupt, 0x00FFFFFF .. 0. Found state (CSR, RVR) is put back below.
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

    @ The pulse: PB14 push-pull low ~2 us, then high ~2 us, then back to its CTL1 as found (floating input).
    @ Straight-line code with interrupts masked: the driven interval is 2 x GLITCH_HALF NOPs + 2 stores, ~34 cycles
    @ (~4.3 us); no branch inside.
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
