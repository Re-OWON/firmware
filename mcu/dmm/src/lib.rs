//! Multimeter (DMM) chip model of the HDS307S app; host-testable, `no_std`. `Reader` + `decode`
//! turn rx frames into `Reading`; `Func` / `Unit` / `Input` / `range_name` give what the screen
//! shows; `mode_plan` / `leave_plan` / `plan_to` build tx byte and switch pattern step lists;
//! `lines` gives the pin levels. The driver (fw/src/dmm_link.rs) owns USART1 (9600 8N1), the pins
//! and the timing; `Session` is in `session`. The chip is powered by FPGA aux register bit 0;
//! switch patterns 0-7 (six MCU pins + aux bit 1) select the input path; single tx bytes are the
//! chip's keys. Frames are "f " + payload + "\r\n"; a pattern change resets the chip to the first
//! function of the new input group.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

use scope_core::model::CapTop;

pub mod session;
pub mod stats;
pub mod text;
pub use session::{
    GOAL_PRESSES, GOAL_SETTLE_FRAMES, Link, Meter, Note, RangeGoal, SET_END_FRAMES,
    SWITCH_SETTLE_FRAMES, Session,
};
pub use stats::Stats;

#[cfg(test)]
mod tests;

/// USART1 baud rate (8N1).
pub const BAUD: u32 = 9600;
/// tx: the chip's special start (pattern 5, 0xCC); the chip answers it with one byte outside a
/// frame, 0xBB = ok, 0xEE = failed. HYPOTHESIS: a chip calibration / self-test mode; the chip's
/// command list proves it. Our app does not send it, so `Reader` drops every byte outside a frame.
pub const TX_START: u8 = 0xCC;
/// tx: the byte the DMM mode entry sends after the power wait (`mode_plan`).
/// HYPOTHESIS: the chip's "normal measuring" command; the chip's command list proves it.
pub const TX_MODE: u8 = 0xEE;
/// Gap between two actions of a plan (50 ms).
pub const STEP_GAP_MS: u16 = 50;
/// Wait after AUTO before more keys (600 ms); a leave or an entry does not keep to it.
pub const AUTO_WAIT_MS: u16 = 600;
/// Wait after the automatic RANGE press on the mV / mA input at range 0 (500 ms; `range_kick`).
pub const KICK_WAIT_MS: u16 = 500;
/// Wait after the DMM power is switched on, before the mode byte (`mode_plan`; 500 ms).
pub const POWER_MS: u16 = 500;
/// The chip stays powered this long after a leave (`leave_plan`), as in the original firmware: an
/// entry within it finds the chip running. A chip just switched on shows wrong values for some
/// seconds.
pub const LEAVE_HOLD_MS: u32 = 300_000;
/// The hold as the longest waits a plan step takes.
const HOLD_STEP_MS: u16 = 60_000;
/// Shortest time the DMM power stays off before an entry switches it on again (500 ms): a shorter
/// gap may leave the chip half reset.
pub const POWER_OFF_MS: u16 = 500;
/// DMM refresh: one frame consumed every 100 ms.
pub const POLL_MS: u16 = 100;

/// Chip keys = tx byte values. Byte 1 toggles only frame bit b7.5 and the count keeps changing. Our
/// app never sends it, the shown hold is local (`Session::set_hold`); bytes 4, 5 are unused.
/// HYPOTHESIS: byte 1 = HOLD; the chip's key list proves it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ChipKey {
    Select = 0,
    Hold = 1,
    Rel = 2,
    Range = 3,
    Auto = 6,
}

impl ChipKey {
    /// The plan step that sends this key's byte.
    pub const fn step(self) -> Step {
        Step::Tx(self as u8)
    }
}

/// Switch patterns of the inputs; `Spare4` and `Spare7` exist in the chip's table but no input path
/// uses them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Pattern {
    V = 0,
    MilliV = 1,
    A = 2,
    MilliA = 3,
    Spare4 = 4,
    Ohm = 5,
    Cap = 6,
    Spare7 = 7,
}

