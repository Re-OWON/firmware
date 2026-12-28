//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

/// Replace all option values of `u` (loaded or recalled settings), each clamped to its menu
/// item's range (a record from another build never leaves an index past the options); the open
/// menu path stays.
pub fn load_values(u: &mut UserSettings, values: &[u8; SETTINGS]) {
    u.set_values(values, &value_max());
}

// The pages of the DMX512, 1-Wire, NEC, WS2812, DALI and Modbus menus: read only while
// such a menu is open.
pub(super) static DECODE_INPUT_PAGES: [[Item; 4]; 2] =
    decode_menu_pages!("Input", CH_SRC, Item::Empty);

pub(super) static DECODE_MODBUS_PAGES: [[Item; 4]; 2] =
    decode_menu_pages!("Input", CH_SRC, Item::Sub { title: "Setup", menu: &DECODE_SETUP_MODBUS });

pub(super) static DECODE_WS2812_PAGES: [[Item; 4]; 2] =
    decode_menu_pages!("Input", CH_SRC, Item::Sub { title: "Setup", menu: &DECODE_SETUP_WS2812 });

pub(super) static DECODE_WS2812_SETUP_PAGES: [[Item; 4]; 1] = [[
    Item::Field { title: "LED", item: Field::Decode(DecodeItem::Led), options: &["RGB", "RGBW"] },
    Item::Empty,
    Item::Empty,
    Item::Empty,
]];

/// Modbus RTU: the UART's baud and parity (8 data bits fixed).
pub(super) static DECODE_MODBUS_SETUP_PAGES: [[Item; 4]; 1] = [[
    Item::Field { title: "Baud", item: Field::Decode(DecodeItem::Baud), options: &DEC_BAUD_NAMES },
    Item::Field {
        title: "Parity",
        item: Field::Decode(DecodeItem::Parity),
        options: &["None", "Even", "Odd"],
    },
    Item::Empty,
    Item::Empty,
]];

/// UART / Modbus: the LIN list, then 230400 .. 2M (`decode::menu::BAUDS`). A named static (not a
/// const) so the names are one read-only table that lies in the slow flash (the
/// strings follow in the cold link order): read only while a Decode menu is open.
pub(super) static DEC_BAUD_NAMES: [&str; 16] = [
    "1200", "2400", "4800", "9600", "19200", "38400", "57600", "115200", "230400", "250000",
    "460800", "500000", "921600", "1000000", "1500000", "2000000",
];
