//! Front-panel keys as the instrument model sees them (key code -> `Key` = fw keypad map, user
//! press test); the menu (ui::menu), the key policy (app::controls) and the console `KEY <name>`
//! all name keys by this type.

/// A front-panel key.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Key {
    F1,
    F2,
    F3,
    F4,
    Return,
    Ch1,
    Ch2,
    Hor,
    Measure,
    Cursor,
    Trigger,
    Save,
    System,
    Mode,
    Auto,
    RunStop,
    Up,
    Down,
    Left,
    Right,
    Shot,
    /// The panel's single CH1/CH2 key (key map checked on the device): opens CH1, then switches CH1
    /// <-> CH2; Return closes.
    Chan,
    /// Up + Down together (key code 20, pattern 0x3BC): centre the vertical position (HDS300 manual
    /// p12).
    UpDown,
    /// Left + Right together (key code 19, pattern 0x35E): centre the horizontal position (HDS300
    /// manual p13).
    LeftRight,
}

impl Key {
    pub const ALL: [Key; 24] = [
        Key::F1,
        Key::F2,
        Key::F3,
        Key::F4,
        Key::Return,
        Key::Ch1,
        Key::Ch2,
        Key::Hor,
        Key::Measure,
        Key::Cursor,
        Key::Trigger,
        Key::Save,
        Key::System,
        Key::Mode,
        Key::Auto,
        Key::RunStop,
        Key::Up,
        Key::Down,
        Key::Left,
        Key::Right,
        Key::Shot,
        Key::Chan,
        Key::UpDown,
        Key::LeftRight,
    ];
    /// The soft keys under the menu bar, in slot order.
    pub const F_KEYS: [Key; 4] = [Key::F1, Key::F2, Key::F3, Key::F4];

    /// The soft-key slot (0..=3) of F1..F4, None = another key.
    pub fn f_slot(self) -> Option<u8> {
        Key::F_KEYS.iter().position(|k| *k == self).map(|slot| slot as u8)
    }

    /// Console name (`KEY <name>`).
    pub fn name(self) -> &'static str {
        match self {
            Key::F1 => "F1",
            Key::F2 => "F2",
            Key::F3 => "F3",
            Key::F4 => "F4",
            Key::Return => "RETURN",
            Key::Ch1 => "CH1",
            Key::Ch2 => "CH2",
            Key::Hor => "HOR",
            Key::Measure => "MEASURE",
            Key::Cursor => "CURSOR",
            Key::Trigger => "TRIGGER",
            Key::Save => "SAVE",
            Key::System => "SYSTEM",
            Key::Mode => "MODE",
            Key::Auto => "AUTO",
            Key::RunStop => "RUNSTOP",
            Key::Up => "UP",
            Key::Down => "DOWN",
            Key::Left => "LEFT",
            Key::Right => "RIGHT",
            Key::Shot => "SHOT",
            Key::Chan => "CHAN",
            Key::UpDown => "UPDOWN",
            Key::LeftRight => "LEFTRIGHT",
        }
    }

    pub fn from_name(name: &[u8]) -> Option<Key> {
        Key::ALL.into_iter().find(|k| k.name().as_bytes().eq_ignore_ascii_case(name))
    }
}
