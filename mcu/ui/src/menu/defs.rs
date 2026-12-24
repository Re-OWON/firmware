//! The menu tree (every `MenuDef`), its item types and the visible-if / page rules.
use super::*;
use crate::note::UNIT_GAP;

/// Settings no menu item shows any more (nothing in the fw reads them). Their slots stay in `Setting` so the
/// stored settings record layout is unchanged; `value_max` still clamps a loaded value to the old option count.
pub const RETIRED: [(Setting, u8); 1] = [
    (Setting::Refresh, 1), // High, Low
];

/// The acts are ONE list; the macro declares the enum, `ALL` (declaration order) and `code` (= the
/// index in `ALL`, the number the console `SETUP3?` reply names an item-box note's act by), so a new act cannot get a
/// code without being in `ALL` (before: a hand-kept `ALL` and a hand-numbered `code` could drift, `from_code` None).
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
    /// The Shot key (`app::key_route::route_of`): the Save -> File -> Image save with the File Type setting ignored
    /// (manual: the Shot key saves the screen as a BMP on every screen).
    SaveImage,
    DefaultSetting,
    FactorySetting,
    SelfCal,
    About,
    /// The new app's firmware-upgrade entry (= console ARM).
    Upgrade,
    /// A press on the Upgrade item while armed (= console DISARM; no confirm: the safe direction).
    UpgradeDisarm,
    /// No action, the key of the lane-1 owner note ("FFT off" on the Math item, "Math off" on the FFT
    /// item): choosing one owner of span lane 1 switches the previous one off (chan_math::LaneOwner).
    Lane1,
    /// Save > File with Type Log csv: F4 starts the data log (the file LOG<n>.CSV).
    LogStart,
    /// F4 while the log runs: stops it (rows flushed, file cut to length).
    LogStop,
    /// No action, the key of the "Mask off" note on the Hold item (a Setup change left Mask,
    /// hold::Hold::take_mask_off).
    Hold,
    /// HOR page 3 "Segments" changed (`UserSettings::seg_choice`): the fw copies the choice into
    /// `Setup::segments` and re-applies (it takes effect at the next record start).
    Segments,
    /// HOR page 3 "Segment" pressed while held: select the next segment (+1, wrapping at the count shown by
    /// `Menu::segments` finished); the fw routes it to `Acquire::select_segment` and sets `MenuInputs::segments` again.
    SegmentNext,
    /// Measure > Bode "Go": the menu set `UserSettings::bode_running` and took the Trend lane; the app starts
    /// the sweep on its next measure tick (app::bode). No fw action.
    BodeGo,
    /// F4 while the sweep runs: clears the run bit (the app stops it and restores the generator frequency).
    BodeStop,
    /// The decode event list (Measure > Decode page 2 List On) takes the arrows: Up / Down one row, Left / Right one
    /// page (64 rows), Left + Right jumps the window to the selected frame (its first sample in the screen centre).
    /// The fw moves `Menu::list_cursor` within the job's entry count (decode_table::Cursor::moved).
    ListUp,
    ListDown,
    ListPageUp,
    ListPageDown,
    ListJump,
    /// Measure > Decode page 2 Export: the whole event list to DECODE.CSV (one re-decode per 64 rows).
    DecodeExport,
    /// Measure > Bode page 2 Export: the sweep's points to BODE.CSV (files::bode_csv, rows read from the Trend ring).
    BodeExport,
    /// Measure > FFT page 3 Export: the held view's columns and peak table to FFT.CSV.
    FftExport,
    /// System > System > Unsafe drive: restart into the bootloader's USB drive (the one the
    /// System key at power-on starts), where the host has the whole drive and no app writes.
    Unsafe,
    /// System page 2 Restore (shown while SYSTEM/TABLE.BIN differs or is missing, `UserSettings::table_restore`): the fw
    /// writes the file again from this scope's calibration (`fw::drive::restore_table`).
    Restore,
}

impl Act {
    /// The act's number = its index in `ALL`.
    pub const fn code(self) -> u8 {
        self as u8
    }

    /// The act writes to the drive (a file, a REF or a setting slot): the fw refuses it while the battery is low or the
    /// USB host has just written. Exhaustive, so a new act must answer.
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
            | Act::Upgrade
            | Act::UpgradeDisarm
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
            | Act::Unsafe => false,
        }
    }

    /// The act with number `code`, None = no such act.
    pub fn from_code(code: u8) -> Option<Act> {
        Self::ALL.get(code as usize).copied()
    }
}

/// What the Upgrade item shows: the bootloader's update flag (status page word 2) in `MenuInputs::upgrade`, from
/// three writers: `effects` on a written flag, the fw after a console ARM/DISARM, and the fw's poll (an arm from an
/// earlier boot, a flag changed elsewhere).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum UpgradeState {
    Idle,
    Armed,
    /// The flag word is neither 0/erased nor 1 (unknown bootloader state).
    Error,
}

/// What a key press did (for the instrument and the redraw).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Event {
    /// The key is not a menu key in this state (the caller handles it: arrows, RUN/STOP, Auto, ...).
    Ignored,
    /// The bar changed (opened, page, submenu, closed, confirm prompt): redraw only.
    Redraw,
    Set(Setting, u8),
    /// A Math / Invert / Trend field was pressed (a packed `UserSettings` field, no `Setting`): the menu choices apply
    /// again (the channel enables follow). The console `KEY` reply names this, not a setting that was not touched.
    Reapply,
    /// A Measure > FFT item was pressed: its next option goes into the FFT view config (the owner, shadow::set_fft_view;
    /// app::controls::fft_item_store) and the menu choices apply. A one-byte payload, as `Set` (a wide `Event` makes every
    /// compare in the fw main loop larger: fast-flash margin).
    Fft(fpgamap::fft::MenuItem),
    /// Up in the peek list of a Measure > FFT item with more than two options: its previous option
    /// (`MenuItem::prev_option`) into the FFT view config, as `Fft` otherwise (one byte, `Event` keeps its size).
    FftBack(fpgamap::fft::MenuItem),
    Do(Act),
}

