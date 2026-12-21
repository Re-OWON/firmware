//! Multimeter (DMM) chip model of the HDS307S app; host-testable, `no_std`. Main items: `Reader` + `decode` (rx frames
//! -> `Reading`), `Func` / `Unit` / `Input` / `range_name` (what the screen shows), `mode_plan` /
//! `plan_to` (step lists of tx bytes and switch patterns that reach a target state), `lines` (switch pin levels).
//! The firmware driver (fw/src/dmm_link.rs) owns the USART, the pins and the timing; the session (`Session`: link state, frames,
//! hold, SCPI range goal) is `session`; the screen (ui `dmm_screen`) draws it.
//! Contract = the stock firmware's behaviour, `docs/29-dmm` 'Contract rows' C1-C10 (cited below as C1..C10).
//! Host tests (cwd `mcu/`): `cargo test -p dmm --target x86_64-unknown-linux-gnu`.
//!
//! The DMM chip sits behind USART1 (9600 8N1). The app talks to it in three ways:
//! - power: FPGA aux register bit 0 (stock reg 0xAA), cycled 500 ms off / 500 ms on at start (C1);
//! - switch patterns 0-7: six MCU pins + aux bit 1 select the input path (V, mV, A, mA, Ohm group, cap) (C5);
//! - single tx bytes = the chip's own keys (SELECT, HOLD, REL, RANGE, AUTO) and 0xEE on every DMM mode key (C1, C4).
//!
//! The chip streams frames "f " + payload + "\r\n" (C2); 0xBB / 0xEE outside a frame answer only the stock 0xCC
//! start (<stock routine>), which the DMM key never sends (see `mode_plan`).
//! A pattern change resets the chip to the first function of the new input group (DC, Ohm); SELECT cycles inside the
//! group (C6). Plans below are step lists the driver executes with `STEP_GAP_MS` between actions.
#![cfg_attr(not(test), no_std)]

/// USART1 baud rate (8N1; C1).
pub const BAUD: u32 = 9600;
/// tx: the stock special start <stock routine> (power cycle, pattern 5, 0xCC, then a progress bar until 0xBB / 0xEE).
/// Stock sends it only from a menu soft key (<stock routine> argument 0) and an SCPI handler (<stock routine>), never from
/// the DMM key or at boot; HYPOTHESIS: a chip calibration / self-test mode (unit > 60 s of zero frames
/// `30 00 00 00 00 20 00`, then `30 ee ..`, no 0xBB). Our app does not send it (console `DMMTX CC` only).
pub const TX_START: u8 = 0xCC;
/// tx: the byte the stock DMM mode entry / leave <stock routine>(1) sends after the 500 ms power wait (`mode_plan`, C1).
/// HYPOTHESIS: the chip's "normal measuring" command (it also cancels a pending 0xCC start in the stock app).
pub const TX_MODE: u8 = 0xEE;
/// rx outside a frame: start ok.
pub const RX_START_OK: u8 = 0xBB;
/// rx outside a frame: start failed (stock shows message 0xC).
pub const RX_START_FAIL: u8 = 0xEE;
/// Gap between two actions of a plan (stock 50 ms everywhere; C4).
pub const STEP_GAP_MS: u16 = 50;
/// Wait after AUTO before more keys (stock 600 ms; C4).
pub const AUTO_WAIT_MS: u16 = 600;
/// Wait after the automatic RANGE press on the mV / mA input at range 0 (stock 500 ms; `Reading::range_kick`).
pub const KICK_WAIT_MS: u16 = 500;
/// Power off / on time at start (stock 500 ms each; C1).
pub const POWER_MS: u16 = 500;
/// Stock DMM refresh: one frame consumed every 100 ms.
pub const POLL_MS: u16 = 100;

/// Chip keys = tx byte values (C4). Byte 1 = HOLD is a HYPOTHESIS for the name (stock Run/Stop sends it; the shown hold
/// is local); bytes 4 and 5 are unused by the stock app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ChipKey {
    Select = 0,
    Hold = 1,
    Rel = 2,
    Range = 3,
    Auto = 6,
}

/// Switch patterns of the inputs (C5); 4 and 7 exist in the table but no stock path uses them.
pub const PAT_V: u8 = 0;
pub const PAT_MV: u8 = 1;
pub const PAT_A: u8 = 2;
pub const PAT_MA: u8 = 3;
pub const PAT_OHM: u8 = 5;
pub const PAT_CAP: u8 = 6;

