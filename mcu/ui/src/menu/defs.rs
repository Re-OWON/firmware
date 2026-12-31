//! The menu tree (every `MenuDef`), its item types and the visible-if / page rules.
use super::*;
use crate::note::UNIT_GAP;
use fpgamap::regs::board::HAS_INTERLEAVE;

/// Settings no menu item shows (nothing reads them): each keeps its byte of the stored record, and
/// a loaded byte is limited to the option count it has in the stored record.
pub const RETIRED: [(Setting, u8); 2] = [
    (Setting::Refresh, 1),      // High, Low
    (Setting::MeasureType, 15), // the Type popup's highlight (`Menu` holds it)
];

/// The acts are ONE list; the macro declares the enum, `ALL` (declaration order) and `code` (= the
/// index in `ALL`, the number the console `SETUP3?` reply names an item-box note's act by), so a
/// new act cannot get a code without being in `ALL`.
macro_rules! acts {
    ($( $(#[$m:meta])* $v:ident, )*) => {
        /// Actions the menu cannot carry out itself.
        #[derive(Clone, Copy, PartialEq, Eq)]
        #[repr(u8)]
        pub enum Act { $( $(#[$m])* $v, )* }

        impl core::fmt::Debug for Act {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                f.write_str(self.name())
            }
        }

        impl Act {
            /// Every act in declaration order (`code` is the index).
            pub const ALL: &'static [Act] = &[$(Act::$v),*];

            /// The variant name (the `Debug` text; the console `KEY` reply).
            pub const fn name(self) -> &'static str {
                match self { $(Act::$v => stringify!($v),)* }
            }
        }
    };
}

acts! {
    HorCenter,
    /// The Measure > Auto > Type list popup (its "Max 6" note shows on the item).
    MeasureTypes,
    TriggerCenter,
    Force,
    SaveSetting,
    CallSetting,
    SaveReference,
    SaveFile,
    /// The Shot key (`app::key_route::route_of`): the Save -> File -> Image save with the File Type
    /// setting ignored (manual: the Shot key saves the screen as a BMP on every screen).
    SaveImage,
    DefaultSetting,
    FactorySetting,
    SelfCal,
    About,
    /// No action, the key of the lane-1 owner note ("FFT off" on the Math item, "Math off" on the
    /// FFT item): choosing one owner of span lane 1 switches the previous one off
    /// (spans::LaneOwner).
    Lane1,
    /// Save > File with Type Log csv or Decode log: F4 starts the log (the file LOG<n>.CSV).
    LogStart,
    /// F4 while the log runs: stops it (rows flushed, file cut to length).
    LogStop,
    /// No action, the key of the "Mask off" note on the Hold item (a Setup change left Mask,
    /// hold::Hold::take_mask_off).
    Hold,
    /// HOR page 3 "Segments" changed (`UserSettings::seg_choice`): the fw copies the choice into
    /// `Setup::segments` and re-applies (it takes effect at the next record start).
    Segments,
    /// HOR page 3 "Segment" pressed while held: select the next segment (+1, wrapping at the count
    /// shown by `Menu::segments` finished); the fw routes it to `Acquire::select_segment` and sets
    /// `MenuInputs::segments` again.
    SegmentNext,
    /// Measure > Bode "Go": the app refuses it with a note, or `Menu::bode_go` sets
    /// `UserSettings::bode_running` and takes the Trend lane; the sweep starts on the next measure
    /// tick (app::bode). No fw action.
    BodeGo,
    /// F4 while the sweep runs: clears the run bit (the app stops it and restores the generator
    /// frequency).
    BodeStop,
    /// The decode event list (Measure > Decode page 2 List On) takes the arrows: Up / Down one row,
    /// Left / Right one page (64 rows), Left + Right jumps the window to the selected frame (its
    /// first sample in the screen centre). The fw moves `Menu::list_cursor` within the job's entry
    /// count (decode::table::Cursor::moved).
    ListUp,
    ListDown,
    ListPageUp,
    ListPageDown,
    ListJump,
    /// Return with no menu open: the next entry with a fault (decode::table::Cursor::next_fault).
    ListNextFault,
    /// Measure > Decode page 2 Export: the whole event list to DECODE.CSV (one re-decode per 64
    /// rows).
    DecodeExport,
    /// Measure > Bode page 2 Export: the sweep's points to BODE.CSV (files::bode_csv, rows read
    /// from the Trend ring).
    BodeExport,
    /// Measure > FFT page 3 Export: the held view's columns and peak table to FFT.CSV.
    FftExport,
    /// System > System > Unsafe drive: the PC alone has the whole drive, SYSTEM/TABLE.BIN too, and
    /// the scope saves nothing until it restarts. The item pressed again restarts it.
    Unsafe,
    /// System page 2 Restore (shown while SYSTEM/TABLE.BIN differs or is missing,
    /// `UserSettings::table_restore`): the fw writes the file again from this scope's calibration
    /// (`fw::drive::restore_table`).
    Restore,
    /// Measure > Decode > Setup (UART) Find: Baud from the pulses of the input
    /// (`DecodeJob::find_baud`).
    BaudFind,
}

impl Act {
    /// The act's number = its index in `ALL`.
    pub const fn code(self) -> u8 {
        self as u8
    }

    /// The act writes to the drive (a file, a REF or a setting slot): the fw refuses it while the
    /// battery is low or the USB host has just written. Exhaustive, so a new act must answer.
    pub const fn writes_drive(self) -> bool {
        match self {
            Act::SaveSetting
            | Act::SaveReference
            | Act::SaveFile
            | Act::SaveImage
            | Act::FactorySetting
            | Act::LogStart
            | Act::DecodeExport
            | Act::BodeExport
            | Act::FftExport
            | Act::Restore => true,
            Act::HorCenter
            | Act::MeasureTypes
            | Act::TriggerCenter
            | Act::Force
            | Act::CallSetting
            | Act::DefaultSetting
            | Act::SelfCal
            | Act::About
            | Act::Lane1
            | Act::LogStop
            | Act::Hold
            | Act::Segments
            | Act::SegmentNext
            | Act::BodeGo
            | Act::BodeStop
            | Act::ListUp
            | Act::ListDown
            | Act::ListPageUp
            | Act::ListPageDown
            | Act::ListJump
            | Act::ListNextFault
            | Act::BaudFind
            | Act::Unsafe => false,
        }
    }

    /// The act with number `code`, None = no such act.
    pub fn from_code(code: u8) -> Option<Act> {
        Self::ALL.get(code as usize).copied()
    }
}

/// What a key press did (for the instrument and the redraw).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Event {
    /// The key is not a menu key in this state (the caller handles it: arrows, RUN/STOP, Auto,
    /// ...).
    Ignored,
    /// The bar changed (opened, page, submenu, closed, confirm prompt): redraw only.
    Redraw,
    Set(Setting, u8),
    /// A Math / Invert / Trend field is pressed (a packed `UserSettings` field, no `Setting`): the
    /// menu choices apply again (the channel enables follow). The console `KEY` reply names this,
    /// not a setting that is untouched.
    Reapply,
    /// A Measure > FFT item is pressed: its next option goes into the FFT view config (the owner,
    /// take_run::set_fft_view; app::controls::fft_item_store) and the menu choices apply. A
    /// one-byte payload, as `Set` (a wide `Event` makes every compare in the fw main loop larger:
    /// fast-flash margin).
    Fft(scope_core::fft::MenuItem),
    /// Up in the peek list of a Measure > FFT item with more than two options: its previous option
    /// (`MenuItem::prev_option`) into the FFT view config, as `Fft` otherwise (one byte, `Event`
    /// keeps its size).
    FftBack(scope_core::fft::MenuItem),
    Do(Act),
}

/// What `Menu::key` gives back.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct KeyResult {
    pub event: Event,
    /// The menu looks different: every event but `Ignored`, and an ignored key that cancelled a
    /// confirm panel (the key itself may change nothing visible, the panel still has to go).
    pub redraw: bool,
}

impl From<Event> for KeyResult {
    fn from(event: Event) -> Self {
        KeyResult { event, redraw: event != Event::Ignored }
    }
}

/// The packed field an `Item::Field` edits.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Field {
    Fft(scope_core::fft::MenuItem),
    Decode(scope_core::decode::menu::DecodeItem),
    /// Measure > Auto > Show: Off / On / Stats / All (`UserSettings::show`, not saved beyond
    /// MeasureOn).
    Show,
    /// CH1 / CH2 page 2 Math: Off / A+B / A-B / AxB / LPF1 / LPF2 (`UserSettings::math`, not
    /// saved): the Math trace owns span lane 1 (fpgamap::take_run::TakeRunner::set_math).
    Math,
    /// CH1 / CH2 page 3 Cutoff of the Math LPF (`UserSettings::math_cutoff`, not saved): the -3 dB
    /// point as a fraction of the sample rate (chan_math::CUTOFF_OPTIONS); applies while Math is
    /// LPF1 / LPF2.
    MathCutoff,
    /// CH1 / CH2 page 2 Invert: Off / On of the channel (`UserSettings::invert`): negated ADC gain
    /// in the front end (scope_core::fe::front_end), the zero marker stays.
    Invert(ChannelId),
    /// HOR page 2 Hold: `scope_core::hold::HOLD_OPTIONS` (`UserSettings::hold`, not saved):
    /// the display hold of the span frames (fpgamap::take_run::TakeRunner::set_hold).
    Hold,
    /// HOR page 2 On fail (`UserSettings::on_fail_stop`, not saved): Count / Stop, shown in F1
    /// while Hold = Mask (`shown_page_for`).
    OnFail,
    /// HOR page 3 Segments: Off / 2 / 4 / 8 / 16 (`UserSettings::seg_choice`, not saved), shown
    /// clamped to the effective count (`MenuInputs::segments`).
    Segments,
    /// HOR page 3 Segment: "k/N", a press selects the next one, only while a segmented record is
    /// held.
    Segment,
    /// Measure > Auto > Trend: Off / On (`UserSettings::trend`, not saved): the first chosen type's
    /// trend owns span lane 1 (fpgamap::take_run::TakeRunner::set_trend), switching Math / the FFT
    /// view off.
    Trend,
    /// Measure > Bode Start, Stop, Points (`UserSettings::bode`, not saved; scope_core::bode).
    Bode(BodeItem),
    /// Measure > Decode page 2 List: Off / On (`UserSettings::decode_list`, not saved): the event
    /// list table.
    DecodeList,
}

