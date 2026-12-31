//! The text of an arbitrary-wave file as numbers: `Parser` takes the bytes of the file (state kept
//! across clusters) and yields the value of each line as a `Dec` (9 significant digits, decimal
//! exponent); `scaling` and `code` map the `Dec` values of a file to the sample codes 0..=FULL.
//! The line rules are in the `arb` module doc.
use scope_core::gen::FULL;
use scope_core::num::pow10;

/// Mantissa digits kept.
pub(crate) const DIGITS: u8 = 9;
const NORM: u32 = 100_000_000; // 10^(DIGITS-1)
/// Fixed-point digits of the scaling (|value| < 10^14: (v - min) x 16383 stays inside i64).
const FIXED_DIGITS: i32 = 14;

/// A parsed value: (-1)^neg x m x 10^e, m normalized to NORM..10 x NORM (0 = zero).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) struct Dec {
    m: u32,
    e: i16,
    neg: bool,
}

impl Dec {
    /// Zero.
    pub(crate) const ZERO: Dec = Dec { m: 0, e: 0, neg: false };

    fn new(mut m: u32, e: i32, neg: bool) -> Dec {
        if m == 0 {
            return Dec::default();
        }
        let mut e = e;
        while m < NORM {
            m *= 10;
            e -= 1;
        }
        Dec { m, e: e.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16, neg }
    }

    /// Signed order.
    pub(crate) fn less(&self, o: &Dec) -> bool {
        let sign = |d: &Dec| {
            if d.m == 0 {
                0
            } else if d.neg {
                -1
            } else {
                1
            }
        };
        let (a, b) = (sign(self), sign(o));
        if a != b || a == 0 {
            return a < b;
        }
        let mag_less = (self.e, self.m) < (o.e, o.m);
        let mag_more = (self.e, self.m) > (o.e, o.m);
        if a > 0 { mag_less } else { mag_more }
    }

    /// The value in units of 10^t (cut towards zero); |value| <= 10^(t + 14).
    fn fixed(&self, t: i32) -> i64 {
        if self.m == 0 {
            return 0;
        }
        let sh = i32::from(self.e) - t;
        // `scaling` takes t from the larger exponent, so sh <= FIXED_DIGITS - DIGITS = 5 for every
        // value of the file (m < 10^9, |mag| < 10^14); the `min` only keeps a value outside the
        // file in range. The number of values (more than 8192 too) is `Count`'s, not the scale's.
        debug_assert!(sh <= FIXED_DIGITS - i32::from(DIGITS));
        let mag = if sh >= 0 {
            i64::from(self.m) * pow10(sh.min(5) as u32) as i64
        } else if sh < -9 {
            0
        } else {
            i64::from(self.m / pow10((-sh) as u32) as u32)
        };
        if self.neg { -mag } else { mag }
    }
}

/// The scaling of a file with `min` < `max`: (unit exponent, min in units, max - min in units);
/// None = equal at the fixed-point resolution.
pub(crate) fn scaling(min: &Dec, max: &Dec) -> Option<(i32, i64, i64)> {
    let mag = |d: &Dec| if d.m == 0 { (i16::MIN, 0) } else { (d.e, d.m) };
    let big = if mag(min) > mag(max) { min } else { max };
    let t = i32::from(big.e) + i32::from(DIGITS) - FIXED_DIGITS;
    let lo = min.fixed(t);
    let den = max.fixed(t) - lo;
    (den > 0).then_some((t, lo, den))
}

/// The integer before the decimal point of a value with at most `DIGITS` digits there.
fn whole(v: &Dec) -> i64 {
    v.fixed(0)
}

/// Sample code 0..=FULL of `v` under `scaling`.
pub(crate) fn code(v: &Dec, (t, lo, den): (i32, i64, i64)) -> u16 {
    ((v.fixed(t) - lo).clamp(0, den) * i64::from(FULL) / den) as u16
}