/// Pin levels of one switch pattern (true = high): PB7, PB6, PD6, PB5, AUX = FPGA aux register bit
/// 1 (bit 0 = DMM power stays 1), PB8, PD3. The chip's setters drive PB7, PB6, PD6 and PB5 low for
/// their argument 1, PB8 and PD3 high.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lines {
    pub pb7: bool,
    pub pb6: bool,
    pub pd6: bool,
    pub pb5: bool,
    pub aux_bit1: bool,
    pub pb8: bool,
    pub pd3: bool,
}

const fn pins(
    pb7: bool,
    pb6: bool,
    pd6: bool,
    pb5: bool,
    aux_bit1: bool,
    pb8: bool,
    pd3: bool,
) -> Lines {
    Lines { pb7, pb6, pd6, pb5, aux_bit1, pb8, pd3 }
}

const PATTERN_LINES: [Lines; 8] = [
    pins(true, true, false, false, false, true, false),
    pins(true, true, true, false, true, false, false),
    pins(true, false, true, false, false, true, false),
    pins(true, false, false, false, false, true, true),
    pins(false, true, true, false, false, true, true),
    pins(false, true, false, false, true, true, false),
    pins(false, false, false, true, true, true, false),
    pins(false, false, true, true, true, true, false),
];

/// Pin levels of a pattern.
pub const fn lines(p: Pattern) -> Lines {
    PATTERN_LINES[p as usize]
}

/// Measurement functions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Func {
    Acv = 1,
    Dcv = 2,
    Diode = 3,
    Cap = 4,
    Ohm = 5,
    Aca = 6,
    Dca = 7,
    Cont = 8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Volt,
    Curr,
    /// Ohm, continuity, diode (pattern 5, SELECT cycle).
    Res,
    Cap,
}

impl Func {
    pub const fn group(self) -> Group {
        match self {
            Func::Acv | Func::Dcv => Group::Volt,
            Func::Aca | Func::Dca => Group::Curr,
            Func::Ohm | Func::Cont | Func::Diode => Group::Res,
            Func::Cap => Group::Cap,
        }
    }
    pub const fn is_ac(self) -> bool {
        matches!(self, Func::Acv | Func::Aca)
    }
}

/// Position in the chip's SELECT cycle of the Ohm group: Ohm -> Cont -> Diode -> Ohm.
const fn res_index(f: Func) -> u8 {
    match f {
        Func::Cont => 1,
        Func::Diode => 2,
        _ => 0,
    }
}

/// Input the chip reports (frame function code).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    MilliV,
    V,
    A,
    MilliA,
    MicroA,
    Res,
    Cap,
}

impl Input {
    /// The low input of voltage / current (pattern 1 / 3). RANGE is refused on mV and mA (one range
    /// only), not on uA: see `range_plan`, pinned in `tests.rs`.
    pub const fn is_low(self) -> bool {
        matches!(self, Input::MilliV | Input::MilliA | Input::MicroA)
    }
}

/// Display units; 0 = no measurement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Unit {
    None = 0,
    Ohm = 1,
    KOhm = 2,
    MOhm = 3,
    MicroA = 4,
    MilliA = 5,
    A = 6,
    PicoF = 7,
    NanoF = 8,
    MicroF = 9,
    MilliF = 10,
    MicroV = 11,
    MilliV = 12,
    V = 13,
}

impl Unit {
    /// The unit as the screen writes it: ohm sign and micro sign (U+03BC).
    pub const fn text(self) -> &'static str {
        match self {
            Unit::None => "E",
            Unit::Ohm => "Ω",
            Unit::KOhm => "kΩ",
            Unit::MOhm => "MΩ",
            Unit::MicroA => "μA",
            Unit::MilliA => "mA",
            Unit::A => "A",
            Unit::PicoF => "pF",
            Unit::NanoF => "nF",
            Unit::MicroF => "μF",
            Unit::MilliF => "mF",
            Unit::MicroV => "μV",
            Unit::MilliV => "mV",
            Unit::V => "V",
        }
    }

    /// Decimal exponent of the unit against its base (V, A, ohm, F); None = no unit.
    pub const fn exp10(self) -> Option<i32> {
        match self {
            Unit::None => None,
            Unit::Ohm | Unit::A | Unit::V => Some(0),
            Unit::KOhm => Some(3),
            Unit::MOhm => Some(6),
            Unit::MicroA | Unit::MicroF | Unit::MicroV => Some(-6),
            Unit::MilliA | Unit::MilliF | Unit::MilliV => Some(-3),
            Unit::PicoF => Some(-12),
            Unit::NanoF => Some(-9),
        }
    }
}