/// One soft-key slot.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Item {
    Empty,
    /// Each press selects the next option (wraps).
    Choice {
        title: &'static str,
        setting: Setting,
        options: Words,
    },
    /// One of several slots of one setting (cursor A / B / AB): highlighted while selected.
    Radio {
        title: &'static str,
        setting: Setting,
        value: u8,
    },
    /// A Measure > FFT or Measure > Decode item: each press selects the next option of that field;
    /// the value lives in the FFT menu options the caller passes in and in `UserSettings::decode`,
    /// not in a `Setting` (not in the saved-settings record). One variant for both: a second `Item`
    /// variant would grow the hot main loop.
    Field {
        title: &'static str,
        item: Field,
        options: Words,
    },
    /// A long list opened as a popup on its first press: the menu holds the highlighted entry, the
    /// checked entries are `UserSettings::measures` (Measure > Auto > Type).
    Checklist {
        title: &'static str,
        options: &'static [&'static str],
    },
    /// `confirm` = a second press of the same key carries it out (manual: Default F3 twice, Factory
    /// F2 twice).
    Action {
        title: &'static str,
        label: &'static str,
        act: Act,
        confirm: bool,
    },
    Sub {
        title: &'static str,
        menu: &'static MenuDef,
    },
    /// The F4 page switch of a multi-page menu, drawn "p/n".
    Next,
    /// A read-only value (title + the value line); a press does nothing.
    Info {
        title: &'static str,
        info: Info,
    },
}

/// Read-only values a menu shows (`Item::Info`); the fw keeps them current (`MenuInputs::on_ms`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Info {
    /// Time since power-on, "00h:00m" (the System > Display 'Turned on' row, manual p20).
    TurnedOn,
}

/// Which menu a `MenuDef` is: one id per static below (test `every_menu_has_its_own_id`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MenuId {
    Ch1,
    Ch2,
    Hor,
    Measure,
    MeasureDecode,
    DecodeI2c,
    DecodeSpi,
    DecodeCan,
    DecodeLin,
    DecodeDmx,
    DecodeOnewire,
    DecodeNec,
    DecodeModbus,
    DecodeWs2812,
    DecodeDali,
    DecodeOff,
    DecodeSetup,
    DecodeSetupSpi,
    DecodeSetupCan,
    DecodeSetupLin,
    DecodeSetupModbus,
    DecodeSetupWs2812,
    MeasureAuto,
    MeasureFft,
    Bode,
    Cursor,
    Trigger,
    TrigSerial,
    SaveSetting,
    SaveReference,
    SaveFile,
    Save,
    SaveGen,
    SystemDisplay,
    SystemSystem,
    System,
}

pub struct MenuDef {
    pub id: MenuId,
    pub name: &'static str,
    pub pages: &'static [[Item; 4]],
}

/// Menus compare by their id.
impl PartialEq for MenuDef {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}
impl Eq for MenuDef {}

impl core::fmt::Debug for MenuDef {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.name)
    }
}

const ON_OFF: Words = words!(&["On", "Off"]);
const OFF_ON: Words = words!(&["Off", "On"]);
const CH_SRC: Words = words!(&["CH1", "CH2"]);
/// The FFT view's options after a press of `item` (`back`: its peek Up step).
pub(crate) fn fft_after(
    fft: scope_core::fft::MenuOptions,
    item: scope_core::fft::MenuItem,
    math_on: bool,
    back: bool,
) -> scope_core::fft::MenuOptions {
    let o = item.get(fft);
    item.put(fft, if back { item.prev_option(o, math_on) } else { item.next_option(o, math_on) })
}

/// The FFT view's Source is the Math stream (the Math option is its op: FFT and Math stay on
/// together).
pub(super) fn fft_of_math(fft: scope_core::fft::MenuOptions) -> bool {
    scope_core::fft::MenuItem::Source.get(fft) == scope_core::fft::Source::MATH_OPTION
}

/// The FFT view shows CH1+CH2.
pub(super) fn fft_of_both(fft: scope_core::fft::MenuOptions) -> bool {
    scope_core::fft::MenuItem::Source.get(fft) == scope_core::fft::Source::BOTH_OPTION
}

/// The FFT view is on.
pub(super) fn fft_on(fft: scope_core::fft::MenuOptions) -> bool {
    scope_core::fft::MenuItem::OnOff.get(fft) == 1
}

/// Measure / FFT Source: the channels and the Math stream (chan_math, needs the Math item on).
const CH_MATH_SRC: Words = words!(&["CH1", "CH2", "Math"]);
/// The FFT item's Source options (Measure Source keeps CH_MATH_SRC).
const FFT_SRC: Words = words!(&["CH1", "CH2", "Math", "CH1+CH2"]);
const COUPLING: Words = words!(&["DC", "AC", "Ground"]);
/// 10X probe only, 1X = the probe switch position;
/// then the current probes by their output scale (user::PROBE_FACTOR order): the readouts of that
/// channel are in A.
const PROBE: Words = words!(&["1X", "10X", "1mV/A", "10mV/A", "100mV/A", "1V/A"]);
const BANDWIDTH: Words = words!(&["Full", "20MHz"]);
/// The measurement types (Kind::ALL order): the one name table `measure_view::TYPE_NAMES` (fresh, a
/// type's list entry and readout label are one name).
pub const MEASURE_TYPES: &[&str] = &crate::measure_view::TYPE_NAMES;
/// The Type popup's entries: the types, then "Clear all" (no type checked).
/// The last entry is no type: it has no bit in the measures mask and no box.
pub(super) const MEASURE_LIST: [&str; MEASURE_TYPES.len() + 1] = {
    let mut list = ["Clear all"; MEASURE_TYPES.len() + 1];
    let mut k = 0;
    while k < MEASURE_TYPES.len() {
        list[k] = MEASURE_TYPES[k];
        k += 1;
    }
    list
};
pub(super) const SLOTS_8: Words = words!(&["1", "2", "3", "4", "5", "6", "7", "8"]);
/// What the File no. item shows (index = Type wave/image, then the number - 1; same order as
/// `SLOTS_8`).
pub(crate) const FILE_NAMES: [Words; 3] = [
    words!(&["WAVE1", "WAVE2", "WAVE3", "WAVE4", "WAVE5", "WAVE6", "WAVE7", "WAVE8"]),
    words!(&["IMAGE1", "IMAGE2", "IMAGE3", "IMAGE4", "IMAGE5", "IMAGE6", "IMAGE7", "IMAGE8"]),
    words!(&["LOG1", "LOG2", "LOG3", "LOG4", "LOG5", "LOG6", "LOG7", "LOG8"]),
];