/// Number state of the running field.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Num {
    /// The file start: a UTF8 byte order mark EF BB BF is ignored here (only here), anything else
    /// is `Lead`.
    Start,
    /// EF / EF BB of a byte order mark at the file start seen.
    Bom1,
    Bom2,
    /// Leading blanks.
    Lead,
    Sign,
    /// `.` without a digit before it.
    Dot,
    Int,
    Frac,
    /// `e` / `E` after the mantissa.
    ExpE,
    ExpSign,
    ExpDig,
    /// A number ended, the rest of the field is ignored.
    Done,
    /// The field does not start with a number.
    Not,
}

const NEG: u8 = 1;
const EXP_NEG: u8 = 2;
/// The line's first field did not start with a number: the line is skipped.
const SKIP: u8 = 4;
/// A later field of the line is running.
const LATER: u8 = 8;
/// `cand` holds the line's last numeric field.
const HAVE: u8 = 16;

/// Byte-by-byte parser of one line's fields, ended by `,` (state kept across clusters).
#[derive(Clone, Copy, Debug)]
struct Fields {
    m: u32,
    e: i16,
    exp: u16,
    digits: u8,
    num: Num,
    flags: u8,
    cand: Dec,
}

impl Fields {
    const fn new() -> Fields {
        Fields { m: 0, e: 0, exp: 0, digits: 0, num: Num::Start, flags: 0, cand: Dec::ZERO }
    }

    fn digit(&mut self, d: u8, frac: bool) {
        if self.m == 0 && d == 0 {
            if frac {
                self.e = self.e.saturating_sub(1);
            }
        } else if self.digits < DIGITS {
            self.m = self.m * 10 + u32::from(d);
            self.digits += 1;
            if frac {
                self.e = self.e.saturating_sub(1);
            }
        } else if !frac {
            self.e = self.e.saturating_add(1);
        }
    }

    /// The field ends (`,`, a blank before a number, line end, file end).
    fn field_end(&mut self) {
        let num = match self.num {
            Num::Int | Num::Frac | Num::ExpE | Num::ExpSign | Num::ExpDig | Num::Done => true,
            Num::Start | Num::Bom1 | Num::Bom2 | Num::Lead | Num::Sign | Num::Dot | Num::Not => {
                false
            }
        };
        if num {
            let exp =
                if matches!(self.num, Num::ExpE | Num::ExpSign) { 0 } else { i32::from(self.exp) };
            let exp = if self.flags & EXP_NEG != 0 { -exp } else { exp };
            self.cand = Dec::new(self.m, i32::from(self.e) + exp, self.flags & NEG != 0);
            self.flags |= HAVE;
        } else if self.flags & LATER == 0 {
            self.flags |= SKIP;
        }
        self.flags = (self.flags & (SKIP | HAVE)) | LATER;
        // the file start only is `Start`
        (self.m, self.e, self.exp, self.digits, self.num) = (0, 0, 0, 0, Num::Lead);
    }

    /// A blank ends the field before a byte that starts a number (blanks before the field do not).
    fn end_at_blank(&mut self) {
        if !matches!(self.num, Num::Start | Num::Lead) {
            self.field_end();
        }
    }

    /// The running field so far is one integer of at most `DIGITS` digits.
    fn is_integer(&self) -> bool {
        self.num == Num::Int && self.e == 0
    }

    /// The running field is the line's first one.
    fn is_first(&self) -> bool {
        self.flags & LATER == 0
    }

    /// The line ends: its value (None: skipped / no numeric field).
    fn line_end(&mut self) -> Option<Dec> {
        self.field_end();
        let v = (self.flags & (SKIP | HAVE) == HAVE).then_some(self.cand);
        self.flags = 0;
        v
    }