// -------------------------------------------------------------------------------------------------
// frames

/// Payload bytes the decoder reads (b1..b7).
pub const PAYLOAD_MIN: usize = 7;
/// Longest payload kept; longer = dropped, resync on the next "f ".
pub const PAYLOAD_MAX: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Payload {
    bytes: [u8; PAYLOAD_MAX],
    len: u8,
}

impl Payload {
    pub fn bytes(&self) -> &[u8] {
        &self.bytes[..self.len as usize]
    }
}

/// Byte-wise frame reader: a frame starts at "f " outside a frame and ends at "\r\n"; a "\r\n"
/// inside the first PAYLOAD_MIN payload bytes is data (count bytes can hold 0x0D 0x0A). Inside a
/// frame "f " is data too: after a lost "\r\n" the start of the next frame is swallowed until the
/// buffer overflows and the reader looks for "f " again. Bytes outside a frame are dropped.
#[derive(Clone, Debug, Default)]
pub struct Reader {
    prev: u8,
    in_frame: bool,
    buf: [u8; PAYLOAD_MAX + 1],
    len: usize,
}

impl Reader {
    pub const fn new() -> Self {
        Reader { prev: 0, in_frame: false, buf: [0; PAYLOAD_MAX + 1], len: 0 }
    }

    /// Takes one received byte; returns the payload of the frame it ends.
    pub fn push(&mut self, b: u8) -> Option<Payload> {
        let prev = core::mem::replace(&mut self.prev, b);
        if self.in_frame {
            if prev == b'\r' && b == b'\n' && self.len > PAYLOAD_MIN {
                // buf holds the payload + the '\r'
                self.in_frame = false;
                let n = self.len - 1;
                let mut p = Payload { bytes: [0; PAYLOAD_MAX], len: n as u8 };
                p.bytes[..n].copy_from_slice(&self.buf[..n]);
                return Some(p);
            }
            if self.len < self.buf.len() {
                self.buf[self.len] = b;
                self.len += 1;
                return None;
            }
            // overflow: drop the frame, treat this byte as outside a frame
            self.in_frame = false;
        }
        if prev == b'f' && b == b' ' {
            self.in_frame = true;
            self.len = 0;
            // a following "\r\n" must not pair with this ' '
            self.prev = 0;
        }
        None
    }
}

// --------------------------------------------------------------------------------- decode

/// One decoded frame. Value = (negative ? -1 : 1) * count / 10^exp in `unit`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reading {
    /// frame function code (b1 high nibble).
    pub code: u8,
    /// frame range (b1 low nibble).
    pub range: u8,
    pub func: Option<Func>,
    pub input: Option<Input>,
    pub unit: Unit,
    pub count: u16,
    /// 1..=4 (b4 bit 3 -> 4, bit 4 -> 3, bit 5 -> 2, else 1).
    pub exp: u8,
    pub negative: bool,
    /// auto range (b6 bit 5; capacitance is always auto).
    pub auto: bool,
    /// REL active (b7 bit 6).
    pub rel: bool,
}

const fn bit(b: u8, n: u8) -> bool {
    b & (1 << n) != 0
}