/// The packed field an `Item::Field` edits.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Field {
    Fft(fpgamap::fft::MenuItem),
    Decode(fpgamap::decode_menu::DecodeItem),
    /// Measure > Auto > Show: Off / On / Stats / All (`UserSettings::show`, not saved beyond MeasureOn).
    Show,
    /// CH1 / CH2 page 2 Math: Off / A+B / A-B / AxB / LPF1 / LPF2 (`UserSettings::math`, not saved): the Math trace owns
    /// span lane 1 (fpgamap::shadow::Shadow::set_math).
    Math,
    /// CH1 / CH2 page 3 Cutoff of the Math LPF (`UserSettings::math_cutoff`, not saved): the -3 dB point as a fraction of
    /// the sample rate (chan_math::CUTOFF_OPTIONS); applies while Math is LPF1 / LPF2.
    MathCutoff,
    /// CH1 / CH2 page 2 Invert: Off / On of the channel (`UserSettings::invert`, not saved): negated ADC
    /// gain in the front end (fpgamap::fe::front_end), the zero marker stays.
    Invert(ChannelId),
    /// HOR page 2 Hold: Normal / Average / Envelope / Persist (`UserSettings::hold`, not saved): the display
    /// hold of the span frames (fpgamap::shadow::Shadow::set_hold).
    Hold,
    /// HOR page 2 On fail (`UserSettings::on_fail_stop`, not saved): Count / Stop, shown in F1 while Hold =
    /// Mask (`shown_page_for`).
    OnFail,
    /// HOR page 3 Segments: Off / 2 / 4 / 8 / 16 (`UserSettings::seg_choice`, not saved), shown clamped to
    /// the effective count (`MenuInputs::segments`).
    Segments,
    /// HOR page 3 Segment: "k/N", a press selects the next one, only while a segmented record is held.
    Segment,
    /// Measure > Auto > Trend: Off / On (`UserSettings::trend`, not saved): the first chosen type's trend owns
    /// span lane 1 (fpgamap::shadow::Shadow::set_trend), switching Math / the FFT view off.
    Trend,
    /// Measure > Bode Start, Stop, Points (`UserSettings::bode`, not saved; fpgamap::bode).
    Bode(BodeItem),
    /// Measure > Decode page 2 List: Off / On (`UserSettings::decode_list`, not saved): the event list table.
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
        options: &'static [&'static str],
    },
    /// One of several slots of one setting (cursor A / B / AB): highlighted while selected.
    Radio {
        title: &'static str,
        setting: Setting,
        value: u8,
    },
    /// A Measure > FFT or Measure > Decode item: each press selects the next option of that field;
    /// the value lives in the FFT menu options the caller passes in and in `UserSettings::decode`, not in a `Setting` (not in the
    /// saved-settings record). One variant for both: a second `Item` variant grew the hot main loop by 1.4 KB.
    Field {
        title: &'static str,
        item: Field,
        options: &'static [&'static str],
    },
    /// A long list opened as a popup on its first press: the highlighted entry is `setting`, the checked
    /// entries are `UserSettings::measures` (Measure > Auto > Type).
    Checklist {
        title: &'static str,
        setting: Setting,
        options: &'static [&'static str],
    },
    /// `confirm` = a second press of the same key carries it out (manual: Default F3 twice, Factory F2 twice).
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
    DecodeOff,
    DecodeSetup,
    DecodeSetupI2c,
    DecodeSetupSpi,
    DecodeSetupCan,
    DecodeSetupLin,
    DecodeSetupDmx,
    DecodeSetupOnewire,
    DecodeSetupNec,
    DecodeSetupModbus,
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

const ON_OFF: &[&str] = &["On", "Off"];
const OFF_ON: &[&str] = &["Off", "On"];
const CH_SRC: &[&str] = &["CH1", "CH2"];
/// The FFT view's options after a press of `item` (`back`: its peek Up step).
pub(crate) fn fft_after(
    fft: fpgamap::fft::MenuOptions,
    item: fpgamap::fft::MenuItem,
    math_on: bool,
    back: bool,
) -> fpgamap::fft::MenuOptions {
    item.put(
        fft,
        if back { item.prev_option(fft, math_on) } else { item.next_option(fft, math_on) },
    )
}

/// The FFT view's Source is the Math stream (the Math option is its op: FFT and Math stay on together).
pub(super) fn fft_of_math(fft: fpgamap::fft::MenuOptions) -> bool {
    fpgamap::fft::MenuItem::Source.get(fft) == 2
}

/// The FFT view shows CH1+CH2 (Source option 3).
pub(super) fn fft_of_both(fft: fpgamap::fft::MenuOptions) -> bool {
    fpgamap::fft::MenuItem::Source.get(fft) == 3
}

/// The FFT view is on.
pub(super) fn fft_on(fft: fpgamap::fft::MenuOptions) -> bool {
    fpgamap::fft::MenuItem::OnOff.get(fft) == 1
}