    /// One byte; Some = the value of the line it ended.
    #[expect(
        clippy::match_same_arms,
        reason = "the arms stay apart: each names its own case of the table, so a later change of \
                  one case does not silently change the other"
    )]
    fn byte(&mut self, b: u8) -> Option<Dec> {
        match b {
            b'\n' => return self.line_end(),
            b',' => {
                self.field_end();
                return None;
            }
            _ => {}
        }
        if self.flags & SKIP != 0 {
            return None;
        }
        let d = b.wrapping_sub(b'0');
        let num = if self.num == Num::Start && b != 0xEF { Num::Lead } else { self.num };
        self.num = match (num, b) {
            (Num::Start, _) => Num::Bom1, // 0xEF
            (Num::Bom1, 0xBB) => Num::Bom2,
            (Num::Bom2, 0xBF) => Num::Lead,
            // a cut mark: text, as any other non-number byte
            (Num::Bom1 | Num::Bom2, _) => Num::Not,
            (Num::Lead, b' ' | b'\t' | b'\r') => Num::Lead,
            (Num::Lead, b'+' | b'-') => {
                if b == b'-' {
                    self.flags |= NEG;
                }
                Num::Sign
            }
            (Num::Lead | Num::Sign, b'.') => Num::Dot,
            (Num::Lead | Num::Sign | Num::Int, _) if d < 10 => {
                self.digit(d, false);
                Num::Int
            }
            (Num::Int, b'.') => Num::Frac,
            (Num::Dot | Num::Frac, _) if d < 10 => {
                self.digit(d, true);
                Num::Frac
            }
            (Num::Int | Num::Frac, b'e' | b'E') => Num::ExpE,
            (Num::ExpE, b'+' | b'-') => {
                if b == b'-' {
                    self.flags |= EXP_NEG;
                }
                Num::ExpSign
            }
            (Num::ExpE | Num::ExpSign | Num::ExpDig, _) if d < 10 => {
                self.exp = (u32::from(self.exp) * 10 + u32::from(d)).min(9_999) as u16;
                Num::ExpDig
            }
            (Num::ExpE | Num::ExpSign, _) => {
                // an `e` without exponent digits: the mantissa alone
                self.flags &= !EXP_NEG;
                self.exp = 0;
                Num::Done
            }
            (Num::Int | Num::Frac | Num::ExpDig | Num::Done, _) => Num::Done,
            (Num::Lead | Num::Sign | Num::Dot | Num::Not, _) => Num::Not,
        };
        None
    }
}

/// Whether every `,` of the running line can be a decimal point: each stands in a column of the
/// form `<integer>,<digits>`, maybe with an exponent. Columns are separated by blanks before a
/// number.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Form {
    /// Up to the `,` of the running column.
    Whole,
    /// The `,` after an integer of at most `DIGITS` digits.
    Comma,
    /// The form holds.
    Digits,
    /// Blanks after it: the form holds, a number starts the next column.
    Blanks,
    /// `e` / `E` after the digits.
    ExpE,
    ExpSign,
    /// The form holds with an exponent, also with blanks after it.
    ExpDig,
    /// A `,` of the line is a separator.
    Other,
    /// The file holds a `;`: its lines without one are comma lines.
    Semicolon,
}

/// A line that has a value.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Line {
    pub value: Dec,
    /// The value with the `,` as the decimal point (a line without `,`: the same value); None =
    /// a `,` of the line is a separator, or the file held a `;` so far.
    pub decimal: Option<Dec>,
    /// The integer before the `,` of a line that is `<integer>,<digits>` alone: maybe an index.
    pub index: Option<i32>,
}

/// Byte-by-byte line parser of one file (state kept across clusters). Two readings of every line
/// run side by side: both end a field at blanks before a number (`semi` only up to the line's first
/// `;`), `comma` also at `,`; `semi` ends it at `;` too and takes `,` as a decimal point. The
/// line's value is the `semi` one when the line holds a `;` or the file has decimal commas
/// (`with_decimal_comma`), else the `comma` one.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Parser {
    comma: Fields,
    semi: Fields,
    /// The running line holds a `;`.
    has_semi: bool,
    /// The last byte was a space or a tab.
    blank: bool,
    form: Form,
    decimal_comma: bool,
}