macro_rules! channel {
    ($id:ident, $name:expr, $ch:expr, $sw:ident, $cp:ident, $pr:ident, $bw:ident) => {
        MenuDef {
            id: MenuId::$id,
            name: $name,
            pages: &[
                [
                    Item::Choice { title: "Switch", setting: Setting::$sw, options: ON_OFF },
                    Item::Choice { title: "Coupling", setting: Setting::$cp, options: COUPLING },
                    Item::Choice { title: "Probe", setting: Setting::$pr, options: PROBE },
                    Item::Next,
                ],
                // page 2 = Bandwidth + Math + Invert
                [
                    Item::Choice { title: "Bandwidth", setting: Setting::$bw, options: BANDWIDTH },
                    Item::Field {
                        title: "Math",
                        item: Field::Math,
                        options: scope_core::chan_math::MATH_OPTIONS,
                    },
                    Item::Field {
                        title: "Invert",
                        item: Field::Invert(ChannelId::$id),
                        options: OFF_ON,
                    },
                    Item::Next,
                ],
                // page 3 = the Math low-pass cutoff
                [
                    Item::Field {
                        title: "LPF cutoff",
                        item: Field::MathCutoff,
                        options: scope_core::chan_math::CUTOFF_OPTIONS,
                    },
                    Item::Empty,
                    Item::Empty,
                    Item::Next,
                ],
            ],
        }
    };
}

pub static CH1: MenuDef = channel!(Ch1, "CH1", 0, Ch1Switch, Ch1Coupling, Ch1Probe, Ch1Bandwidth);
pub static CH2: MenuDef = channel!(Ch2, "CH2", 1, Ch2Switch, Ch2Coupling, Ch2Probe, Ch2Bandwidth);

/// HOR page 3 Segments options, index = `UserSettings::seg_choice` (0 = Off, n = 2^n segments).
pub const SEGMENTS_OPTIONS: Words = words!(&["Off", "2", "4", "8", "16"]);

/// HOR page 3 Low-pass options, index = k of the FPGA's acquisition low-pass (0 = Off): the -3 dB
/// corner of the two cascaded 2^k boxcars at 250 MSa/s (SINGLE: one channel on, the a / b sequence)
/// and at 125 MSa/s (DUAL: half). `shown_page_for` shows the DUAL table with both channels on and
/// on a board without `HAS_INTERLEAVE`; both have 5 options (`value_max`).
pub const LOW_PASS_SINGLE: Words = words!(&["Off", "45MHz", "20MHz", "10MHz", "5MHz"]);
pub const LOW_PASS_DUAL: Words = words!(&["Off", "22MHz", "10MHz", "5MHz", "2.5MHz"]);

/// HOR "Length" options; `shown_page_for` leaves out 64K on a board without `HAS_INTERLEAVE`.
const LENGTH_OPTIONS: [&str; 4] = ["4K", "8K", "32K", "64K"];

pub static HOR: MenuDef = MenuDef {
    id: MenuId::Hor,
    name: "HOR",
    pages: &[
        [
            Item::Choice {
                title: "Acquisition",
                setting: Setting::Acquisition,
                options: words!(&["Sample", "Peak", "HiRes", "ETS"]),
            }, // ETS: fpgamap hold_ets.rs
            Item::Choice {
                title: "Length",
                setting: Setting::RecordLength,
                options: words!(&LENGTH_OPTIONS),
            },
            Item::Choice { title: "XY mode", setting: Setting::XyMode, options: OFF_ON },
            Item::Next,
        ],
        [
            // The "Refresh High/Low" item is not shown: nothing in the fw reads it.
            Item::Action { title: "Hor", label: "Center", act: Act::HorCenter, confirm: false },
            Item::Choice { title: "Counter", setting: Setting::Counter, options: OFF_ON },
            // F3 = the only empty HOR 2/2 slot
            Item::Field {
                title: "Hold",
                item: Field::Hold,
                options: scope_core::hold::HOLD_OPTIONS,
            },
            Item::Next,
        ],
        // Segmented memory
        [
            Item::Field { title: "Segments", item: Field::Segments, options: SEGMENTS_OPTIONS },
            Item::Field { title: "Segment", item: Field::Segment, options: words!(&["-"]) },
            Item::Choice {
                title: "Low-pass",
                setting: Setting::AcqLowPass,
                options: LOW_PASS_SINGLE,
            },
            Item::Next,
        ],
    ],
};

/// The two pages of a Decode menu: the protocol item, the input item, the Setup item (`setup_item`:
/// a Sub, or `Item::Empty` for a protocol with nothing to set up); Format, List (the event list
/// table), Export (DECODE.CSV).
macro_rules! decode_menu_pages {
    ($input:expr, $input_options:expr, $setup_item:expr) => {
        [
            [
                Item::Field {
                    title: "Decode",
                    item: Field::Decode(DecodeItem::Decode),
                    options: scope_core::decode::menu::Protocol::DECODE_NAMES,
                },
                Item::Field {
                    title: $input,
                    item: Field::Decode(DecodeItem::Input),
                    options: $input_options,
                },
                $setup_item,
                Item::Next,
            ],
            // page 2: the display and the output of the decoded frames (event list)
            [
                Item::Field {
                    title: "Format",
                    item: Field::Decode(DecodeItem::Format),
                    options: words!(&["Hex", "ASCII", "Dec"]),
                },
                Item::Field { title: "List", item: Field::DecodeList, options: OFF_ON },
                Item::Action {
                    title: "Export",
                    label: "CSV",
                    act: Act::DecodeExport,
                    confirm: false,
                },
                Item::Next,
            ],
        ]
    };
}

mod cold;
pub use cold::load_values;
use cold::{
    BAUD_NAMES, DEC_BAUD_NAMES, DECODE_INPUT_PAGES, DECODE_MODBUS_PAGES, DECODE_MODBUS_SETUP_PAGES,
    DECODE_WS2812_PAGES, DECODE_WS2812_SETUP_PAGES,
};

macro_rules! decode_menu {
    ($id:ident, $input:expr, $input_options:expr, $setup_item:expr) => {
        MenuDef {
            id: MenuId::$id,
            name: "Decode",
            pages: &decode_menu_pages!($input, $input_options, $setup_item),
        }
    };
}

/// Measure key (two pages: F1 Auto, F2 Cursor, F3 FFT; page 2 F1 Decode, F2 Bode): F1 automatic
/// measurement, F2 cursor measurement (manual 'Press [Measure] and the F1/F2 key'; the panel has no
/// Cursor key).
pub static MEASURE: MenuDef = MenuDef {
    id: MenuId::Measure,
    name: "Measure",
    pages: &[
        [
            Item::Sub { title: "Auto", menu: &MEASURE_AUTO },
            Item::Sub { title: "Cursor", menu: &CURSOR },
            Item::Sub { title: "FFT", menu: &MEASURE_FFT },
            Item::Next,
        ],
        // Page 2: Decode, and Bode = the frequency response (gain CH2 / CH1 over a generator sweep,
        // plotted in the Trend lane).
        [
            Item::Sub { title: "Decode", menu: &MEASURE_DECODE },
            Item::Sub { title: "Bode", menu: &BODE },
            Item::Empty,
            Item::Next,
        ],
    ],
};