/// Measure / FFT Source: the channels and the Math stream (chan_math, needs the Math item on).
const CH_MATH_SRC: &[&str] = &["CH1", "CH2", "Math"];
/// The FFT item's Source options (Measure Source keeps CH_MATH_SRC).
const FFT_SRC: &[&str] = &["CH1", "CH2", "Math", "CH1+CH2"];
const COUPLING: &[&str] = &["DC", "AC", "Ground"];
/// Feature decision (memory feature-decisions): 10X probe only, 1X = the probe switch position; then the current
/// probes by their output scale (user::PROBE_FACTOR order): the readouts of that channel are in A.
const PROBE: &[&str] = &["1X", "10X", "1mV/A", "10mV/A", "100mV/A", "1V/A"];
const BANDWIDTH: &[&str] = &["Full", "20MHz"];
/// The measurement types (Kind::ALL order): the one name table `measure_view::TYPE_NAMES` (fresh, a type's
/// list entry and readout label are one name).
pub const MEASURE_TYPES: &[&str] = &crate::measure_view::TYPE_NAMES;
/// The Type popup's entries: the types, then "Clear all" (no type checked).
/// The last entry is no type: it has no bit in the measures mask and no box.
pub(super) const MEASURE_LIST: [&str; 17] = {
    let n = crate::measure_view::TYPE_NAMES;
    [
        n[0],
        n[1],
        n[2],
        n[3],
        n[4],
        n[5],
        n[6],
        n[7],
        n[8],
        n[9],
        n[10],
        n[11],
        n[12],
        n[13],
        n[14],
        n[15],
        "Clear all",
    ]
};
const _: () = assert!(MEASURE_LIST.len() == MEASURE_TYPES.len() + 1);
pub(super) const SLOTS_8: &[&str] = &["1", "2", "3", "4", "5", "6", "7", "8"];
/// What the File no. item shows (index = Type wave/image, then the number - 1; same order as `SLOTS_8`).
pub(crate) const FILE_NAMES: [[&str; 8]; 3] = [
    ["WAVE1", "WAVE2", "WAVE3", "WAVE4", "WAVE5", "WAVE6", "WAVE7", "WAVE8"],
    ["IMAGE1", "IMAGE2", "IMAGE3", "IMAGE4", "IMAGE5", "IMAGE6", "IMAGE7", "IMAGE8"],
    ["LOG1", "LOG2", "LOG3", "LOG4", "LOG5", "LOG6", "LOG7", "LOG8"],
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
                        options: fpgamap::chan_math::MATH_OPTIONS,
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
                        options: fpgamap::chan_math::CUTOFF_OPTIONS,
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
pub const SEGMENTS_OPTIONS: [&str; 5] = ["Off", "2", "4", "8", "16"];

/// HOR page 3 Low-pass options, index = k of the FPGA's acquisition low-pass (0 = Off): the -3 dB corner of the two
/// cascaded 2^k boxcars with one channel on (SINGLE: the 250 MSa/s a / b sequence) and with both on (DUAL: half).
/// `shown_page_for` shows the DUAL table with both channels on; both have 5 options (`value_max`).
pub const LOW_PASS_SINGLE: [&str; 5] = ["Off", "45MHz", "20MHz", "10MHz", "5MHz"];
pub const LOW_PASS_DUAL: [&str; 5] = ["Off", "22MHz", "10MHz", "5MHz", "2.5MHz"];

pub static HOR: MenuDef = MenuDef {
    id: MenuId::Hor,
    name: "HOR",
    pages: &[
        [
            Item::Choice {
                title: "Acquisition",
                setting: Setting::Acquisition,
                options: &["Sample", "Peak", "HiRes", "ETS"],
            }, // ETS: fpgamap hold_ets.rs
            Item::Choice {
                title: "Length",
                setting: Setting::RecordLength,
                options: &["4K", "8K", "32K", "64K"],
            },
            Item::Choice { title: "XY mode", setting: Setting::XyMode, options: OFF_ON },
            Item::Next,
        ],
        [
            // The "Refresh High/Low" item is not shown: nothing in the fw reads it.
            Item::Action { title: "Hor", label: "Center", act: Act::HorCenter, confirm: false },
            Item::Choice { title: "Counter", setting: Setting::Counter, options: OFF_ON },
            // F3 = the only empty HOR 2/2 slot
            Item::Field { title: "Hold", item: Field::Hold, options: &fpgamap::hold::HOLD_OPTIONS },
            Item::Next,
        ],
        // Segmented memory
        [
            Item::Field { title: "Segments", item: Field::Segments, options: &SEGMENTS_OPTIONS },
            Item::Field { title: "Segment", item: Field::Segment, options: &["-"] },
            Item::Choice {
                title: "Low-pass",
                setting: Setting::AcqLowPass,
                options: &LOW_PASS_SINGLE,
            },
            Item::Next,
        ],
    ],
};

/// The two pages of a Decode menu: the protocol item, the input item, Setup >; Format, List (the event list table),
/// Export (DECODE.CSV).
macro_rules! decode_menu_pages {
    ($input:expr, $input_options:expr, $setup:expr) => {
        [
            [
                Item::Field {
                    title: "Decode",
                    item: Field::Decode(DecodeItem::Decode),
                    options: &[
                        "Off", "UART", "I2C", "SPI", "CAN", "LIN", "DMX", "1-Wire", "NEC", "Modbus",
                    ],
                },
                Item::Field {
                    title: $input,
                    item: Field::Decode(DecodeItem::Input),
                    options: $input_options,
                },
                Item::Sub { title: "Setup", menu: $setup },
                Item::Next,
            ],
            // page 2: the display and the output of the decoded frames (event list)
            [
                Item::Field {
                    title: "Format",
                    item: Field::Decode(DecodeItem::Format),
                    options: &["Hex", "ASCII", "Dec"],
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

macro_rules! decode_menu {
    ($id:ident, $input:expr, $input_options:expr, $setup:expr) => {
        MenuDef {
            id: MenuId::$id,
            name: "Decode",
            pages: &decode_menu_pages!($input, $input_options, $setup),
        }
    };
}

/// Measure key (two pages: F1 Auto, F2 Cursor, F3 FFT; page 2 F1 Decode, F2 Bode): F1 automatic measurement, F2 cursor measurement (manual 'Press [Measure] and the F1/F2 key'; the panel
/// has no Cursor key).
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
        // The frequency response (gain CH2 / CH1 over a generator sweep, plotted in the Trend lane)
        [
            Item::Sub { title: "Decode", menu: &MEASURE_DECODE },
            Item::Sub { title: "Bode", menu: &BODE },
            Item::Empty,
            Item::Next,
        ],
    ],
};

/// Measure > Decode: Decode Off / UART / I2C / SPI / CAN / LIN, Input(s), Setup >, Format.
/// One menu per protocol (the Input item and the Setup differ): `MEASURE_DECODE` is the UART one and the target of the
/// Measure menu's Decode slot; opening it and every press on the Decode item swap in `decode_def` of the chosen
/// protocol (`DECODE_MENUS`, indexed by `Protocol`).
pub static MEASURE_DECODE: MenuDef = decode_menu!(MeasureDecode, "Input", CH_SRC, &DECODE_SETUP);
static DECODE_I2C: MenuDef =
    decode_menu!(DecodeI2c, "Inputs", &["SCL1 SDA2", "SCL2 SDA1"], &DECODE_SETUP_I2C);
static DECODE_SPI: MenuDef =
    decode_menu!(DecodeSpi, "Inputs", &["CLK1 DATA2", "CLK2 DATA1"], &DECODE_SETUP_SPI);
static DECODE_CAN: MenuDef = decode_menu!(DecodeCan, "Input", CH_SRC, &DECODE_SETUP_CAN);
static DECODE_LIN: MenuDef = decode_menu!(DecodeLin, "Input", CH_SRC, &DECODE_SETUP_LIN);
static S7_DEC_DMX_PAGES: [[Item; 4]; 2] = decode_menu_pages!("Input", CH_SRC, &DECODE_SETUP_DMX);
static DECODE_DMX: MenuDef =
    MenuDef { id: MenuId::DecodeDmx, name: "Decode", pages: &S7_DEC_DMX_PAGES };
static S7_DEC_ONEWIRE_PAGES: [[Item; 4]; 2] =
    decode_menu_pages!("Input", CH_SRC, &DECODE_SETUP_ONEWIRE);
static DECODE_ONEWIRE: MenuDef =
    MenuDef { id: MenuId::DecodeOnewire, name: "Decode", pages: &S7_DEC_ONEWIRE_PAGES };
static S7_DEC_NEC_PAGES: [[Item; 4]; 2] = decode_menu_pages!("Input", CH_SRC, &DECODE_SETUP_NEC);
static DECODE_NEC: MenuDef =
    MenuDef { id: MenuId::DecodeNec, name: "Decode", pages: &S7_DEC_NEC_PAGES };
static S7_DEC_MODBUS_PAGES: [[Item; 4]; 2] =
    decode_menu_pages!("Input", CH_SRC, &DECODE_SETUP_MODBUS);
static DECODE_MODBUS: MenuDef =
    MenuDef { id: MenuId::DecodeModbus, name: "Decode", pages: &S7_DEC_MODBUS_PAGES };
/// The Decode menus by protocol (`fpgamap::decode_menu::Protocol` discriminant).
pub static DECODE_MENUS: [&MenuDef; 9] = [
    &MEASURE_DECODE,
    &DECODE_I2C,
    &DECODE_SPI,
    &DECODE_CAN,
    &DECODE_LIN,
    &DECODE_DMX,
    &DECODE_ONEWIRE,
    &DECODE_NEC,
    &DECODE_MODBUS,
];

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
            options: &["Off", "UART", "I2C", "SPI", "CAN", "LIN", "DMX", "1-Wire", "NEC", "Modbus"],
        },
        Item::Field {
            title: "Format",
            item: Field::Decode(DecodeItem::Format),
            options: &["Hex", "ASCII", "Dec"],
        },
        Item::Empty,
        Item::Empty,
    ]],
};