impl Default for Parser {
    fn default() -> Self {
        Parser::new()
    }
}

impl Parser {
    pub const fn new() -> Parser {
        Parser::with_decimal_comma(false)
    }

    /// `decimal_comma`: what the count of the whole file found (`arb`, `Commas::settle`).
    pub const fn with_decimal_comma(decimal_comma: bool) -> Parser {
        Parser {
            comma: Fields::new(),
            semi: Fields::new(),
            has_semi: false,
            blank: false,
            form: Form::Whole,
            decimal_comma,
        }
    }

    /// The file held a `;` so far, in any line.
    pub fn has_semicolon(&self) -> bool {
        self.form == Form::Semicolon
    }

    /// One byte; Some = the line it ended, when that has a value.
    pub fn byte(&mut self, b: u8) -> Option<Line> {
        self.has_semi |= b == b';';
        let column = self.blank && matches!(b, b'0'..=b'9' | b'+' | b'-' | b'.');
        if column {
            self.comma.end_at_blank();
            if !self.has_semi {
                self.semi.end_at_blank();
            }
        }
        self.blank = matches!(b, b' ' | b'\t');
        if b != b'\n' {
            self.form = match (self.form, b) {
                (Form::Semicolon, _) | (_, b';') => Form::Semicolon,
                (Form::Blanks | Form::ExpDig, _) if column => Form::Whole,
                (Form::Whole, b',') if self.semi.is_integer() => Form::Comma,
                (Form::Whole, b',') => Form::Other,
                (Form::Whole, _) => Form::Whole,
                (Form::Comma | Form::Digits, b'0'..=b'9') => Form::Digits,
                (Form::Digits | Form::Blanks, b' ' | b'\t' | b'\r') => Form::Blanks,
                (Form::Digits, b'e' | b'E') => Form::ExpE,
                (Form::ExpE, b'+' | b'-') => Form::ExpSign,
                (Form::ExpE | Form::ExpSign | Form::ExpDig, b'0'..=b'9')
                | (Form::ExpDig, b' ' | b'\t' | b'\r') => Form::ExpDig,
                (
                    Form::Comma
                    | Form::Digits
                    | Form::Blanks
                    | Form::ExpE
                    | Form::ExpSign
                    | Form::ExpDig
                    | Form::Other,
                    _,
                ) => Form::Other,
            };
        }
        let one_column = self.semi.is_first();
        let semi = self.semi.byte(match b {
            b',' => b'.',
            b';' => b',',
            _ => b,
        });
        let comma = self.comma.byte(b);
        if b != b'\n' {
            return None;
        }
        let plain = matches!(self.form, Form::Digits | Form::Blanks);
        let holds = plain || matches!(self.form, Form::Whole | Form::ExpDig);
        let decimal = if holds { semi } else { None };
        // at most 9 digits (`Fields::is_integer`)
        let index = decimal.filter(|_| plain && one_column).map(|v| whole(&v) as i32);
        let value = if self.has_semi {
            semi
        } else if self.decimal_comma {
            decimal
        } else {
            comma
        };
        self.has_semi = false;
        if self.form != Form::Semicolon {
            self.form = Form::Whole;
        }
        value.map(|value| Line { value, decimal, index })
    }

    /// The lines of `data` that have a value to `each` in order, then a last line without its line
    /// end when `data` is the file's last part; false = `each` refused a line (the rest is not
    /// parsed).
    pub fn run(&mut self, data: &[u8], last: bool, mut each: impl FnMut(Line) -> bool) -> bool {
        for &b in data {
            if let Some(v) = self.byte(b) {
                if !each(v) {
                    return false;
                }
            }
        }
        !last || self.byte(b'\n').is_none_or(each)
    }
}