/// Stock setter arguments per pattern (docs/29-dmm 'Switch lines'), columns PB7 PB6 PD6 PB5 AUX PB8 PD3.
const PATTERN_ARGS: [[u8; 7]; 8] = [
    [0, 0, 1, 1, 0, 1, 0],
    [0, 0, 0, 1, 1, 0, 0],
    [0, 1, 0, 1, 0, 1, 0],
    [0, 1, 1, 1, 0, 1, 1],
    [1, 0, 0, 1, 0, 1, 1],
    [1, 0, 1, 1, 1, 1, 0],
    [1, 1, 1, 0, 1, 1, 0],
    [1, 1, 0, 0, 1, 1, 0],
];

/// Pin levels of one switch pattern (true = high). The stock setters for PB7, PB6, PD6 and PB5 drive the pin low for
/// argument 1; PB8 and PD3 high for 1; AUX = FPGA aux register bit 1 (bit 0 = DMM power stays 1).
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

/// Pin levels of pattern `n` (0..=7).
pub const fn lines(n: u8) -> Lines {
    let a = PATTERN_ARGS[n as usize];
    Lines {
        pb7: a[0] == 0,
        pb6: a[1] == 0,
        pd6: a[2] == 0,
        pb5: a[3] == 0,
        aux_bit1: a[4] == 1,
        pb8: a[5] == 1,
        pd3: a[6] == 1,
    }
}

/// Measurement functions; discriminants = stock func_type (C3).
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

/// Position in the chip's SELECT cycle of the Ohm group: Ohm -> Cont -> Diode -> Ohm (C6).
const fn res_index(f: Func) -> u8 {
    match f {
        Func::Cont => 1,
        Func::Diode => 2,
        _ => 0,
    }
}

/// Input the chip reports (frame function code, C2/C3).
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
    /// The low input of voltage / current (pattern 1 / 3): one range only, RANGE refused (C7).
    pub const fn is_low(self) -> bool {
        matches!(self, Input::MilliV | Input::MilliA | Input::MicroA)
    }
}

/// Display units; discriminants = stock unit index (strings 0x08047690; 0 = "E" = no measurement).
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
    pub const fn text(self) -> &'static str {
        match self {
            Unit::None => "E",
            Unit::Ohm => "Ω",
            Unit::KOhm => "kΩ",
            Unit::MOhm => "MΩ",
            Unit::MicroA => "uA",
            Unit::MilliA => "mA",
            Unit::A => "A",
            Unit::PicoF => "pF",
            Unit::NanoF => "nF",
            Unit::MicroF => "uF",
            Unit::MilliF => "mF",
            Unit::MicroV => "uV",
            Unit::MilliV => "mV",
            Unit::V => "V",
        }
    }
}

// ------------------------------------------------------------------------------------------------- frames (C2)

/// Payload bytes the decoder reads (b1..b7).
pub const PAYLOAD_MIN: usize = 7;
/// Longest payload kept (the stock slot holds 13 bytes incl. the '\r'); longer = dropped, resync on the next "f ".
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// 0xBB (true) / 0xEE (false) outside a frame: answer to TX_START.
    Start(bool),
    Frame(Payload),
}

/// Byte-wise frame reader. Unlike the stock 2-byte window (even alignment only) it matches "f " and "\r\n" at any
/// position; a "\r\n" inside the first PAYLOAD_MIN payload bytes is data (count bytes can hold 0x0D 0x0A).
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

    pub fn push(&mut self, b: u8) -> Option<Event> {
        let prev = core::mem::replace(&mut self.prev, b);
        if self.in_frame {
            if prev == b'\r' && b == b'\n' && self.len > PAYLOAD_MIN {
                // buf holds the payload + the '\r'
                self.in_frame = false;
                let n = self.len - 1;
                let mut p = Payload { bytes: [0; PAYLOAD_MAX], len: n as u8 };
                p.bytes[..n].copy_from_slice(&self.buf[..n]);
                return Some(Event::Frame(p));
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
            return None;
        }
        match b {
            RX_START_OK => Some(Event::Start(true)),
            RX_START_FAIL => Some(Event::Start(false)),
            _ => None,
        }
    }
}

// ------------------------------------------------------------------------------------------------- decode (C2, C3)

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