/// Measure > Decode: Decode (Off or one protocol of `Protocol::ALL`), Input(s), Setup >, Format.
/// One menu per protocol (the Input item and the Setup differ): `MEASURE_DECODE` is the UART one
/// and the target of the Measure menu's Decode slot; opening it and every press on the Decode item
/// swap in `decode_def` of the chosen protocol (`decode_menu`).
pub static MEASURE_DECODE: MenuDef =
    decode_menu!(MeasureDecode, "Input", CH_SRC, Item::Sub { title: "Setup", menu: &DECODE_SETUP });
static DECODE_I2C: MenuDef =
    decode_menu!(DecodeI2c, "Inputs", words!(&["SCL1 SDA2", "SCL2 SDA1"]), Item::Empty);
static DECODE_SPI: MenuDef = decode_menu!(
    DecodeSpi,
    "Inputs",
    words!(&["CLK1 DATA2", "CLK2 DATA1"]),
    Item::Sub { title: "Setup", menu: &DECODE_SETUP_SPI }
);
static DECODE_CAN: MenuDef =
    decode_menu!(DecodeCan, "Input", CH_SRC, Item::Sub { title: "Setup", menu: &DECODE_SETUP_CAN });
static DECODE_LIN: MenuDef =
    decode_menu!(DecodeLin, "Input", CH_SRC, Item::Sub { title: "Setup", menu: &DECODE_SETUP_LIN });

static DECODE_DMX: MenuDef =
    MenuDef { id: MenuId::DecodeDmx, name: "Decode", pages: &DECODE_INPUT_PAGES };
static DECODE_ONEWIRE: MenuDef =
    MenuDef { id: MenuId::DecodeOnewire, name: "Decode", pages: &DECODE_INPUT_PAGES };
static DECODE_NEC: MenuDef =
    MenuDef { id: MenuId::DecodeNec, name: "Decode", pages: &DECODE_INPUT_PAGES };

static DECODE_MODBUS: MenuDef =
    MenuDef { id: MenuId::DecodeModbus, name: "Decode", pages: &DECODE_MODBUS_PAGES };
static DECODE_WS2812: MenuDef =
    MenuDef { id: MenuId::DecodeWs2812, name: "Decode", pages: &DECODE_WS2812_PAGES };
static DECODE_DALI: MenuDef =
    MenuDef { id: MenuId::DecodeDali, name: "Decode", pages: &DECODE_INPUT_PAGES };

/// The Decode menu of a protocol in use.
pub const fn decode_menu(p: scope_core::decode::menu::Protocol) -> &'static MenuDef {
    use scope_core::decode::menu::Protocol as P;
    match p {
        P::Uart => &MEASURE_DECODE,
        P::I2c => &DECODE_I2C,
        P::Spi => &DECODE_SPI,
        P::Can => &DECODE_CAN,
        P::Lin => &DECODE_LIN,
        P::Dmx => &DECODE_DMX,
        P::OneWire => &DECODE_ONEWIRE,
        P::Nec => &DECODE_NEC,
        P::Modbus => &DECODE_MODBUS,
        P::Ws2812 => &DECODE_WS2812,
        P::Dali => &DECODE_DALI,
    }
}

/// The Decode menu with decode Off: the Decode item and Format. Input / Setup of a protocol that is
/// not running are hidden; Format (the display format of the list and boxes, not tied to a
/// protocol) follows the Decode item (F2, the page re-packs) and sets the kept format bits. The
/// protocol bits stay in the options on Off (the trigger's serial page reads them); pressing Decode
/// from Off picks UART, the first option after Off.
pub(crate) static DECODE_OFF: MenuDef = MenuDef {
    id: MenuId::DecodeOff,
    name: "Decode",
    pages: &[[
        Item::Field {
            title: "Decode",
            item: Field::Decode(DecodeItem::Decode),
            options: scope_core::decode::menu::Protocol::DECODE_NAMES,
        },
        Item::Field {
            title: "Format",
            item: Field::Decode(DecodeItem::Format),
            options: words!(&["Hex", "ASCII", "Dec"]),
        },
        Item::Empty,
        Item::Empty,
    ]],
};

/// The Decode menu for options `o`: `DECODE_OFF` while the on bit is clear (whatever protocol is
/// stored), else the menu of the protocol in use.
pub fn decode_def(o: scope_core::decode::menu::DecodeOptions) -> &'static MenuDef {
    if scope_core::decode::menu::DecodeItem::Decode.get(o) == 0 {
        &DECODE_OFF
    } else {
        decode_menu(o.protocol)
    }
}

/// Measure > Decode > Setup (UART).
pub static DECODE_SETUP: MenuDef = MenuDef {
    id: MenuId::DecodeSetup,
    name: "UART setup",
    pages: &[[
        Item::Field {
            title: "Baud",
            item: Field::Decode(DecodeItem::Baud),
            options: DEC_BAUD_NAMES,
        },
        Item::Field {
            title: "Bits",
            item: Field::Decode(DecodeItem::Bits),
            options: words!(&["8", "7"]),
        },
        Item::Field {
            title: "Parity",
            item: Field::Decode(DecodeItem::Parity),
            options: words!(&["None", "Even", "Odd"]),
        },
        Item::Action { title: "Find", label: "", act: Act::BaudFind, confirm: false },
    ]],
};

static DECODE_SETUP_SPI: MenuDef = MenuDef {
    id: MenuId::DecodeSetupSpi,
    name: "SPI setup",
    pages: &[[
        Item::Field {
            title: "Clock edge",
            item: Field::Decode(DecodeItem::SpiEdge),
            options: words!(&["Rising", "Falling"]),
        },
        Item::Field {
            title: "Bit order",
            item: Field::Decode(DecodeItem::SpiOrder),
            options: words!(&["MSB", "LSB"]),
        },
        Item::Empty,
        Item::Empty,
    ]],
};

static DECODE_SETUP_CAN: MenuDef = MenuDef {
    id: MenuId::DecodeSetupCan,
    name: "CAN setup",
    pages: &[[
        Item::Field {
            title: "Bit rate",
            item: Field::Decode(DecodeItem::Baud),
            options: words!(&["10k", "20k", "50k", "100k", "125k", "250k", "500k", "1M"]),
        },
        Item::Empty,
        Item::Empty,
        Item::Empty,
    ]],
};

static DECODE_SETUP_LIN: MenuDef = MenuDef {
    id: MenuId::DecodeSetupLin,
    name: "LIN setup",
    pages: &[[
        Item::Field {
            title: "Baud",
            item: Field::Decode(DecodeItem::Baud),
            options: DEC_BAUD_NAMES_LIN,
        },
        Item::Empty,
        Item::Empty,
        Item::Empty,
    ]],
};

static DECODE_SETUP_MODBUS: MenuDef = MenuDef {
    id: MenuId::DecodeSetupModbus,
    name: "Modbus setup",
    pages: &DECODE_MODBUS_SETUP_PAGES,
};

static DECODE_SETUP_WS2812: MenuDef = MenuDef {
    id: MenuId::DecodeSetupWs2812,
    name: "WS2812 setup",
    pages: &DECODE_WS2812_SETUP_PAGES,
};

/// LIN: the first 8 of the list (bit 14 is the SPI order there).
const DEC_BAUD_NAMES_LIN: Words = words!(BAUD_NAMES.split_at(8).0);

pub static MEASURE_AUTO: MenuDef = MenuDef {
    id: MenuId::MeasureAuto,
    name: "Auto measure",
    pages: &[[
        Item::Field { title: "Show", item: Field::Show, options: SHOW_TEXT },
        Item::Choice { title: "Source", setting: Setting::MeasureSource, options: CH_MATH_SRC },
        Item::Checklist { title: "Type", options: MEASURE_TYPES },
        Item::Field { title: "Trend", item: Field::Trend, options: OFF_ON },
    ]],
};