/// The function and unit of a resistance frame (code 0xB) from b1, b4, b6 and b7.
#[inline(always)]
fn res_func_unit(b1: u8, b4: u8, b6: u8, b7: u8) -> (Func, Unit) {
    let func = if bit(b7, 1) {
        Func::Diode
    } else if bit(b7, 3) {
        Func::Cont
    } else {
        Func::Ohm
    };
    // The last matching bit wins; the MOhm/kOhm bits count only inside the b7 bit4|bit3 block and
    // the uV/mV bits only inside the diode block (b4 bit1 is set in plain Ohm frames of this chip:
    // read at top level they would show '83.43 mV' on the 2kOhm range).
    let mut unit = Unit::None;
    if bit(b7, 4) || bit(b7, 3) {
        unit = Unit::Ohm;
        if bit(b7, 2) {
            unit = Unit::MOhm;
        }
        if bit(b7, 0) {
            unit = Unit::KOhm;
        }
    }
    if bit(b7, 1) {
        unit = Unit::V;
        if bit(b6, 6) {
            unit = Unit::MicroV;
        }
        if bit(b4, 1) {
            unit = Unit::MilliV;
        }
    }
    // This device's chip sends b7 = 0 in Ohm, so no bit selects a unit: the unit follows the range
    // (names 200Ohm | 2k 20k 200k | 2M 20M 100M).
    if func == Func::Ohm && unit == Unit::None {
        unit = match b1 & 0x0F {
            0 => Unit::Ohm,
            1..=3 => Unit::KOhm,
            4..=6 => Unit::MOhm,
            _ => Unit::None,
        };
    }
    (func, unit)
}

/// The unit of a capacitance frame (code 0xE) from b6 and b7: the last matching bit wins.
#[inline(always)]
fn cap_unit(b6: u8, b7: u8) -> Unit {
    let mut unit = Unit::None;
    if bit(b7, 7) {
        unit = Unit::MilliF;
    }
    if bit(b6, 7) {
        unit = Unit::NanoF;
    }
    if bit(b6, 6) {
        unit = Unit::MicroF;
    }
    unit
}

/// Decodes payload b1..b7. None for a payload shorter than PAYLOAD_MIN. Codes without a function
/// (0xC, unknown) give func/input None, a V / A frame without the b5 AC/DC bit func None
/// (`Reading::measuring`); a unit no bit selects is Unit::None.
pub fn decode(p: &[u8]) -> Option<Reading> {
    if p.len() < PAYLOAD_MIN {
        return None;
    }
    let (b1, b4, b5, b6, b7) = (p[0], p[3], p[4], p[5], p[6]);
    let code = b1 >> 4;
    let exp = if bit(b4, 3) {
        4
    } else if bit(b4, 4) {
        3
    } else if bit(b4, 5) {
        2
    } else {
        1
    };
    let ac_dc = |ac: Func, dc: Func| {
        if bit(b5, 0) {
            Some(dc)
        } else if bit(b5, 1) {
            Some(ac)
        } else {
            None
        }
    };
    let (func, input, unit) = match code {
        1 | 3 => (
            ac_dc(Func::Acv, Func::Dcv),
            Some(if code == 3 { Input::V } else { Input::MilliV }),
            if bit(b4, 1) { Unit::MilliV } else { Unit::V },
        ),
        5 => (ac_dc(Func::Aca, Func::Dca), Some(Input::A), Unit::A),
        7 => (ac_dc(Func::Aca, Func::Dca), Some(Input::MilliA), Unit::MilliA),
        9 => (ac_dc(Func::Aca, Func::Dca), Some(Input::MicroA), Unit::MicroA),
        0xB => {
            let (func, unit) = res_func_unit(b1, b4, b6, b7);
            (Some(func), Some(Input::Res), unit)
        }
        0xE => (Some(Func::Cap), Some(Input::Cap), cap_unit(b6, b7)),
        _ => (None, None, Unit::None),
    };
    Some(Reading {
        code,
        range: b1 & 0xF,
        func,
        input,
        unit,
        count: u16::from_be_bytes([p[1], p[2]]),
        exp,
        negative: bit(b4, 0),
        auto: bit(b6, 5) || code == 0xE,
        rel: bit(b7, 6),
    })
}

/// Frame count the chip sends for an overload (b2 b3 = ff ff; `Reading::overload`).
pub const OVERLOAD_COUNT: u16 = 0xFFFF;

impl Reading {
    /// The frame measures: it names a function. A V / A frame needs the b5 AC or DC bit (a frame
    /// without one, e.g. the start state 30 00 00 00 00 20 00, is no reading; no rule reads it as
    /// open leads).
    pub fn measuring(&self) -> bool {
        self.func.is_some()
    }