/// Decodes payload b1..b7 (stock decoder, docs/29-dmm 'Frame decode'). None for a payload shorter than PAYLOAD_MIN. Codes without a function
/// (0xC, unknown) give func/input None, a V / A frame without the b5 AC/DC bit func None (`Reading::measuring`); a unit no bit selects is Unit::None (the stock keeps the previous one).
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
            let func = if bit(b7, 1) {
                Func::Diode
            } else if bit(b7, 3) {
                Func::Cont
            } else {
                Func::Ohm
            };
            // stock order, the last matching bit wins; the MOhm/kOhm bits count only inside the
            // b7 bit4|bit3 block and the uV/mV bits only inside the diode block (b4 bit1 is set in plain Ohm frames
            // of this chip: measured on the device, '83.43 mV' on the 2kOhm range when it was read at top level).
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
            // This device's chip sends b7 = 0 in Ohm (measured; the stock firmware then keeps the previous
            // unit = stale): the unit follows the range (C8 names 200Ohm | 2k 20k 200k | 2M 20M 100M).
            if func == Func::Ohm && unit == Unit::None {
                unit = match b1 & 0x0F {
                    0 => Unit::Ohm,
                    1..=3 => Unit::KOhm,
                    4..=6 => Unit::MOhm,
                    _ => Unit::None,
                };
            }
            (Some(func), Some(Input::Res), unit)
        }
        0xE => {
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
            (Some(Func::Cap), Some(Input::Cap), unit)
        }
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

/// Model variant from the *IDN model string (stock app 0x08016ea8 / 0x08016dd8): 'U' = 2400-count range names,
/// 'E' = the 20 mF capacitance range is valid. HDS307S: neither.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Variant {
    pub count2400: bool,
    pub cap_20mf: bool,
}

impl Variant {
    pub fn from_model(model: &str) -> Self {
        Variant { count2400: model.contains('U'), cap_20mf: model.contains('E') }
    }
}

impl Reading {
    /// The frame measures: it names a function. A V / A frame needs the b5 AC or DC bit (8.5-DMM Fable a frame
    /// without one, e.g. the start state 30 00 00 00 00 20 00, is no reading; no rule reads it as open leads).
    pub fn measuring(&self) -> bool {
        self.func.is_some()
    }

    /// Stock auto action: on the mV / mA input the chip's range 0 is left with one RANGE press + KICK_WAIT_MS.
    pub fn range_kick(&self) -> bool {
        (self.code == 1 || self.code == 7) && self.range == 0
    }

    /// Range name index (stock app variable 0x200003c8): mV / mA input -> 0, A input -> 2 (10A), else the frame range; cap capped
    /// at 6 (2mF) without the 20 mF variant.
    pub fn range_index(&self, v: Variant) -> u8 {
        match self.code {
            1 | 7 => 0,
            5 => 2,
            _ if self.func == Some(Func::Cap) && !v.cap_20mf && self.range > 6 => 6,
            _ => self.range,
        }
    }

    /// |value| > limit, exact: count > limit * 10^exp.
    fn above(&self, limit: u32) -> bool {
        self.count as u64 > limit as u64 * 10u64.pow(self.exp as u32)
    }

    /// |value| > limit_milli / 1000, exact.
    fn above_milli(&self, limit_milli: u32) -> bool {
        self.count as u64 * 1000 > limit_milli as u64 * 10u64.pow(self.exp as u32)
    }
    /// Ohm full scale of the frame range in its unit, x1000 (C8 names; range 6 = the stock 110 MOhm limit).
    fn ohm_full_scale_milli(&self, v: Variant) -> Option<u32> {
        const FS: [u32; 7] = [200_000, 2_000, 20_000, 200_000, 2_000, 20_000, 110_000];
        const FS_U: [u32; 7] = [240_000, 2_400, 24_000, 240_000, 2_400, 24_000, 110_000];
        let t = if v.count2400 { &FS_U } else { &FS };
        t.get(self.range as usize).copied()
    }
    /// Overload (shown "OL"; C10): the stock formatter's limits ACV > 750 V (760 V 2400-count), DCV > 1000 V,
    /// Ohm > 110 MOhm, current > 11 A, capacitance at range 7 without the 20 mF variant; plus (own rule,
    /// HYPOTHESIS for this chip's open-lead frames) Ohm above the full scale of the frame range (measured on the
    /// device: 8343 / exp 2 on the 2 kOhm range = 83.43 kOhm).
    pub fn overload(&self, v: Variant) -> bool {
        // The chip's own overload marker: count 0xFFFF (b2 b3 = ff ff; device frame b0 ff ff in continuity / diode with
        // open leads, menu walk). No range of a 2000 / 2400-count chip reaches it, so it is OL in every function.
        if self.count == OVERLOAD_COUNT {
            return true;
        }
        match (self.func, self.unit) {
            (Some(Func::Acv), Unit::V) => self.above(if v.count2400 { 760 } else { 750 }),
            (Some(Func::Dcv), Unit::V) => self.above(1000),
            (Some(Func::Ohm), Unit::MOhm) if self.above(110) => true,
            (Some(Func::Ohm), Unit::Ohm | Unit::KOhm | Unit::MOhm) => {
                self.ohm_full_scale_milli(v).is_some_and(|fs| self.above_milli(fs))
            }
            (Some(Func::Aca | Func::Dca), Unit::A) => self.above(11),
            (Some(Func::Cap), _) => self.range == 7 && !v.cap_20mf,
            _ => false,
        }
    }