/// Measure > FFT: the view fields (three pages); the FFT is always the 16K take (Depth::S16K via
/// menu_choices; K8..K1 stay console-only); a running roll record has no FFT, the held one has the
/// 16K FFT.
pub static MEASURE_FFT: MenuDef = MenuDef {
    id: MenuId::MeasureFft,
    name: "FFT",
    pages: &[
        [
            Item::Field {
                title: "FFT",
                item: Field::Fft(scope_core::fft::MenuItem::OnOff),
                options: OFF_ON,
            },
            Item::Field {
                title: "Source",
                item: Field::Fft(scope_core::fft::MenuItem::Source),
                options: FFT_SRC,
            },
            Item::Field {
                title: "Window",
                item: Field::Fft(scope_core::fft::MenuItem::Window),
                options: words!(&["Hann", "Rect", "Flat top"]),
            },
            Item::Next,
        ],
        [
            Item::Field {
                title: "Mode",
                item: Field::Fft(scope_core::fft::MenuItem::Mode),
                options: words!(&["Normal", "Average", "Max hold"]),
            },
            Item::Field {
                title: "Zoom",
                item: Field::Fft(scope_core::fft::MenuItem::Zoom),
                options: words!(&["x1", "x2", "x5", "x10"]),
            },
            Item::Field {
                title: "Unit",
                item: Field::Fft(scope_core::fft::MenuItem::Unit),
                options: words!(&["dB", "Linear", "dBV"]),
            },
            Item::Next,
        ],
        [
            Item::Field {
                title: "Peaks",
                item: Field::Fft(scope_core::fft::MenuItem::Peaks),
                options: OFF_ON,
            },
            Item::Action { title: "Export", label: "CSV", act: Act::FftExport, confirm: false },
            Item::Empty,
            Item::Next,
        ],
    ],
};

/// Measure > Bode (scope_core::bode): log sweep Start .. Stop in Points steps of the own generator,
/// the gain CH2 / CH1 at each step in the Trend lane (+20 dB top .. -60 dB bottom, 10 dB / div).
/// Page 1 Start / Stop / Points, page 2 F1 Go / Stop, F2 Export (BODE.CSV).
pub static BODE: MenuDef = MenuDef {
    id: MenuId::Bode,
    name: "Bode",
    pages: &[
        [
            Item::Field {
                title: "Start",
                item: Field::Bode(BodeItem::Start),
                options: BODE_START_TEXT,
            },
            Item::Field {
                title: "Stop",
                item: Field::Bode(BodeItem::Stop),
                options: BODE_STOP_TEXT,
            },
            Item::Field {
                title: "Points",
                item: Field::Bode(BodeItem::Points),
                options: words!(&["50", "100", "150", "300"]),
            },
            Item::Next,
        ],
        // page 2: the run and the file of its points (BODE.CSV)
        [
            BODE_GO,
            Item::Action { title: "Export", label: "CSV", act: Act::BodeExport, confirm: false },
            Item::Empty,
            Item::Next,
        ],
    ],
};

/// The Start / Stop options (scope_core::bode::START_HZ / STOP_HZ): no gap.
pub(crate) const BODE_START_TEXT: Words = words!(&["10Hz", "100Hz", "1kHz", "10kHz", "100kHz"]);
pub(crate) const BODE_STOP_TEXT: Words =
    words!(&["1kHz", "10kHz", "100kHz", "1MHz", "10MHz", "25MHz"]);
const _: () = assert!(
    BODE_START_TEXT.count() == scope_core::bode::START_HZ.len()
        && BODE_STOP_TEXT.count() == scope_core::bode::STOP_HZ.len()
);
pub const BODE_GO: Item = Item::Action { title: "Go", label: "", act: Act::BodeGo, confirm: false };
pub const BODE_STOP: Item =
    Item::Action { title: "Stop", label: "", act: Act::BodeStop, confirm: false };

pub static CURSOR: MenuDef = MenuDef {
    id: MenuId::Cursor,
    name: "Cursor",
    pages: &[[
        Item::Choice {
            title: "Type",
            setting: Setting::CursorType,
            options: words!(&["None", "CH1 V", "CH2 V", "Time", "FFT"]),
        },
        Item::Radio { title: "A", setting: Setting::CursorActive, value: 0 },
        Item::Radio { title: "B", setting: Setting::CursorActive, value: 1 },
        Item::Radio { title: "AB", setting: Setting::CursorActive, value: 2 },
    ]],
};

pub static TRIGGER: MenuDef = MenuDef {
    id: MenuId::Trigger,
    name: "Trigger",
    pages: &[
        [
            Item::Choice { title: "Source", setting: Setting::TriggerSource, options: CH_SRC },
            Item::Choice {
                title: "Coupling",
                setting: Setting::TriggerCoupling,
                options: words!(&["DC", "AC"]),
            },
            Item::Choice {
                title: "Type",
                setting: Setting::TriggerMode,
                options: words!(&["Auto", "Normal", "Single"]),
            },
            Item::Next,
        ],
        [
            Item::Choice {
                title: "Slope",
                setting: Setting::TriggerSlope,
                options: words!(&["Rising", "Falling"]),
            },
            Item::Action {
                title: "Trigger",
                label: "Center",
                act: Act::TriggerCenter,
                confirm: false,
            },
            Item::Action { title: "Force", label: "", act: Act::Force, confirm: false },
            Item::Next,
        ],
        // The trigger types; `visible` hides what the type does not use. Pages 3 / 4: at most 3 + 2
        // items of the 5 (Slope shows all of them).
        [
            Item::Choice { title: "Mode", setting: Setting::TriggerType, options: TRIG_MODES },
            Item::Choice {
                title: "Cond",
                setting: Setting::TriggerCondition,
                options: TRIG_CONDITIONS,
            },
            Item::Choice { title: "Time", setting: Setting::TriggerTime, options: TRIG_TIME_TEXT },
            Item::Next,
        ],
        // Page 4 = Band, Holdoff, Qualifier; page 5 (Mode Serial only, `visible`; Next skips it
        // for every other mode) = the "Serial" sub menu (the value needs up to 5 pages of its own).
        [
            Item::Choice { title: "Band", setting: Setting::TriggerBand, options: TRIG_BAND_TEXT },
            Item::Choice {
                title: "Holdoff",
                setting: Setting::TriggerHoldoff,
                options: TRIG_HOLDOFF_TEXT,
            },
            TRIG_QUALIFIER,
            Item::Next,
        ],
        [Item::Sub { title: "Serial", menu: &TRIG_SERIAL }, Item::Empty, Item::Empty, Item::Next],
    ],
};

/// TRIG > Serial P1 Protocol | ID Std/Ext (CAN; I2C: R/W in its slot) | Data Off/On;
/// P2 Digit 7 | Digit 6; P3 Digit 5 | Digit 4 | Digit 3; P4 Digit 2 | Digit 1 | Digit 0;
/// P5 Data hi | Data lo. What a protocol / image does not use is hidden by `shown_item` and the
/// page re-packs; Next skips an empty page.
pub static TRIG_SERIAL: MenuDef = MenuDef {
    id: MenuId::TrigSerial,
    name: "Serial",
    pages: &[
        [
            TRIG_PROTOCOL,
            Item::Choice {
                title: "ID",
                setting: Setting::TriggerIdExt,
                options: words!(&["Std", "Ext"]),
            },
            TRIG_DATA_ON,
            Item::Next,
        ],
        [
            Item::Choice {
                title: "Digit 7",
                setting: Setting::TriggerDigit7,
                options: words!(&["0", "1"]),
            },
            Item::Choice { title: "Digit 6", setting: Setting::TriggerDigit6, options: NIBBLES },
            Item::Empty,
            Item::Next,
        ],
        [
            Item::Choice { title: "Digit 5", setting: Setting::TriggerDigit5, options: NIBBLES },
            Item::Choice { title: "Digit 4", setting: Setting::TriggerDigit4, options: NIBBLES },
            Item::Choice { title: "Digit 3", setting: Setting::TriggerDigit3, options: NIBBLES },
            Item::Next,
        ],
        [
            Item::Choice { title: "Digit 2", setting: Setting::TriggerDigit2, options: NIBBLES },
            Item::Choice { title: "Digit 1", setting: Setting::TriggerDigit1, options: NIBBLES },
            Item::Choice { title: "Digit 0", setting: Setting::TriggerDigit0, options: NIBBLES },
            Item::Next,
        ],
        [
            Item::Choice { title: "Data hi", setting: Setting::TriggerByteHi, options: NIBBLES },
            Item::Choice { title: "Data lo", setting: Setting::TriggerByteLo, options: NIBBLES },
            Item::Empty,
            Item::Next,
        ],
    ],
};