    /// Auto action: on the mV / mA input the chip's range 0 is left with one RANGE press +
    /// KICK_WAIT_MS.
    pub fn range_kick(&self) -> bool {
        (self.code == 1 || self.code == 7) && self.range == 0
    }

    /// The reading on a model whose highest capacitance range is `top`: where that is 2 mF, a frame
    /// of the chip's 20 mF range (7) is an overload of the 2 mF range.
    fn within(self, top: CapTop) -> Reading {
        if top == CapTop::Mf2 && self.func == Some(Func::Cap) && self.range > 6 {
            return Reading { range: 6, count: OVERLOAD_COUNT, ..self };
        }
        self
    }

    /// Range name index: mV / mA input -> 0, A input -> 2 (10A), else the frame range.
    pub fn range_index(&self) -> u8 {
        match self.code {
            1 | 7 => 0,
            5 => 2,
            _ => self.range,
        }
    }

    /// |value| > limit, exact: count > limit * 10^exp.
    fn above(&self, limit: u32) -> bool {
        u32::from(self.count) > limit * 10u32.pow(u32::from(self.exp))
    }

    /// |value| > limit_milli / 1000, exact.
    fn above_milli(&self, limit_milli: u32) -> bool {
        u32::from(self.count) * 1000 > limit_milli * 10u32.pow(u32::from(self.exp))
    }
    /// Ohm full scale of the frame range in its unit, x1000 (range 6 = the 110 MOhm limit).
    fn ohm_full_scale_milli(&self) -> Option<u32> {
        const FS: [u32; 7] = [200_000, 2_000, 20_000, 200_000, 2_000, 20_000, 110_000];
        FS.get(self.range as usize).copied()
    }
    /// Overload (shown "OL"): ACV 750 V, DCV 1000 V, Ohm 110 MOhm, current 11 A are the limits
    /// above which it is shown; plus an own rule: Ohm above the full scale of the frame range
    /// (8343 / exp 2 on the 2 kOhm range = 83.43 kOhm).
    /// With open leads the chip sends count 0xFFFF in all 7 Ohm ranges.
    pub fn overload(&self) -> bool {
        // The chip's own overload marker: count 0xFFFF (b2 b3 = ff ff; device frame b0 ff ff in
        // continuity / diode with open leads, menu walk). It is OL in every function. The chip
        // counts to about 20000 in AC V, so the limits below still apply.
        if self.count == OVERLOAD_COUNT {
            return true;
        }
        match (self.func, self.unit) {
            (Some(Func::Acv), Unit::V) => self.above(750),
            (Some(Func::Dcv), Unit::V) => self.above(1000),
            (Some(Func::Ohm), Unit::Ohm | Unit::KOhm | Unit::MOhm) => {
                self.ohm_full_scale_milli().is_some_and(|fs| self.above_milli(fs))
            }
            (Some(Func::Aca | Func::Dca), Unit::A) => self.above(11),
            _ => false,
        }
    }

    /// Chip state the planner starts from.
    pub fn state(&self) -> Option<State> {
        Some(State { func: self.func?, input: self.input? })
    }
}

/// Range names per function as the screen writes them (ohm sign, micro sign U+03BC); "" past the
/// end and for diode / continuity.
pub fn range_name(func: Func, index: u8) -> &'static str {
    const ACV: [&str; 5] = ["200mV", "2V", "20V", "200V", "750V"];
    const DCV: [&str; 5] = ["200mV", "2V", "20V", "200V", "1000V"];
    const AMP: [&str; 3] = ["200mA", "2A", "10A"];
    const OHM: [&str; 7] = ["200Ω", "2kΩ", "20kΩ", "200kΩ", "2MΩ", "20MΩ", "100MΩ"];
    const CAP: [&str; 8] = ["20nF", "20nF", "200nF", "2μF", "20μF", "200μF", "2mF", "20mF"];
    let t: &[&str] = match func {
        Func::Acv => &ACV,
        Func::Dcv => &DCV,
        Func::Aca | Func::Dca => &AMP,
        Func::Ohm => &OHM,
        Func::Cap => &CAP,
        Func::Diode | Func::Cont => &[],
    };
    t.get(index as usize).copied().unwrap_or("")
}