    /// Chip state the planner starts from.
    pub fn state(&self) -> Option<State> {
        Some(State { func: self.func?, input: self.input? })
    }
}

/// Range names (stock query tables 0x080484c0..0x080485ac); "" past the end and for diode / continuity.
pub fn range_name(func: Func, index: u8, v: Variant) -> &'static str {
    const ACV: [&str; 5] = ["200mV", "2V", "20V", "200V", "750V"];
    const ACV_U: [&str; 5] = ["240mV", "2.4V", "24V", "240V", "750V"];
    const DCV: [&str; 5] = ["200mV", "2V", "20V", "200V", "1000V"];
    const DCV_U: [&str; 5] = ["240mV", "2.4V", "24V", "240V", "1000V"];
    const AMP: [&str; 3] = ["200mA", "2A", "10A"];
    const AMP_U: [&str; 3] = ["240mA", "2.4A", "10A"];
    const OHM: [&str; 7] = ["200Ω", "2kΩ", "20kΩ", "200kΩ", "2MΩ", "20MΩ", "100MΩ"];
    const OHM_U: [&str; 7] = ["240Ω", "2.4kΩ", "24kΩ", "240kΩ", "2.4MΩ", "24MΩ", "100MΩ"];
    const CAP: [&str; 8] = ["20nF", "20nF", "200nF", "2uF", "20uF", "200uF", "2mF", "20mF"];
    let t: &[&str] = match (func, v.count2400) {
        (Func::Acv, false) => &ACV,
        (Func::Acv, true) => &ACV_U,
        (Func::Dcv, false) => &DCV,
        (Func::Dcv, true) => &DCV_U,
        (Func::Aca | Func::Dca, false) => &AMP,
        (Func::Aca | Func::Dca, true) => &AMP_U,
        (Func::Ohm, false) => &OHM,
        (Func::Ohm, true) => &OHM_U,
        (Func::Cap, _) => &CAP,
        (Func::Diode | Func::Cont, _) => &[],
    };
    t.get(index as usize).copied().unwrap_or("")
}

// ------------------------------------------------------------------------------------------------- plans (C4-C7)

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// DMM power (aux bit 0).
    Power(bool),
    Pattern(u8),
    Key(ChipKey),
    Tx(u8),
    WaitMs(u16),
}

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
    fn key(k: ChipKey) -> Self {
        let mut p = Plan::new();
        p.act(Step::Key(k));
        p
    }
}

/// DMM mode key plan (C1), stock <stock routine> with argument 1: pending-start flag 0, DMM power on, 500 ms, TX_MODE,
/// pattern 0 (DCV). Stock runs it on every DMM mode change: the DMM key (key handler case 5, <stock routine> toggles
/// the mode, then <stock routine>(1) while the 300 s chip hold timer <stock variable> is 0), the SCPI mode select
/// (<stock routine> argument 1) and boot with DMM mode restored (<stock routine>, after <stock routine> power off / on).
/// So entry and leave send the same bytes and no 0xCC (start: our 0xCC entry left the chip in the zero
/// state for > 60 s, unit dmmplan; power cycle + pattern 0 without 0xCC measured DCV in 5 s, dmmnocc).
/// The chip stays powered after the leave; stock powers it off outside DMM mode only after the hold timer
/// (<stock routine> from <stock routine>) - not modelled.
pub fn mode_plan() -> Plan {
    let mut p = Plan::new();
    p.push(Step::Power(true));
    p.push(Step::WaitMs(POWER_MS));
    p.push(Step::Tx(TX_MODE));
    p.act(Step::Pattern(PAT_V));
    p
}