/// TRIG page 4 (Mode Edge): the level the other channel needs at the edge. `shown_item` names the
/// channel that is not the Source.
const TRIG_QUALIFIER: Item = Item::Choice {
    title: "Qualifier",
    setting: Setting::TriggerQualifier,
    options: words!(&["Off", "CH2 high", "CH2 low"]),
};
const QUALIFIER_BY_CH1: Words = words!(&["Off", "CH1 high", "CH1 low"]);

/// TRIG > Serial page 1 "Data" (CAN data byte 1, UART byte 2, I2C data byte).
const TRIG_DATA_ON: Item = Item::Choice {
    title: "Data",
    setting: Setting::TriggerDataOn,
    options: words!(&["Off", "On"]),
};
/// TRIG > Serial page 1 slot 2 for I2C (in place of ID; `shown_item`).
pub const TRIG_RW: Item = Item::Choice {
    title: "R/W",
    setting: Setting::TriggerRw,
    options: words!(&["Either", "Write", "Read"]),
};

/// TRIG > Serial page 1 F1: the serial trigger's protocol = the decode protocol bits (one source,
/// `DecodeItem::Protocol`; the decode on bit stays), so it is settable with decode Off.
pub const TRIG_PROTOCOL: Item = Item::Field {
    title: "Protocol",
    item: Field::Decode(DecodeItem::Protocol),
    options: scope_core::decode::menu::Protocol::TRIGGER_NAMES,
};