/// The Decode menu for options `o`: `DECODE_OFF` while the on bit is clear (also for an old saved off + LIN value), else the
/// menu of the protocol in use.
pub fn decode_def(o: fpgamap::decode_menu::DecodeOptions) -> &'static MenuDef {
    if fpgamap::decode_menu::DecodeItem::Decode.get(o) == 0 {
        &DECODE_OFF
    } else {
        DECODE_MENUS[fpgamap::decode_menu::protocol(o) as usize]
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
            options: &DEC_BAUD_NAMES,
        },
        Item::Field { title: "Bits", item: Field::Decode(DecodeItem::Bits), options: &["8", "7"] },
        Item::Field {
            title: "Parity",
            item: Field::Decode(DecodeItem::Parity),
            options: &["None", "Even", "Odd"],
        },
        Item::Empty,
    ]],
};

/// The one page of a Setup menu with nothing to set up. The name keeps the `S7_DEC_` pattern: fw/memory.x
/// places these page statics.
static S7_DEC_EMPTY_SETUP_PAGES: [[Item; 4]; 1] = [[Item::Empty; 4]];

/// I2C has nothing to set up (its Setup item shows "-").
static DECODE_SETUP_I2C: MenuDef =
    MenuDef { id: MenuId::DecodeSetupI2c, name: "I2C setup", pages: &S7_DEC_EMPTY_SETUP_PAGES };

