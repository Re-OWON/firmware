//! Front-panel keys (../docs/10 'Other GPIO'). Scan = the stock line-reversal scan (stock app: 0x0803D61C phases,
//! 0x0803CA6C pin modes; GPIO helpers 0x0803BF84 = BC (low), 0x0803BF88 = BOP (high)), re-implemented, not copied:
//!   rows    PC14 PC13 PE1 PE0  -> word bits 0..3
//!   columns PC0  PC1  PC2 PC15 -> word bits 4..7
//!   direct keys to GND on PC14 / PC13 -> word bits 8 / 9 (read while no line is driven)
//! A bit is 0 when its line reads low. Phases, one per PHASE_CYCLES (lines settle in between):
//!   DIRECT  rows pull-up in, columns open-drain released -> read PC14/PC13 (direct keys); a direct key skips the matrix
//!   ROWS    rows pull-up in, columns open-drain low      -> read rows
//!   COLUMNS columns pull-up in, rows open-drain low      -> read columns, word complete
//! Idle word = 0x3FF. Key code = app::keyscan::decode (the index of the word in the stock table 0x200004C8, 21 entries, values from the
//! stock RAM dump after boot; the stock decoder 0x0803A67C uses the index as the key code 1..18;
//! 19/20 = two-key patterns). Code 18 = RUN/STOP (seen in an emulation of the stock app). Codes -> key names: app::keyscan::held (checked key by key on the device).
//! A word is accepted after equal consecutive scans spanning app::keyscan::DEBOUNCE_MS (a fixed scan
//! count scaled the latency with the pass time and lost quick taps). Only the keypad pins' CTL nibbles are modified (PC5 = ADC, GPIOE
//! EXMC pins untouched); output levels via BOP/BC (atomic). Outputs are open-drain 2 MHz (PC13-PC15 limit).

use crate::ports::{PortC, PortE};
use gd32f3::gd32f303 as pac;

pub const IDLE_WORD: u16 = 0x3FF;

/// 1 ms per phase at 120 MHz (full scan 3 ms).
const PHASE_CYCLES: u32 = crate::clock::CYCLES_PER_MS;

const PC0: u32 = 0;
const PC1: u32 = 1;
const PC2: u32 = 2;
const PC13: u32 = 13;
const PC14: u32 = 14;
const PC15: u32 = 15;
const PE0: u32 = 0;
const PE1: u32 = 1;
const GPIOC_ROWS: [u32; 2] = [PC14, PC13];
const GPIOE_ROWS: [u32; 2] = [PE1, PE0];
const GPIOC_COLUMNS: [u32; 4] = [PC0, PC1, PC2, PC15];

/// CTL nibble: input with pull-up/down (pull-up when OCTL = 1).
const CFG_INPUT_PULL: u32 = 0b1000;
/// CTL nibble: open-drain output, 2 MHz.
const CFG_OUTPUT_OD_2MHZ: u32 = 0b0110;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Direct,
    Rows,
    Columns,
}

pub struct Keypad {
    phase: Phase,
    phase_start: u32,
    building: u16,
    debounce: app::keyscan::Debounce,
    /// Debounced word.
    pub word: u16,
    /// Key code of the debounced word (KEY_PATTERNS index), None = unknown pattern.
    pub code: Option<u8>,
    /// Accepted transitions idle -> key.
    pub presses: u32,
    pub last_code: u8,
}

impl Keypad {
    pub fn new(rcu: &pac::RCU, gpioc: &PortC, gpioe: &PortE, now: u32) -> Self {
        rcu.apb2en.modify(|_, w| w.pcen().set_bit().peen().set_bit());
        let mut keypad = Keypad::idle(now);
        keypad.configure(Phase::Direct, gpioc, gpioe);
        keypad
    }

    /// The scan state at `now`: direct phase, no key down.
    fn idle(now: u32) -> Self {
        Keypad {
            phase: Phase::Direct,
            phase_start: now,
            building: 0,
            debounce: app::keyscan::Debounce::new(IDLE_WORD),
            word: IDLE_WORD,
            code: Some(0),
            presses: 0,
            last_code: 0,
        }
    }

    /// FWHOST host double of `new` (console_cmd/host_harness.rs `Hw`): no pin set-up; `pass_keys` is not built in the
    /// host test (main.rs `main_pass`), console KEY lines are the harness's keys.
    #[cfg(test)]
    pub(crate) fn host(now: u32) -> Self {
        Keypad::idle(now)
    }