/// Index of the TRIG page with the "Serial" sub menu (Mode Serial only).
pub const TRIG_SERIAL_PAGE: u8 = 4;
/// The hex nibble options of the serial value.
pub const NIBBLES: Words =
    words!(&["0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "A", "B", "C", "D", "E", "F"]);

/// Mode options, index = `acq::TrigKind` (= `Setting::TriggerType`). Serial is refused unless the
/// image has it and the decode protocol's lanes are on (`UserSettings::set` stores Edge then).
pub const TRIG_MODES: Words =
    words!(&["Edge", "Pulse", "Timeout", "Runt", "Slope", "Window", "Serial"]);
/// Condition options: false = longer than the time, true = shorter (`acq::TrigQual::shorter`).
pub const TRIG_CONDITIONS: Words = words!(&["Longer", "Shorter"]);

/// Option text built at compile time from the tables of `scope_core::acq` (one option per index;
/// the values are typed once, there): the bytes and the used length.
type Txt = ([u8; 8], usize);

const fn put_num(t: &mut Txt, mut v: u64) {
    let mut digits = 1;
    let mut p = 10;
    while v >= p {
        digits += 1;
        p *= 10;
    }
    let mut i = digits;
    while i > 0 {
        i -= 1;
        t.0[t.1 + i] = b'0' + (v % 10) as u8;
        v /= 10;
    }
    t.1 += digits;
}

const fn put_str(t: &mut Txt, s: &[u8]) {
    let mut i = 0;
    while i < s.len() {
        t.0[t.1 + i] = s[i];
        i += 1;
    }
    t.1 += s.len();
}

/// "20ns" .. "500ms", "1s", "20s" of a time in ns (the 1-2-5 table is whole in its unit); no space
/// between number and unit (`note::UNIT_GAP`). The micro prefix is `main_chrome::CHROME_PREFIX`, as
/// in the header readouts: "500μs" (U+03BC, a glyph of the menu face).
const fn time_txt(ns: u64) -> Txt {
    const MICRO: &[u8] = crate::main_chrome::CHROME_PREFIX[2].as_bytes();
    let (div, prefix): (u64, &[u8]) = if ns < 1_000 {
        (1, b"n")
    } else if ns < 1_000_000 {
        (1_000, MICRO)
    } else if ns < 1_000_000_000 {
        (1_000_000, b"m")
    } else {
        (1_000_000_000, b"")
    };
    // a time that is not a whole number of its unit would print a wrong number: a build error
    // (const evaluation)
    assert!(ns.is_multiple_of(div), "time_txt: not a whole number of units");
    let mut t = ([0u8; 8], 0);
    put_num(&mut t, ns / div);
    put_str(&mut t, UNIT_GAP.as_bytes());
    put_str(&mut t, prefix);
    put_str(&mut t, b"s");
    t
}

/// The Measure > Auto "Show" options, by `UserSettings::show` (0 Off, 1 On, 2 Stats, 3 All):
/// `Field::Show` steps through them.
pub(super) const SHOW_TEXT: Words = words!(&["Off", "On", "Stats", "All"]);
/// The System > "Menu time" options, one per `MENU_TIME_MS` entry (state.rs asserts it).
pub(super) const MENU_TIME_TEXT: Words = words!(&["5s", "10s", "20s", "30s", "60s"]);

/// "0.5div", "1div", "2div", "4div": band index b is 2^b half divisions (`acq::band_codes`); "div"
/// is a unit, so it follows the number without a space (`note::UNIT_GAP`).
const fn band_txt(b: usize) -> Txt {
    let mut t = ([0u8; 8], 0);
    if b == 0 {
        put_str(&mut t, b"0.5");
    } else {
        put_num(&mut t, 1 << (b - 1));
    }
    put_str(&mut t, UNIT_GAP.as_bytes());
    put_str(&mut t, b"div");
    t
}

const fn txt(t: &'static Txt) -> &'static str {
    match core::str::from_utf8(t.0.split_at(t.1).0) {
        Ok(s) => s,
        Err(_) => panic!("option text is not UTF-8"),
    }
}

const fn strs<const N: usize>(b: &'static [Txt; N]) -> [&'static str; N] {
    let mut o = [""; N];
    let mut i = 0;
    while i < N {
        o[i] = txt(&b[i]);
        i += 1;
    }
    o
}

const TIME_BYTES: [Txt; TRIG_TIMES] = {
    let mut o = [([0u8; 8], 0); TRIG_TIMES];
    let mut i = 0;
    while i < TRIG_TIMES {
        o[i] = time_txt(trig_time_ns(i));
        i += 1;
    }
    o
};
const BAND_BYTES: [Txt; TRIG_BANDS] = {
    let mut o = [([0u8; 8], 0); TRIG_BANDS];
    let mut i = 0;
    while i < TRIG_BANDS {
        o[i] = band_txt(i);
        i += 1;
    }
    o
};

/// Time options, index = `Setting::TriggerTime` (`acq::TRIG_TIMES` entries).
pub const TRIG_TIME_TEXT: Words = words!(&strs(&TIME_BYTES));
/// Band options, index = `Setting::TriggerBand` (`acq::TRIG_BANDS` entries).
pub const TRIG_BAND_TEXT: Words = words!(&strs(&BAND_BYTES));
/// Holdoff options, index = `Setting::TriggerHoldoff`: Off, then every time (`acq::TRIG_HOLDOFFS`
/// entries).
pub const TRIG_HOLDOFF_TEXT: Words = words!(&{
    let (times, mut o) = (strs(&TIME_BYTES), ["Off"; TRIG_HOLDOFFS]);
    let mut i = 1;
    while i < TRIG_HOLDOFFS {
        o[i] = times[i - 1];
        i += 1;
    }
    o
});

pub static SAVE_SETTING: MenuDef = MenuDef {
    id: MenuId::SaveSetting,
    name: "Setting",
    pages: &[[
        Item::Choice {
            title: "Target",
            setting: Setting::SaveSlot,
            options: words!(&["S1", "S2", "S3", "S4", "S5", "S6", "S7", "S8"]),
        },
        Item::Action { title: "Save", label: "", act: Act::SaveSetting, confirm: false },
        Item::Action { title: "Call", label: "", act: Act::CallSetting, confirm: false },
        Item::Empty,
    ]],
};

pub static SAVE_REFERENCE: MenuDef = MenuDef {
    id: MenuId::SaveReference,
    name: "Reference",
    pages: &[[
        Item::Choice { title: "Source", setting: Setting::RefSource, options: CH_SRC },
        Item::Choice {
            title: "Target",
            setting: Setting::RefSlot,
            options: words!(&["R1", "R2", "R3", "R4"]),
        },
        Item::Choice { title: "Display", setting: Setting::RefDisplay, options: OFF_ON },
        Item::Action { title: "Save", label: "", act: Act::SaveReference, confirm: false },
    ]],
};

pub static SAVE_FILE: MenuDef = MenuDef {
    id: MenuId::SaveFile,
    name: "File",
    pages: &[[
        Item::Choice {
            title: "Type",
            setting: Setting::FileKind,
            options: words!(&["Wave csv", "Image bmp", "Log csv", "Decode log"]),
        },
        Item::Choice { title: "File no.", setting: Setting::FileNumber, options: SLOTS_8 },
        Item::Choice { title: "Source", setting: Setting::FileSource, options: CH_SRC },
        Item::Action { title: "Save", label: "", act: Act::SaveFile, confirm: false },
    ]],
};

pub static SAVE: MenuDef = MenuDef {
    id: MenuId::Save,
    name: "Save",
    pages: &[[
        Item::Sub { title: "Setting", menu: &SAVE_SETTING },
        Item::Sub { title: "Reference", menu: &SAVE_REFERENCE },
        Item::Sub { title: "File", menu: &SAVE_FILE },
        Item::Empty,
    ]],
};

/// The Save overlay of the GEN screen: Setting and Reference are scope-only and hidden; F3 the file
/// number of the image file, F4 the screenshot (`Act::SaveImage`: the Shot key's save, File Type
/// ignored).
pub static SAVE_GEN: MenuDef = MenuDef {
    id: MenuId::SaveGen,
    name: "Save",
    pages: &[[
        Item::Empty,
        Item::Empty,
        Item::Choice { title: "File no.", setting: Setting::FileNumber, options: SLOTS_8 },
        Item::Action { title: "Screenshot", label: "", act: Act::SaveImage, confirm: false },
    ]],
};

/// Auto dim options (index = `Setting::AutoDim`; the times are `app::timers::DIM_MS`).
pub const AUTO_DIM: Words = words!(&["Off", "15s", "30s", "60s"]);

pub static SYSTEM_DISPLAY: MenuDef = MenuDef {
    id: MenuId::SystemDisplay,
    name: "Display",
    pages: &[
        [
            Item::Choice {
                title: "Brightness",
                setting: Setting::Brightness,
                options: words!(&[
                    "10%", "20%", "30%", "40%", "50%", "60%", "70%", "80%", "90%", "100%"
                ]),
            },
            Item::Choice {
                title: "Backlight",
                setting: Setting::BacklightTime,
                options: words!(&["30s", "60s", "120s", "Unlimited"]),
            },
            Item::Choice {
                title: "Menu time",
                setting: Setting::MenuTime,
                options: MENU_TIME_TEXT,
            },
            Item::Next,
        ],
        [
            // Auto dim: after the chosen time without a key the backlight drops to a low level, on
            // battery only.
            Item::Choice { title: "Auto dim", setting: Setting::AutoDim, options: AUTO_DIM },
            Item::Info { title: "Turned on", info: Info::TurnedOn },
            Item::Empty,
            Item::Next,
        ],
    ],
};

pub static SYSTEM_SYSTEM: MenuDef = MenuDef {
    id: MenuId::SystemSystem,
    name: "System",
    // One page: Shutdown, About, Unsafe drive, no Next. English only, so no Language item.
    pages: &[[
        Item::Choice {
            title: "Shutdown",
            setting: Setting::ShutdownTime,
            options: words!(&["10min", "30min", "60min", "Unlimited"]),
        },
        Item::Action { title: "About", label: "", act: Act::About, confirm: false },
        Item::Action { title: "Unsafe", label: "drive", act: Act::Unsafe, confirm: true },
        Item::Empty,
    ]],
};

pub static SYSTEM: MenuDef = MenuDef {
    id: MenuId::System,
    name: "System",
    pages: &[
        [
            Item::Sub { title: "Display", menu: &SYSTEM_DISPLAY },
            Item::Sub { title: "System", menu: &SYSTEM_SYSTEM },
            Item::Action {
                title: "Default",
                label: "setting",
                act: Act::DefaultSetting,
                confirm: true,
            },
            Item::Next,
        ],
        [
            // No "USB MSC/HID" item: the fw has one USB personality, so this slot holds Factory.
            Item::Action { title: "Factory", label: "", act: Act::FactorySetting, confirm: true },
            // Manual p22 'perform automatic correction after confirming readiness'.
            Item::Action { title: "Self-cal", label: "", act: Act::SelfCal, confirm: true },
            TABLE_RESTORE,
            Item::Next,
        ],
    ],
};

/// Menu keys and their menus (Cursor = Measure F2, no panel key).
pub const TOP: [(Key, &MenuDef); 7] = [
    (Key::Ch1, &CH1),
    (Key::Ch2, &CH2),
    (Key::Hor, &HOR),
    (Key::Measure, &MEASURE),
    (Key::Trigger, &TRIGGER),
    (Key::Save, &SAVE),
    (Key::System, &SYSTEM),
];

/// Most pages of one menu (the page switch counts them in one digit).
const PAGES_MAX: usize = 5;

/// `item` raises the highest valid value of the setting it shows; a Sub item adds its whole menu.
const fn raise_max(item: &Item, max: &mut [Option<u8>; SETTINGS]) {
    let (setting, top) = match *item {
        Item::Choice { setting, options, .. } => (setting, options.count() as u8 - 1),
        Item::Radio { setting, value, .. } => (setting, value),
        // the stored part of Show: Off / On
        Item::Field { item: Field::Show, .. } => (Setting::MeasureOn, 1),
        Item::Sub { menu, .. } => return raise_menu(menu, max),
        _ => return,
    };
    match max[setting as usize] {
        Some(old) if old >= top => {}
        _ => max[setting as usize] = Some(top),
    }
}

/// `raise_max` of every item of `def`.
const fn raise_menu(def: &MenuDef, max: &mut [Option<u8>; SETTINGS]) {
    assert!(def.pages.len() <= PAGES_MAX, "PAGES_MAX is below a menu's page count");
    let mut slot = 0;
    while slot < 4 * def.pages.len() {
        raise_max(&def.pages[slot / 4][slot % 4], max);
        slot += 1;
    }
}

/// Built from the menu tree by the compiler. A setting that no item, no row for unshown settings
/// and not the record-only decode word covers stops the build: a loaded byte of it would not be
/// limited.
static VALUE_MAX: [u8; SETTINGS] = {
    let mut max = [None; SETTINGS];
    let mut i = 0;
    while i < TOP.len() {
        raise_menu(TOP[i].1, &mut max);
        i += 1;
    }
    let mut i = 0;
    while i < RETIRED.len() {
        max[RETIRED[i].0 as usize] = Some(RETIRED[i].1);
        i += 1;
    }
    // Items no static page holds: `shown_item` puts them in another item's place.
    raise_max(&LOG_INTERVAL, &mut max);
    raise_max(&TRIG_RW, &mut max);
    max[Setting::DecodeLo as usize] = Some(u8::MAX);
    max[Setting::DecodeHi as usize] = Some(u8::MAX);
    max[Setting::MeasuresHigh as usize] = Some(u8::MAX);
    let mut out = [0; SETTINGS];
    let mut i = 0;
    while i < SETTINGS {
        out[i] = max[i].expect("a setting without a highest value: see RETIRED");
        i += 1;
    }
    out
};

/// Highest valid value of each setting: the last option (Choice), the highest slot value (Radio),
/// the `RETIRED` maximum; u8::MAX for the decode word, which only the record holds.
pub fn value_max() -> [u8; SETTINGS] {
    VALUE_MAX
}

/// After a Shot-key image save: File no. advances by one, 8 wraps to 1, so quick shots do not
/// overwrite each other.
pub fn advance_file_number(u: &mut UserSettings) {
    let n = u.get(Setting::FileNumber) as usize;
    u.set(Setting::FileNumber, ((n + 1) % SLOTS_8.count()) as u8);
}

/// HOR page 2's F1 item while Hold = Mask (the page has no free slot: it takes Hor Center's place
/// there).
pub const HOR_ON_FAIL: Item =
    Item::Field { title: "On fail", item: Field::OnFail, options: words!(&["Count", "Stop"]) };

/// The Save > File items of Type Log csv (`shown_page_for`).
pub const LOG_INTERVAL: Item =
    Item::Choice { title: "Interval", setting: Setting::LogInterval, options: LOG_INTERVAL_TEXT };
/// The Interval options of Log csv: number + unit, no gap (`note::UNIT_GAP`).
const LOG_INTERVAL_TEXT: Words = words!(&["1s", "10s", "60s"]);
pub const LOG_START: Item =
    Item::Action { title: "Start", label: "", act: Act::LogStart, confirm: false };
/// System page 2 F3, shown while SYSTEM/TABLE.BIN differs or is missing.
pub const TABLE_RESTORE: Item =
    Item::Action { title: "Restore", label: "TABLE.BIN", act: Act::Restore, confirm: true };
pub const LOG_STOP: Item =
    Item::Action { title: "Stop", label: "", act: Act::LogStop, confirm: false };

/// What the slot of the static `item` shows in the user's state: the item itself, the item that
/// takes its place, or Empty (hidden). The one place of these rules; an item without a rule is
/// always shown (the fw acts on each of them, test `no_menu_item_whose_setting_has_no_fw_reader`).
fn shown_item(item: &Item, u: &UserSettings) -> Item {
    use scope_core::decode::menu::TriggerProtocol as P;
    let protocol = || u.decode().protocol.trigger();
    let shown = match *item {
        // Hold = Mask: On fail in place of Hor Center (the page has no free slot).
        Item::Action { act: Act::HorCenter, .. }
            if scope_core::hold::HoldMode::of(u.hold()) == scope_core::hold::HoldMode::Mask =>
        {
            return HOR_ON_FAIL;
        }
        Item::Action { act: Act::SaveFile, .. }
            if matches!(u.file_kind(), FileKind::Log | FileKind::DecodeLog) =>
        {
            return if u.log_running() { LOG_STOP } else { LOG_START };
        }
        Item::Action { act: Act::BodeGo, .. } if u.bode_running() => return BODE_STOP,
        Item::Action { act: Act::Restore, .. } => u.table_restore(),
        // Cursor A / B / AB: no line to select while Type is None.
        Item::Radio { setting: Setting::CursorActive, .. } => u.cursor_type_on(),
        // TRIG page 5 "Serial".
        Item::Sub { menu, .. } if menu.id == MenuId::TrigSerial => {
            u.trigger_kind() == TrigKind::Serial
        }
        Item::Choice { title, setting, .. } => match setting {
            // The source applies to Wave only; Log has its Interval there, the decode log none.
            Setting::FileSource => match u.file_kind() {
                FileKind::Wave => true,
                FileKind::Image | FileKind::DecodeLog => false,
                FileKind::Log => return LOG_INTERVAL,
            },
            Setting::RecordLength if !HAS_INTERLEAVE => {
                const TO_32K: Words = words!(LENGTH_OPTIONS.split_at(LENGTH_64K as usize).0);
                return Item::Choice { title, setting, options: TO_32K };
            }
            // The corner frequencies follow the sample rate: 125 MSa/s = DUAL.
            Setting::AcqLowPass if !HAS_INTERLEAVE || u.acq_on() == [true; 2] => {
                return Item::Choice { title, setting, options: LOW_PASS_DUAL };
            }
            // The trigger type's items (register row 0x3F): runt and window ignore the time.
            Setting::TriggerCondition => {
                matches!(u.trigger_kind(), TrigKind::Pulse | TrigKind::Slope)
            }
            Setting::TriggerTime => {
                matches!(u.trigger_kind(), TrigKind::Pulse | TrigKind::Timeout | TrigKind::Slope)
            }
            Setting::TriggerBand => u.trigger_kind().banded(),
            Setting::TriggerQualifier => {
                if u.trigger_kind() == TrigKind::Edge && u.get(Setting::TriggerSource) == 1 {
                    return Item::Choice { title, setting, options: QUALIFIER_BY_CH1 };
                }
                u.trigger_kind() == TrigKind::Edge
            }
            // TRIG > Serial follows the protocol: ID Std / Ext and Digit 7 to 2 = CAN, R/W in the
            // place of ID = I2C, the data byte = CAN / UART / I2C.
            Setting::TriggerIdExt => match protocol() {
                P::I2c => return TRIG_RW,
                p => p == P::Can,
            },
            Setting::TriggerDigit2 => protocol() == P::Can,
            Setting::TriggerDigit3
            | Setting::TriggerDigit4
            | Setting::TriggerDigit5
            | Setting::TriggerDigit6
            | Setting::TriggerDigit7 => protocol() == P::Can && u.trigger_id_ext(),
            Setting::TriggerDataOn => matches!(protocol(), P::Can | P::Uart | P::I2c),
            Setting::TriggerByteHi | Setting::TriggerByteLo => {
                matches!(protocol(), P::Can | P::Uart | P::I2c) && u.trigger_data_on()
            }
            _ => true,
        },
        _ => true,
    };
    if shown { *item } else { Item::Empty }
}

/// The four slots of `page` of `def` as the bar shows and the F keys act: what `shown_item` gives,
/// re-packed from F1 with no empty F key between two items; the page switch stays on F4.
pub fn shown_page_for(def: &MenuDef, page: u8, u: &UserSettings) -> [Item; 4] {
    let src = &def.pages[page as usize];
    if def.id == MenuId::SaveGen {
        return *src; // its items stay on F3 / F4, where the scope's Save menu has File
    }
    let mut out = [Item::Empty; 4];
    let mut n = 0;
    for item in src {
        if *item == Item::Next {
            out[3] = Item::Next;
            continue;
        }
        let item = shown_item(item, u);
        if item != Item::Empty {
            out[n] = item;
            n += 1;
        }
    }
    out
}

/// Whether `page` of `def` has an item to show in the user's state: the slots before the page
/// switch, after `shown_page_for`.
pub fn page_reachable(def: &MenuDef, page: u8, u: &UserSettings) -> bool {
    shown_page_for(def, page, u)[..3].iter().any(|i| *i != Item::Empty)
}

/// The "p/n" of the page switch: `n` counts the reachable pages of `def` only (Trigger: 2 to 5),
/// `p` is the 1-based position of `page` among them (test
/// `trigger_page_label_counts_reachable_pages`).
pub fn page_label(def: &MenuDef, page: u8, u: &UserSettings) -> &'static str {
    label_of(page_pos(def, page, u))
}

/// (reachable pages of `def`, 0-based position of `page` among them): the numbers of `page_label`
/// (the fresh menu tab's dots).
pub fn page_pos(def: &MenuDef, page: u8, u: &UserSettings) -> (u8, u8) {
    let (mut count, mut pos) = (0, 0);
    for p in 0..def.pages.len() as u8 {
        if page_reachable(def, p, u) || p == page {
            if p < page {
                pos += 1;
            }
            count += 1;
        }
    }
    (count, pos)
}

/// "p/n" for every n up to `PAGES_MAX`, one row of `PAGES_MAX` labels per n.
static PAGE_LABELS: [[u8; 3]; PAGES_MAX * PAGES_MAX] = {
    let mut t = [*b"0/0"; PAGES_MAX * PAGES_MAX];
    let mut i = 0;
    while i < t.len() {
        t[i][0] = b'1' + (i % PAGES_MAX) as u8;
        t[i][2] = b'1' + (i / PAGES_MAX) as u8;
        i += 1;
    }
    t
};

/// The label of a (count, position) of `page_pos`.
pub(super) fn label_of((count, pos): (u8, u8)) -> &'static str {
    let count = usize::from(count).clamp(1, PAGES_MAX);
    let pos = usize::from(pos).min(count - 1);
    // ASCII by construction
    core::str::from_utf8(&PAGE_LABELS[(count - 1) * PAGES_MAX + pos]).unwrap_or("")
}