// -------------------------------------------------------------------------------------------------
// plans

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// DMM power (aux bit 0).
    Power(bool),
    Pattern(Pattern),
    /// One tx byte: a chip key (`ChipKey::step`) or the mode byte `TX_MODE`.
    Tx(u8),
    WaitMs(u16),
}

/// Steps of a plan. One plan has at most 8 steps (`leave_plan`), but `Plan::then` joins those of
/// several `:DMM` sets, so 12 are kept; every step added to the limit grows each inline `Plan`
/// copy.
pub const PLAN_MAX: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    steps: [Step; PLAN_MAX],
    len: u8,
}

impl Default for Plan {
    fn default() -> Self {
        Self::new()
    }
}

impl Plan {
    pub const fn new() -> Self {
        Plan { steps: [Step::WaitMs(0); PLAN_MAX], len: 0 }
    }
    pub fn steps(&self) -> &[Step] {
        &self.steps[..self.len as usize]
    }
    fn push(&mut self, s: Step) {
        self.steps[self.len as usize] = s;
        self.len += 1;
    }
    /// An action, STEP_GAP_MS after the previous one unless a wait precedes it.
    fn act(&mut self, s: Step) {
        if !matches!(self.steps().last(), None | Some(Step::WaitMs(_))) {
            self.push(Step::WaitMs(STEP_GAP_MS));
        }
        self.push(s);
    }
    /// The steps of `next` behind these; None = no room for them.
    fn then(mut self, next: &Plan) -> Option<Plan> {
        let gap = !matches!(self.steps().last(), None | Some(Step::WaitMs(_)));
        if self.steps().len() + usize::from(gap) + next.steps().len() > PLAN_MAX {
            return None;
        }
        for (k, &s) in next.steps().iter().enumerate() {
            if k == 0 { self.act(s) } else { self.push(s) }
        }
        Some(self)
    }
    fn key(k: ChipKey) -> Self {
        let mut p = Plan::new();
        p.act(k.step());
        p
    }
}

/// DMM entry plan: DMM power on, 500 ms, TX_MODE, pattern 0 (DCV). It runs on every entry: the DMM
/// key, the SCPI mode select, boot with DMM mode restored and an FPGA reload in DMM mode. No 0xCC
/// start: with a 0xCC entry the chip stays in the zero-frame state, power cycle + pattern 0 without
/// it measures DCV.
pub fn mode_plan() -> Plan {
    let mut p = Plan::new();
    p.push(Step::Power(true));
    p.push(Step::WaitMs(POWER_MS));
    p.push(Step::Tx(TX_MODE));
    p.act(Step::Pattern(Pattern::V));
    p
}

/// DMM leave plan: the V input at once (the high-impedance path, whatever the leads are on), the
/// chip off after LEAVE_HOLD_MS. The wait at the end is the off time an entry keeps to.
pub fn leave_plan() -> Plan {
    let mut p = Plan::new();
    p.push(Step::Pattern(Pattern::V));
    for _ in 0..LEAVE_HOLD_MS / u32::from(HOLD_STEP_MS) {
        p.push(Step::WaitMs(HOLD_STEP_MS));
    }
    p.push(Step::Power(false));
    p.push(Step::WaitMs(POWER_OFF_MS));
    p
}

/// Chip function + input as the last frame reported it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct State {
    pub func: Func,
    pub input: Input,
}

impl State {
    /// The function group of the state.
    pub const fn group(self) -> Group {
        self.func.group()
    }
}

/// What the user selects: a function and, for voltage / current, the low input (mV / mA).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    pub func: Func,
    pub low: bool,
}

impl Target {
    /// The chip state `plan_to(cur, self)` ends in; the low current input stays the one it is on.
    pub fn reached_from(self, cur: Option<State>) -> State {
        let group = self.func.group();
        let stays = cur.filter(|c| c.group() == group && c.input.is_low() == self.low);
        let input = stays.map_or(
            match (group, self.low) {
                (Group::Volt, false) => Input::V,
                (Group::Volt, true) => Input::MilliV,
                (Group::Curr, false) => Input::A,
                (Group::Curr, true) => Input::MilliA,
                (Group::Res, _) => Input::Res,
                (Group::Cap, _) => Input::Cap,
            },
            |c| c.input,
        );
        State { func: self.func, input }
    }
}