/// Chip function + input as the last frame reported it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct State {
    pub func: Func,
    pub input: Input,
}

/// What the user selects: a function and, for voltage / current, the low input (mV / mA).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    pub func: Func,
    pub low: bool,
}

/// Steps from `cur` (None = unknown, e.g. right after start) to `t` (C5, C6): a pattern only when the input path
/// changes, then SELECT presses along the group cycle.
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
                        (Group::Volt, false) => PAT_V,
                        (Group::Volt, true) => PAT_MV,
                        (_, false) => PAT_A,
                        (_, true) => PAT_MA,
                    };
                    p.act(Step::Pattern(pat));
                    false
                }
            };
            if ac_now != t.func.is_ac() {
                p.act(Step::Key(ChipKey::Select));
            }
        }
        Group::Res => {
            let mut at = match same_group {
                Some(c) => res_index(c.func),
                None => {
                    p.act(Step::Pattern(PAT_OHM));
                    0
                }
            };
            while at != res_index(t.func) {
                p.act(Step::Key(ChipKey::Select));
                at = (at + 1) % 3;
            }
        }
        Group::Cap => {
            if same_group.is_none() {
                p.act(Step::Pattern(PAT_CAP));
            }
        }
    }
    p
}

/// Stock F-key menu (UX reference, docs/29-dmm 'Stock UX'): F1 DCV <-> ACV, F2 DCA <-> ACA, F3 high <-> low input in
/// voltage / current, F4 Ohm -> Cont -> Diode -> Cap -> Ohm. None = the key does nothing in this state.
pub fn fkey_target(fkey: u8, cur: Option<State>) -> Option<Target> {
    let group = cur.map(|c| c.func.group());
    let low = cur.map_or(false, |c| c.input.is_low());
    match fkey {
        1 => Some(match cur {
            Some(c) if group == Some(Group::Volt) => {
                Target { func: if c.func == Func::Dcv { Func::Acv } else { Func::Dcv }, low }
            }
            _ => Target { func: Func::Dcv, low: false },
        }),
        2 => Some(match cur {
            Some(c) if group == Some(Group::Curr) => {
                Target { func: if c.func == Func::Dca { Func::Aca } else { Func::Dca }, low }
            }
            _ => Target { func: Func::Dca, low: false },
        }),
        3 => match cur {
            Some(c) if matches!(group, Some(Group::Volt | Group::Curr)) => Some(Target { func: c.func, low: !low }),
            _ => None,
        },
        4 => Some(Target {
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

/// RANGE (manual range step) is refused on the single-range mV / mA inputs (C7; stock: the uA code is allowed).
pub fn range_plan(cur: Option<State>) -> Option<Plan> {
    match cur {
        Some(State { input: Input::MilliV | Input::MilliA, .. }) => None,
        _ => Some(Plan::key(ChipKey::Range)),
    }
}

/// AUTO range (C4), AUTO_WAIT_MS before further keys.
pub fn auto_plan() -> Plan {
    let mut p = Plan::key(ChipKey::Auto);
    p.push(Step::WaitMs(AUTO_WAIT_MS));
    p
}

/// REL toggle: refused on AC and while the display is held (C7).
pub fn rel_plan(cur: Option<State>, held: bool) -> Option<Plan> {
    match cur {
        Some(c) if c.func.is_ac() => None,
        _ if held => None,
        _ => Some(Plan::key(ChipKey::Rel)),
    }
}

/// Run/Stop: the shown hold is local (C9); the stock app also sends byte 1 every time.
pub fn hold_plan() -> Plan {
    Plan::key(ChipKey::Hold)
}

/// The automatic RANGE press of `Reading::range_kick`.
pub fn kick_plan() -> Plan {
    let mut p = Plan::key(ChipKey::Range);
    p.push(Step::WaitMs(KICK_WAIT_MS));
    p
}

pub mod session;
pub mod stats;
pub use stats::Stats;
pub use session::{Link, Meter, RangeGoal, Session, GOAL_PRESSES, GOAL_SETTLE_FRAMES, START_FAILED_NOTE};

#[cfg(test)]
mod tests;
#[cfg(test)]
mod session_tests;