static DECODE_SETUP_SPI: MenuDef = MenuDef {
    id: MenuId::DecodeSetupSpi,
    name: "SPI setup",
    pages: &[[
        Item::Field {
            title: "Clock edge",
            item: Field::Decode(DecodeItem::SpiEdge),
            options: &["Rising", "Falling"],
        },
        Item::Field {
            title: "Bit order",
            item: Field::Decode(DecodeItem::SpiOrder),
            options: &["MSB", "LSB"],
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
            options: &["10k", "20k", "50k", "100k", "125k", "250k", "500k", "1M"],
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

/// DMX512 has nothing to set up (250 kbit/s, 8N2 fixed).
static DECODE_SETUP_DMX: MenuDef =
    MenuDef { id: MenuId::DecodeSetupDmx, name: "DMX setup", pages: &S7_DEC_EMPTY_SETUP_PAGES };

/// 1-Wire has nothing to set up (standard speed timing).
static DECODE_SETUP_ONEWIRE: MenuDef = MenuDef {
    id: MenuId::DecodeSetupOnewire,
    name: "1-Wire setup",
    pages: &S7_DEC_EMPTY_SETUP_PAGES,
};

/// NEC IR has nothing to set up (562 us timing, idle-high receiver output).
static DECODE_SETUP_NEC: MenuDef =
    MenuDef { id: MenuId::DecodeSetupNec, name: "NEC setup", pages: &S7_DEC_EMPTY_SETUP_PAGES };

/// Modbus RTU: the UART's baud and parity (8 data bits fixed).
static S7_DEC_MODBUS_SETUP_PAGES: [[Item; 4]; 1] = [[
    Item::Field { title: "Baud", item: Field::Decode(DecodeItem::Baud), options: &DEC_BAUD_NAMES },
    Item::Field {
        title: "Parity",
        item: Field::Decode(DecodeItem::Parity),
        options: &["None", "Even", "Odd"],
    },
    Item::Empty,
    Item::Empty,
]];
static DECODE_SETUP_MODBUS: MenuDef = MenuDef {
    id: MenuId::DecodeSetupModbus,
    name: "Modbus setup",
    pages: &S7_DEC_MODBUS_SETUP_PAGES,
};

/// LIN: the first 8 of the list (bit 14 is the SPI order there).
static DEC_BAUD_NAMES_LIN: &[&str] = DEC_BAUD_NAMES.split_at(8).0;
/// UART / Modbus: the LIN list, then 230400 .. 2M (`decode_menu::BAUDS`). A named static (not a
/// const) so the names are one read-only table that fw/memory.x places cold (`DEC_BAUD_NAMES*`; the
/// strings follow in the cold link order): read only while a Decode menu is open.
static DEC_BAUD_NAMES: [&str; 16] = [
    "1200", "2400", "4800", "9600", "19200", "38400", "57600", "115200", "230400", "250000",
    "460800", "500000", "921600", "1000000", "1500000", "2000000",
];

pub static MEASURE_AUTO: MenuDef = MenuDef {
    id: MenuId::MeasureAuto,
    name: "Auto measure",
    pages: &[[
        Item::Field { title: "Show", item: Field::Show, options: &["Off", "On", "Stats", "All"] },
        Item::Choice { title: "Source", setting: Setting::MeasureSource, options: CH_MATH_SRC },
        Item::Checklist { title: "Type", setting: Setting::MeasureType, options: MEASURE_TYPES },
        Item::Field { title: "Trend", item: Field::Trend, options: OFF_ON },
    ]],
};

/// Measure > FFT: the view fields (three pages); the FFT is always the 16K take (Depth::S16K via menu_choices; K8..K1 stay console-only); a running roll record has no FFT, the held one has the 16K FFT.
pub static MEASURE_FFT: MenuDef = MenuDef {
    id: MenuId::MeasureFft,
    name: "FFT",
    pages: &[
        [
            Item::Field {
                title: "FFT",
                item: Field::Fft(fpgamap::fft::MenuItem::OnOff),
                options: OFF_ON,
            },
            Item::Field {
                title: "Source",
                item: Field::Fft(fpgamap::fft::MenuItem::Source),
                options: FFT_SRC,
            },
            Item::Field {
                title: "Window",
                item: Field::Fft(fpgamap::fft::MenuItem::Window),
                options: &["Hann", "Rect", "Flat top"],
            },
            Item::Next,
        ],
        [
            Item::Field {
                title: "Mode",
                item: Field::Fft(fpgamap::fft::MenuItem::Mode),
                options: &["Normal", "Average", "Max hold"],
            },
            Item::Field {
                title: "Zoom",
                item: Field::Fft(fpgamap::fft::MenuItem::Zoom),
                options: &["x1", "x2", "x4", "x8"],
            },
            Item::Field {
                title: "Unit",
                item: Field::Fft(fpgamap::fft::MenuItem::Unit),
                options: &["dB", "Linear", "dBV"],
            },
            Item::Next,
        ],
        [
            Item::Field {
                title: "Peaks",
                item: Field::Fft(fpgamap::fft::MenuItem::Peaks),
                options: OFF_ON,
            },
            Item::Action { title: "Export", label: "CSV", act: Act::FftExport, confirm: false },
            Item::Empty,
            Item::Next,
        ],
    ],
};

/// Measure > Bode (fpgamap::bode): log sweep Start .. Stop in Points steps of the own generator, the gain
/// CH2 / CH1 at each step in the Trend lane (+20 dB top .. -60 dB bottom, 10 dB / div). Page 1 Start / Stop / Points, page 2 F1 Go / Stop, F2 Export (BODE.CSV).
pub static BODE: MenuDef = MenuDef {
    id: MenuId::Bode,
    name: "Bode",
    pages: &[
        [
            Item::Field {
                title: "Start",
                item: Field::Bode(BodeItem::Start),
                options: &BODE_START_TEXT,
            },
            Item::Field {
                title: "Stop",
                item: Field::Bode(BodeItem::Stop),
                options: &BODE_STOP_TEXT,
            },
            Item::Field {
                title: "Points",
                item: Field::Bode(BodeItem::Points),
                options: &["50", "100", "150", "300"],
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

/// The Start / Stop options (fpgamap::bode::START_HZ / STOP_HZ): no gap.
const BODE_START_TEXT: [&str; 5] = ["10Hz", "100Hz", "1kHz", "10kHz", "100kHz"];
const BODE_STOP_TEXT: [&str; 6] = ["1kHz", "10kHz", "100kHz", "1MHz", "10MHz", "25MHz"];
const _: () = assert!(
    BODE_START_TEXT.len() == fpgamap::bode::START_HZ.len()
        && BODE_STOP_TEXT.len() == fpgamap::bode::STOP_HZ.len()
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
            options: &["None", "CH1 V", "CH2 V", "Time"],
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
                options: &["DC", "AC"],
            },
            Item::Choice {
                title: "Type",
                setting: Setting::TriggerMode,
                options: &["Auto", "Normal", "Single"],
            },
            Item::Next,
        ],
        [
            Item::Choice {
                title: "Slope",
                setting: Setting::TriggerSlope,
                options: &["Rising", "Falling"],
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
        // The trigger types; `visible` hides what the type does not use. Pages 3 / 4: at most 3 + 2 items of the 5 (Slope shows all of them).
        [
            Item::Choice { title: "Mode", setting: Setting::TriggerType, options: TRIG_MODES },
            Item::Choice {
                title: "Cond",
                setting: Setting::TriggerCondition,
                options: TRIG_CONDITIONS,
            },
            Item::Choice { title: "Time", setting: Setting::TriggerTime, options: &TRIG_TIME_TEXT },
            Item::Next,
        ],
        // Page 4 = Band, Holdoff; page 5 (Mode Serial only, `visible`; Next skips it for every other mode) = the
        // "Serial" sub menu (the value needs up to 5 pages of its own).
        [
            Item::Choice { title: "Band", setting: Setting::TriggerBand, options: &TRIG_BAND_TEXT },
            Item::Choice {
                title: "Holdoff",
                setting: Setting::TriggerHoldoff,
                options: &TRIG_HOLDOFF_TEXT,
            },
            Item::Empty,
            Item::Next,
        ],
        [Item::Sub { title: "Serial", menu: &TRIG_SERIAL }, Item::Empty, Item::Empty, Item::Next],
    ],
};

/// TRIG > Serial P1 Protocol | ID Std/Ext (CAN; I2C: R/W in its slot) | Data Off/On;
/// P2 Digit 7 | Digit 6; P3 Digit 5 | Digit 4 | Digit 3; P4 Digit 2 | Digit 1 | Digit 0; P5 Data hi | Data lo. What a
/// protocol / image does not use is hidden by `serial_page` and the page re-packs; Next skips an empty page.
pub static TRIG_SERIAL: MenuDef = MenuDef {
    id: MenuId::TrigSerial,
    name: "Serial",
    pages: &[
        [
            TRIG_PROTOCOL,
            Item::Choice { title: "ID", setting: Setting::TriggerIdExt, options: &["Std", "Ext"] },
            TRIG_DATA_ON,
            Item::Next,
        ],
        [
            Item::Choice {
                title: "Digit 7",
                setting: Setting::TriggerDigit7,
                options: &["0", "1"],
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
            Item::Choice { title: "Digit 2", setting: Setting::TriggerDataHi, options: NIBBLES },
            Item::Choice { title: "Digit 1", setting: Setting::TriggerDataMid, options: NIBBLES },
            Item::Choice { title: "Digit 0", setting: Setting::TriggerDataLo, options: NIBBLES },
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

/// TRIG > Serial page 1 "Data" (CAN data byte 1, UART byte 2, I2C data byte).
const TRIG_DATA_ON: Item =
    Item::Choice { title: "Data", setting: Setting::TriggerDataOn, options: &["Off", "On"] };
/// TRIG > Serial page 1 slot 2 for I2C (in place of ID; `serial_page`).
pub const TRIG_RW: Item = Item::Choice {
    title: "R/W",
    setting: Setting::TriggerRw,
    options: &["Either", "Write", "Read"],
};

/// TRIG > Serial page 1 F1: the serial trigger's protocol = the decode protocol bits (one source,
/// `DecodeItem::Protocol`; the decode on bit stays), so it is settable with decode Off.
pub const TRIG_PROTOCOL: Item = Item::Field {
    title: "Protocol",
    item: Field::Decode(DecodeItem::Protocol),
    options: &["UART", "I2C", "SPI", "CAN", "LIN", "DMX"],
};

/// Index of the TRIG page with the "Serial" sub menu (Mode Serial only).
pub const TRIG_SERIAL_PAGE: u8 = 4;
/// The hex nibble options of the serial value.
pub const NIBBLES: &[&str] =
    &["0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "A", "B", "C", "D", "E", "F"];

/// Mode options, index = `acq::TrigKind` (= `Setting::TriggerType`). Serial is refused unless the image has it and the
/// decode protocol's lanes are on (`UserSettings::set` stores Edge then).
pub const TRIG_MODES: &[&str] = &["Edge", "Pulse", "Timeout", "Runt", "Slope", "Window", "Serial"];
/// Condition options: false = longer than the time, true = shorter (`acq::TrigQual::shorter`).
pub const TRIG_CONDITIONS: &[&str] = &["Longer", "Shorter"];

/// Option text built at compile time from the tables of `fpgamap::acq` (one option per index; the values are typed once,
/// there): the bytes and the used length.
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

/// "20ns" .. "500ms", "1s", "20s" of a time in ns (the 1-2-5 table is whole in its unit); no space between number and
/// unit (`note::UNIT_GAP`). The micro prefix is `main_chrome::CHROME_PREFIX`, as in the header readouts: "500μs"
/// (U+03BC, a glyph of the menu face).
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
    let mut t = ([0u8; 8], 0);
    put_num(&mut t, ns / div);
    put_str(&mut t, UNIT_GAP.as_bytes());
    put_str(&mut t, prefix);
    put_str(&mut t, b"s");
    t
}

/// "0.5div", "1div", "2div", "4div": band index b is 2^b half divisions (`acq::band_codes`); "div" is a unit, so it
/// follows the number without a space (`note::UNIT_GAP`).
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

static TIME_BYTES: [Txt; TRIG_TIMES] = {
    let mut o = [([0u8; 8], 0); TRIG_TIMES];
    let mut i = 0;
    while i < TRIG_TIMES {
        o[i] = time_txt(trig_time_ns(i));
        i += 1;
    }
    o
};
static BAND_BYTES: [Txt; TRIG_BANDS] = {
    let mut o = [([0u8; 8], 0); TRIG_BANDS];
    let mut i = 0;
    while i < TRIG_BANDS {
        o[i] = band_txt(i);
        i += 1;
    }
    o
};

/// Time options, index = `Setting::TriggerTime` (`acq::TRIG_TIMES` entries).
pub static TRIG_TIME_TEXT: [&str; TRIG_TIMES] = strs(&TIME_BYTES);
/// Band options, index = `Setting::TriggerBand` (`acq::TRIG_BANDS` entries).
pub static TRIG_BAND_TEXT: [&str; TRIG_BANDS] = strs(&BAND_BYTES);
/// Holdoff options, index = `Setting::TriggerHoldoff`: Off, then every time (`acq::TRIG_HOLDOFFS` entries).
pub static TRIG_HOLDOFF_TEXT: [&str; TRIG_HOLDOFFS] = {
    let mut o = ["Off"; TRIG_HOLDOFFS];
    let mut i = 1;
    while i < TRIG_HOLDOFFS {
        o[i] = TRIG_TIME_TEXT[i - 1];
        i += 1;
    }
    o
};

pub static SAVE_SETTING: MenuDef = MenuDef {
    id: MenuId::SaveSetting,
    name: "Setting",
    pages: &[[
        Item::Choice {
            title: "Target",
            setting: Setting::SaveSlot,
            options: &["S1", "S2", "S3", "S4", "S5", "S6", "S7", "S8"],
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
            options: &["R1", "R2", "R3", "R4"],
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
            options: &["Wave csv", "Image bmp", "Log csv"],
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

/// The Save overlay of the GEN screen: Setting and Reference are scope-only and hidden; F3 the
/// file number of the image file, F4 the screenshot (`Act::SaveImage`: the Shot key's save, File Type ignored).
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
pub const AUTO_DIM: &[&str] = &["Off", "15s", "30s", "60s"];

pub static SYSTEM_DISPLAY: MenuDef = MenuDef {
    id: MenuId::SystemDisplay,
    name: "Display",
    pages: &[
        [
            Item::Choice {
                title: "Brightness",
                setting: Setting::Brightness,
                options: &["10%", "20%", "30%", "40%", "50%", "60%", "70%", "80%", "90%", "100%"],
            },
            Item::Choice {
                title: "Backlight",
                setting: Setting::BacklightTime,
                options: &["30s", "60s", "120s", "Unlimited"],
            },
            Item::Choice {
                title: "Menu time",
                setting: Setting::MenuTime,
                options: &["5s", "10s", "20s", "30s", "60s"],
            },
            Item::Next,
        ],
        [
            // Auto dim: after the chosen time without a key the backlight drops to a low level, on battery only.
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
    // One page: Shutdown, About, Upgrade, Unsafe drive, no Next. Feature decision (memory
    // feature-decisions): no CJK, English only, so no Language item.
    pages: &[[
        Item::Choice {
            title: "Shutdown",
            setting: Setting::ShutdownTime,
            options: &["10min", "30min", "60min", "Unlimited"],
        },
        Item::Action { title: "About", label: "", act: Act::About, confirm: false },
        Item::Action { title: "Upgrade", label: "", act: Act::Upgrade, confirm: true },
        Item::Action { title: "Unsafe", label: "drive", act: Act::Unsafe, confirm: true },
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
            // The "USB MSC/HID" item is not shown: the fw has one USB personality (its slot is Auto
            // dim).
            Item::Action { title: "Factory", label: "", act: Act::FactorySetting, confirm: true },
            // Manual p22 'perform automatic correction after confirming readiness'.
            Item::Action { title: "Self-cal", label: "", act: Act::SelfCal, confirm: true },
            Item::Empty,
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

/// Highest valid value of each setting from the menu tree (Choice: last option; Radio: highest slot value);
/// the `RETIRED` maximum for a retired setting, u8::MAX for any other setting no menu item shows.
pub fn value_max() -> [u8; SETTINGS] {
    fn walk(def: &MenuDef, max: &mut [Option<u8>; SETTINGS]) {
        for item in def.pages.iter().flatten() {
            let (setting, top) = match *item {
                Item::Choice { setting, options, .. }
                | Item::Checklist { setting, options, .. } => {
                    (setting, options.len().saturating_sub(1) as u8)
                }
                Item::Radio { setting, value, .. } => (setting, value),
                Item::Sub { menu, .. } => {
                    walk(menu, max);
                    continue;
                }
                _ => continue,
            };
            let m = &mut max[setting as usize];
            *m = Some(m.map_or(top, |old| old.max(top)));
        }
    }
    let mut max = [None; SETTINGS];
    for (_, def) in TOP {
        walk(def, &mut max);
    }
    for (setting, top) in RETIRED {
        max[setting as usize].get_or_insert(top);
    }
    // Shown by `shown_page_for` only (no static page item)
    for item in [LOG_INTERVAL, TRIG_RW] {
        if let Item::Choice { setting, options, .. } = item {
            max[setting as usize] = Some(options.len() as u8 - 1);
        }
    }
    max.map(|m| m.unwrap_or(u8::MAX))
}

/// Replace all option values of `u` (loaded or recalled settings), each clamped to its menu item's range (a record from
/// another build never leaves an index past the options); the open menu path stays.
pub fn load_values(u: &mut UserSettings, values: &[u8; SETTINGS]) {
    u.set_values(values, &value_max());
}

/// After a Shot-key image save: File no. advances by one, 8 wraps to 1, so quick shots do not overwrite each other.
pub fn advance_file_number(u: &mut UserSettings) {
    let n = u.get(Setting::FileNumber) as usize;
    u.set(Setting::FileNumber, ((n + 1) % SLOTS_8.len()) as u8);
}

/// Visible-if rules: false = the item is hidden in this state. One rule per hidden
/// case; every other item is always shown (the fw acts on each of them, see the
/// `no_menu_item_whose_setting_has_no_fw_reader` test).
pub fn visible(item: &Item, values: &[u8; SETTINGS]) -> bool {
    match *item {
        // Cursor A/B/AB hidden while Type is None (no line to select).
        Item::Radio { setting: Setting::CursorActive, .. } => {
            values[Setting::CursorType as usize] != 0
        }
        // File Source hidden for Type Image (option 1): the source applies to Wave only.
        Item::Choice { setting: Setting::FileSource, .. } => {
            values[Setting::FileKind as usize] == 0
        }
        // The trigger type's items (regmap_v3 row 0x3F, acq::TrigKind): Cond = pulse width, slope; Time =
        // pulse width, timeout, slope (runt and window ignore it); Band = runt, slope, window; Mode, Holdoff always.
        Item::Choice { setting: Setting::TriggerCondition, .. } => {
            matches!(
                TrigKind::from_index(values[Setting::TriggerType as usize]),
                TrigKind::Pulse | TrigKind::Slope
            )
        }
        Item::Choice { setting: Setting::TriggerTime, .. } => matches!(
            TrigKind::from_index(values[Setting::TriggerType as usize]),
            TrigKind::Pulse | TrigKind::Timeout | TrigKind::Slope
        ),
        Item::Choice { setting: Setting::TriggerBand, .. } => {
            TrigKind::from_index(values[Setting::TriggerType as usize]).banded()
        }
        // TRIG page 5 "Serial" (Mode Serial only); its items follow the protocol (`serial_page`).
        Item::Sub { menu, .. } if menu.id == MenuId::TrigSerial => {
            TrigKind::from_index(values[Setting::TriggerType as usize]) == TrigKind::Serial
        }
        _ => true,
    }
}

/// The four slots of `page` of `def` as the bar shows and the F keys act (a hidden item draws as Empty;
/// the page re-packs, so the shown items follow each other from F1 with no empty F-key between them). Empty
/// slots of the static page go to the end; the page switch stays on F4.
#[expect(
    clippy::explicit_counter_loop,
    reason = "n counts only the items kept by the filter and indexes the fixed four-item output; enumerate would count the skipped ones too"
)]
pub fn shown_page(def: &MenuDef, page: u8, values: &[u8; SETTINGS]) -> [Item; 4] {
    let src = &def.pages[page as usize];
    if def.id == MenuId::SaveGen {
        return *src; // the hidden items keep F3 / F4 where the scope Save menu has File
    }
    let mut out = [Item::Empty; 4];
    let mut n = 0;
    for item in src.iter().filter(|i| !matches!(i, Item::Empty | Item::Next) && visible(i, values))
    {
        out[n] = *item;
        n += 1;
    }
    if src[3] == Item::Next {
        out[3] = Item::Next;
    }
    out
}

/// HOR page 2's F1 item while Hold = Mask (the page has no free slot: it takes Hor Center's place there).
pub const HOR_ON_FAIL: Item =
    Item::Field { title: "On fail", item: Field::OnFail, options: &["Count", "Stop"] };

/// The Save > File items of Type Log csv (`shown_page_for`).
pub const LOG_INTERVAL: Item =
    Item::Choice { title: "Interval", setting: Setting::LogInterval, options: &LOG_INTERVAL_TEXT };
/// The Interval options of Log csv: number + unit, no gap (`note::UNIT_GAP`).
const LOG_INTERVAL_TEXT: [&str; 3] = ["1s", "10s", "60s"];
pub const LOG_START: Item =
    Item::Action { title: "Start", label: "", act: Act::LogStart, confirm: false };
/// System page 2 F3 while SYSTEM/TABLE.BIN differs or is missing (`shown_page_for`; the static page holds Empty there).
pub const TABLE_RESTORE: Item =
    Item::Action { title: "Restore", label: "TABLE.BIN", act: Act::Restore, confirm: true };
pub const LOG_STOP: Item =
    Item::Action { title: "Stop", label: "", act: Act::LogStop, confirm: false };

/// `shown_page` of the user's state: also the settings that are not `Setting` values (Hold = Mask puts
/// "On fail" in F1 of HOR page 2, in place of Hor Center, which is not shown meanwhile).
pub fn shown_page_for(def: &MenuDef, page: u8, u: &UserSettings) -> [Item; 4] {
    if def.id == MenuId::TrigSerial {
        return serial_page(page, u);
    }
    let mut out = shown_page(def, page, &u.values());
    let mask = fpgamap::hold::HoldMode::of(u.hold()) == fpgamap::hold::HoldMode::Mask;
    if mask && matches!(out[0], Item::Action { act: Act::HorCenter, .. }) {
        out[0] = HOR_ON_FAIL;
    }
    // Type Log csv (the page re-packed to Type, File no., Save): F3 = Interval, F4 = Start / Stop.
    if u.get(Setting::FileKind) == 2 && matches!(out[2], Item::Action { act: Act::SaveFile, .. }) {
        out[2] = LOG_INTERVAL;
        out[3] = if u.log_running() { LOG_STOP } else { LOG_START };
    }
    // Low-pass: the corner frequencies follow the channel count (both on = DUAL)
    for item in out.iter_mut() {
        if let Item::Choice { setting: Setting::AcqLowPass, title, .. } = *item {
            if u.acq_on() == [true; 2] {
                *item =
                    Item::Choice { title, setting: Setting::AcqLowPass, options: &LOW_PASS_DUAL };
            }
        }
    }
    // System page 2: F3 = Restore while TABLE.BIN differs or is missing
    if u.table_restore() && def.id == MenuId::System && page == 1 && out[2] == Item::Empty {
        out[2] = TABLE_RESTORE;
    }
    // Bode (page 2): F1 = Go, Stop while the sweep runs
    if u.bode_running() && matches!(out[0], Item::Action { act: Act::BodeGo, .. }) {
        out[0] = BODE_STOP;
    }
    out
}

/// A TRIG > Serial page as shown: ID Std/Ext = CAN; R/W (in ID's slot) =
/// I2C; Data = CAN / UART / I2C; Digit 7..3 = CAN Ext; Digit 2 = CAN; Data hi / lo =
/// Data On and shown. Re-packed from F1, F4 = Next.
#[expect(
    clippy::match_same_arms,
    reason = "the arms stay apart: each names its own case of the table, so a later change of one case does not silently change the other"
)]
fn serial_page(page: u8, u: &UserSettings) -> [Item; 4] {
    use fpgamap::decode_menu::Protocol as P;
    let p = fpgamap::decode_menu::protocol(u.decode());
    let can = p == P::Can;
    let data = matches!(p, P::Can | P::Uart | P::I2c);
    let mut out = [Item::Empty, Item::Empty, Item::Empty, Item::Next];
    let mut n = 0;
    for &item in &TRIG_SERIAL.pages[page as usize][..3] {
        let item = match item {
            Item::Choice { setting: Setting::TriggerIdExt, .. } if p == P::I2c => TRIG_RW,
            i => i,
        };
        let shown = match item {
            Item::Choice { setting, .. } => match setting {
                Setting::TriggerIdExt => can,
                Setting::TriggerDataOn => data,
                Setting::TriggerDigit3
                | Setting::TriggerDigit4
                | Setting::TriggerDigit5
                | Setting::TriggerDigit6
                | Setting::TriggerDigit7 => can && u.get(Setting::TriggerIdExt) == 1,
                Setting::TriggerDataHi => can,
                Setting::TriggerByteHi | Setting::TriggerByteLo => {
                    data && u.get(Setting::TriggerDataOn) == 1
                }
                _ => true,
            },
            Item::Empty => false,
            _ => true,
        };
        if shown {
            out[n] = item;
            n += 1;
        }
    }
    out
}

/// Whether `page` of `def` has an item to show in the user's state: the slots before the page switch, after
/// `visible` and `shown_page_for` (the serial page outside Mode Serial).
pub fn page_reachable(def: &MenuDef, page: u8, u: &UserSettings) -> bool {
    shown_page_for(def, page, u)[..3].iter().any(|i| *i != Item::Empty)
}

/// The "p/n" of the page switch: `n` counts the reachable pages of `def` only (Trigger: 2 to 5), `p` is the
/// 1-based position of `page` among them (test `trigger_page_label_counts_reachable_pages`).
pub fn page_label(def: &MenuDef, page: u8, u: &UserSettings) -> &'static str {
    label_of(page_pos(def, page, u))
}

/// (reachable pages of `def`, 0-based position of `page` among them): the numbers of `page_label` (the fresh menu
/// tab's dots).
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

/// The label of a (count, position) of `page_pos`.
pub(super) const fn label_of(count_pos: (u8, u8)) -> &'static str {
    match count_pos {
        (5, 0) => "1/5",
        (5, 1) => "2/5",
        (5, 2) => "3/5",
        (5, 3) => "4/5",
        (5, _) => "5/5",
        (4, 0) => "1/4",
        (4, 1) => "2/4",
        (4, 2) => "3/4",
        (4, _) => "4/4",
        (3, 0) => "1/3",
        (3, 1) => "2/3",
        (3, _) => "3/3",
        (_, 0) => "1/2",
        _ => "2/2",
    }
}