    fn rows_input(gpioc: &PortC, gpioe: &PortE) {
        let c: u32 = GPIOC_ROWS.iter().map(|p| 1 << p).sum();
        let e: u32 = GPIOE_ROWS.iter().map(|p| 1 << p).sum();
        gpioc.set_pins(c);
        gpioe.set_pins(e);
        for &p in &GPIOC_ROWS {
            gpioc.set_pin_config(p, CFG_INPUT_PULL);
        }
        for &p in &GPIOE_ROWS {
            gpioe.set_pin_config(p, CFG_INPUT_PULL);
        }
    }

    fn rows_low(gpioc: &PortC, gpioe: &PortE) {
        let c: u32 = GPIOC_ROWS.iter().map(|p| 1 << p).sum();
        let e: u32 = GPIOE_ROWS.iter().map(|p| 1 << p).sum();
        gpioc.clear_pins(c);
        gpioe.clear_pins(e);
        for &p in &GPIOC_ROWS {
            gpioc.set_pin_config(p, CFG_OUTPUT_OD_2MHZ);
        }
        for &p in &GPIOE_ROWS {
            gpioe.set_pin_config(p, CFG_OUTPUT_OD_2MHZ);
        }
    }

    /// Columns open-drain; `low` = driven low, else released (OCTL = 1).
    fn columns_output(gpioc: &PortC, low: bool) {
        let c: u32 = GPIOC_COLUMNS.iter().map(|p| 1 << p).sum();
        if low {
            gpioc.clear_pins(c);
        } else {
            gpioc.set_pins(c);
        }
        for &p in &GPIOC_COLUMNS {
            gpioc.set_pin_config(p, CFG_OUTPUT_OD_2MHZ);
        }
    }

    fn columns_input(gpioc: &PortC) {
        let c: u32 = GPIOC_COLUMNS.iter().map(|p| 1 << p).sum();
        gpioc.set_pins(c);
        for &p in &GPIOC_COLUMNS {
            gpioc.set_pin_config(p, CFG_INPUT_PULL);
        }
    }

    /// Order inside each phase: release/raise drivers before turning the opposite lines into outputs (no line pair is
    /// driven low against a pull-up input of the same key for longer than the phase).
    #[cfg_attr(target_os = "none", optimize(size))] // FS2-FWS: cold, fw crate at "s" (the hot path keeps s)
    fn configure(&mut self, phase: Phase, gpioc: &PortC, gpioe: &PortE) {
        match phase {
            Phase::Direct => {
                Self::columns_output(gpioc, false);
                Self::rows_input(gpioc, gpioe);
            }
            Phase::Rows => {
                Self::rows_input(gpioc, gpioe);
                Self::columns_output(gpioc, true);
            }
            Phase::Columns => {
                Self::columns_input(gpioc);
                Self::rows_low(gpioc, gpioe);
            }
        }
        self.phase = phase;
    }

    /// Call every main-loop pass (`now` = cycle counter, `ms` = uptime ms); returns Some(code) on an accepted press
    /// (idle -> known key).
    pub fn poll(&mut self, gpioc: &PortC, gpioe: &PortE, now: u32, ms: u32) -> Option<u8> {
        if now.wrapping_sub(self.phase_start) < PHASE_CYCLES {
            return None;
        }
        self.phase_start = now;
        let c = gpioc.levels();
        let e = gpioe.levels();
        let bit = |v: u32, pin: u32| ((v >> pin) & 1) as u16;
        match self.phase {
            Phase::Direct => {
                self.building = (bit(c, PC14) << 8) | (bit(c, PC13) << 9) | 0xFF;
                if self.building == IDLE_WORD {
                    self.configure(Phase::Rows, gpioc, gpioe);
                    None
                } else {
                    // A direct key is down: no matrix scan this round (stock state 1).
                    self.configure(Phase::Direct, gpioc, gpioe);
                    self.accept(self.building, ms)
                }
            }
            Phase::Rows => {
                let rows = bit(c, PC14) | (bit(c, PC13) << 1) | (bit(e, PE1) << 2) | (bit(e, PE0) << 3);
                self.building = (self.building & 0x3F0) | rows;
                self.configure(Phase::Columns, gpioc, gpioe);
                None
            }
            Phase::Columns => {
                let columns = bit(c, PC0) | (bit(c, PC1) << 1) | (bit(c, PC2) << 2) | (bit(c, PC15) << 3);
                let word = (self.building & 0x30F) | (columns << 4);
                self.configure(Phase::Direct, gpioc, gpioe);
                self.accept(word, ms)
            }
        }
    }

    fn accept(&mut self, word: u16, ms: u32) -> Option<u8> {
        let word = self.debounce.scan(word, ms)?;
        let was_idle = self.word == IDLE_WORD;
        self.word = word;
        self.code = app::keyscan::decode(word);
        if was_idle {
            if let Some(code) = self.code.filter(|&c| c != 0) {
                self.presses += 1;
                self.last_code = code;
                return Some(code);
            }
        }
        None
    }
}