/// Steps from `cur` (None = unknown, e.g. right after start) to `t`: a pattern only when the input
/// path changes, then SELECT presses along the group cycle.
pub fn plan_to(cur: Option<State>, t: Target) -> Plan {
    let mut p = Plan::new();
    let group = t.func.group();
    let same_group = cur.filter(|c| c.func.group() == group);
    match group {
        Group::Volt | Group::Curr => {
            let same_input = same_group.filter(|c| c.input.is_low() == t.low);
            let ac_now = match same_input {
                Some(c) => c.func.is_ac(),
                None => {
                    let pat = match (group, t.low) {
                        (Group::Volt, false) => Pattern::V,
                        (Group::Volt, true) => Pattern::MilliV,
                        (_, false) => Pattern::A,
                        (_, true) => Pattern::MilliA,
                    };
                    p.act(Step::Pattern(pat));
                    false
                }
            };
            if ac_now != t.func.is_ac() {
                p.act(ChipKey::Select.step());
            }
        }
        Group::Res => {
            let mut at = match same_group {
                Some(c) => res_index(c.func),
                None => {
                    p.act(Step::Pattern(Pattern::Ohm));
                    0
                }
            };
            while at != res_index(t.func) {
                p.act(ChipKey::Select.step());
                at = (at + 1) % 3;
            }
        }
        Group::Cap => {
            if same_group.is_none() {
                p.act(Step::Pattern(Pattern::Cap));
            }
        }
    }
    p
}

/// F-key menu: F1 DCV <-> ACV, F2 DCA <-> ACA, F3 high <-> low input in voltage / current, F4 Ohm
/// -> Cont -> Diode -> Cap -> Ohm. None = the key does nothing in this state.
pub fn fkey_target(fkey: u8, cur: Option<State>) -> Option<Target> {
    let low = cur.is_some_and(|c| c.input.is_low());
    let group = cur.map(State::group);
    let flip =
        |c: State, dc: Func, ac: Func| Target { func: if c.func == dc { ac } else { dc }, low };
    match (fkey, cur) {
        (1, Some(c)) if group == Some(Group::Volt) => Some(flip(c, Func::Dcv, Func::Acv)),
        (1, _) => Some(Target { func: Func::Dcv, low: false }),
        (2, Some(c)) if group == Some(Group::Curr) => Some(flip(c, Func::Dca, Func::Aca)),
        (2, _) => Some(Target { func: Func::Dca, low: false }),
        (3, Some(c)) if matches!(group, Some(Group::Volt | Group::Curr)) => {
            Some(Target { func: c.func, low: !low })
        }
        (4, _) => Some(Target {
            func: match cur.map(|c| c.func) {
                Some(Func::Ohm) => Func::Cont,
                Some(Func::Cont) => Func::Diode,
                Some(Func::Diode) => Func::Cap,
                _ => Func::Ohm,
            },
            low: false,
        }),
        _ => None,
    }
}

/// RANGE (manual range step) is refused on the single-range mV / mA inputs; the uA code is allowed.
pub fn range_plan(cur: Option<State>) -> Option<Plan> {
    match cur {
        Some(State { input: Input::MilliV | Input::MilliA, .. }) => None,
        _ => Some(Plan::key(ChipKey::Range)),
    }
}

/// AUTO range, AUTO_WAIT_MS before further keys.
pub fn auto_plan() -> Plan {
    let mut p = Plan::key(ChipKey::Auto);
    p.push(Step::WaitMs(AUTO_WAIT_MS));
    p
}

/// REL toggle: refused on AC and while the display is held.
pub fn rel_plan(cur: Option<State>, held: bool) -> Option<Plan> {
    match cur {
        Some(c) if c.func.is_ac() => None,
        _ if held => None,
        _ => Some(Plan::key(ChipKey::Rel)),
    }
}

/// The automatic RANGE press of `Reading::range_kick`.
pub fn kick_plan() -> Plan {
    let mut p = Plan::key(ChipKey::Range);
    p.push(Step::WaitMs(KICK_WAIT_MS));
    p
}
