//! Front-panel keys as the instrument model sees them (key code -> `Key` = fw keypad map, user press test); the
//! menu (ui::menu), the key policy (app::controls) and the console `KEY <name>` all name keys by this type.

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
    /// The panel's single CH1/CH2 key (key map checked on the device): opens CH1, then switches CH1 <-> CH2; Return closes.
    Chan,
    /// Up + Down together (key code 20, pattern 0x3BC): centre the vertical position (HDS300 manual p12).
    UpDown,
    /// Left + Right together (key code 19, pattern 0x35E): centre the horizontal position (HDS300 manual p13).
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
    /// Console names (`KEY <name>`), same order as `ALL`.
    pub const NAMES: [&'static str; 24] = [
        "F1",
        "F2",
        "F3",
        "F4",
        "RETURN",
        "CH1",
        "CH2",
        "HOR",
        "MEASURE",
        "CURSOR",
        "TRIGGER",
        "SAVE",
        "SYSTEM",
        "MODE",
        "AUTO",
        "RUNSTOP",
        "UP",
        "DOWN",
        "LEFT",
        "RIGHT",
        "SHOT",
        "CHAN",
        "UPDOWN",
        "LEFTRIGHT",
    ];

    pub fn from_name(name: &[u8]) -> Option<Key> {
        Key::NAMES.iter().position(|n| n.as_bytes().eq_ignore_ascii_case(name)).map(|i| Key::ALL[i])
    }
}
