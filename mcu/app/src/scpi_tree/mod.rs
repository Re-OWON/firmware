//! The SCPI instrument tree: the command set of the original firmware on an instrument. Handlers
//! get a `Remote` (scpi::Device::Run of one execute / resume: the Instrument plus safe borrows of
//! the App and the fw's per-message `Facts`) and push their changes as `Op` tags (state payloads
//! staged once per kind in `Pending`) in message order; a query reads the view overlaid with this
//! message's pending ops (":CH1:SCALe 1;:CH1:SCALe?" answers 1). The fw applies the queue after the
//! message (app::scpi_link::apply_ops), each op the way the key path does it. Reply formats: see
//! the doc of `TREE`.
use ::dmm::Group;
use core::fmt::Write;
use scope_core::channel::ChannelId;
use scope_core::fft::MenuItem;
use scope_core::gen_settings::Field;
use scope_core::measure::{Kind, Source};
use scpi::{Call, Error, Handlers, Item, Node, Response, Stop};
use ui::menu::{SETTINGS, Setting};

#[macro_use]
mod words;
use words::word;

// ---- vocabularies (index = menu option order) ----

/// The vocabulary word of menu setting `s` in `menu` (Menu::values order), an option past the
/// vocabulary clamps to the last.
fn vocab_word<'a>(menu: &[u8; SETTINGS], s: Setting, vocab: &'a str) -> &'a str {
    word(vocab, menu[s as usize].into())
}

/// A boolean reply: ON / OFF.
pub(super) fn on_off(out: &mut Response, on: bool) -> Result<(), Error> {
    out.write_str(if on { "ON" } else { "OFF" })?;
    Ok(())
}

const ON_OFF: &str = "ON OFF";
const OFF_ON: &str = "OFF ON";
const COUPLING: &str = "DC AC GND";
/// 1X, 10X, then the current probes by their mV/A scale (menu PROBE options).
const PROBE: &str = "1X 10X 1MVA 10MVA 100MVA 1000MVA";
const CH_SRC: &str = "CH1 CH2";
const BACKLIGHT: &str = "30s 60s 120s Unlimited";
const AUTO_DIM: &str = "Off 15s 30s 60s";
const MENU_TIME: &str = "5s 10s 20s 30s 60s";
const SHUTDOWN: &str = "10min 30min 60min Unlimited";
const MODES: &str = "OSC DMM AG";
const ACQ_TYPE: &str = "SAMPle PEAK HRES ETS";
/// `:ACQuire:LPASs` = the acquisition low-pass k (menu Low-pass options: Off, then the corners by
/// the channel count).
const ACQ_LPASS: &str = "OFF 1 2 3 4";
const DEPMEM: &str = "4K 8K 32K 64K";
const TRIG_COUPLING: &str = "DC AC";
const SWEEP: &str = "AUTo NORMal SINGle";
/// `:FUNCtion` shapes: Kind order, then the arbitrary waveforms in scope_core::gen::Arb::ALL order
/// (the names of the original firmware first, own names for the 8 arbs it lacks), then FILE1..FILE8
/// (Type 16..23), then UART, LIN, CAN (Type 24..26).
const FUNCTIONS: &str = word_list!(&[
    "SINe", "SQUare", "RAMP", "PULSe", "AMPalt", "ATTalt", "STairD", "STairUD", "STairUp",
    "BESSelJ", "BESSelY", "SINC", "EXPFall", "EXPRise", "GAUSs", "HSINe", "LOG", "LORentz", "LN",
    "X2",
    // The file slots (Type ARB1..ARB8 = ARB1.CSV.. ARB8.CSV in the drive's root)
    "FILE1", "FILE2", "FILE3", "FILE4", "FILE5", "FILE6", "FILE7", "FILE8",
    // The serial test frames (Type UART, LIN, CAN = 24..26: decode::patterns uart_4b, LIN good, CAN
    // good)
    "UART", "LIN", "CAN",
    // The frames past the Type list's end, named by their pattern (`BITS_PATTERN`): LIN with a bad
    // checksum, CAN with a bad CRC
    "BITS2", "BITS4",
    // Kind::Dc, after the Types (its Kind::ALL index is 5, which the Type numbers use)
    "DC",
]);
const SHAPES: usize = 4;

/// A node for one menu setting: query = its vocabulary word, set = a word; `menu_flag!` = a boolean
/// for ON/OFF.
macro_rules! menu_node {
    ($kw:expr, $s:ident, $vocab:expr, $children:expr) => {
        parent!($kw, TreeItem::Menu(Setting::$s, None, $vocab), $children)
    };
    ($kw:expr, $s:ident, $vocab:expr) => {
        item!($kw, TreeItem::Menu(Setting::$s, None, $vocab))
    };
}

/// A menu setting with a two-word ON / OFF vocabulary (`ON_OFF` or `OFF_ON`): the set takes a
/// boolean; the flag is the option index of ON.
macro_rules! menu_flag {
    ($kw:expr, $s:ident, ON_OFF) => {
        item!($kw, TreeItem::Menu(Setting::$s, Some(0), ON_OFF))
    };
    ($kw:expr, $s:ident, OFF_ON) => {
        item!($kw, TreeItem::Menu(Setting::$s, Some(1), OFF_ON))
    };
}

/// A leaf: the `TreeItem` says what it does.
macro_rules! item {
    ($kw:expr, $item:expr) => {
        Node { keyword: $kw, item: $item }
    };
}

/// A node that does something itself and has children.
macro_rules! parent {
    ($kw:expr, $own:expr, $children:expr) => {
        item!($kw, TreeItem::Parent(&$crate::scpi_tree::Parent { own: $own, children: $children }))
    };
}

/// A node with a set and a query of its own.
macro_rules! node {
    ($kw:expr, $set:expr, $query:expr) => {
        item!($kw, TreeItem::Own(scpi::Handlers { set: $set, query: $query }))
    };
    ($kw:expr, $set:expr, $query:expr, $children:expr) => {
        parent!($kw, TreeItem::Own(scpi::Handlers { set: $set, query: $query }), $children)
    };
}

/// A pure branch node: no set, no query, only children.
macro_rules! branch {
    ($kw:expr, $children:expr) => {
        item!($kw, TreeItem::Branch($children))
    };
}

#[cfg(test)]
mod dec_tests;
mod dmm;
mod fft;
mod gen;
mod measure;
mod model;
mod numfmt;
mod scope;
mod screen;
mod suspended;

use self::dmm::*;
use self::fft::*;
use self::gen::*;
use self::measure::*;
pub(crate) use self::numfmt::*;
use self::scope::*;
pub(crate) use self::screen::*;
pub use model::*;
pub use suspended::{Need, Suspended};

/// What a node of the tree does: the nodes that differ only in a value share one pair of handlers.
/// A channel is its index. The shared handlers are `inline(never)`: inlined into the engine's run,
/// their stack frames would lie under every other handler too.
pub enum TreeItem {
    /// Only children: no form of its own.
    Branch(&'static [Node<Instrument>]),
    /// Something of its own and children.
    Parent(&'static Parent),
    /// The node's own handlers.
    Own(Handlers<Instrument>),
    /// A menu setting by its vocabulary; an option index = a boolean, the option that is ON.
    Menu(Setting, Option<u8>, &'static str),
    /// A Measure > FFT item by its vocabulary.
    Fft(MenuItem, &'static str),
    /// A value of the generator screen.
    Gen(Field),
    /// A modulation value.
    Modulation(ModValue),
    /// The sweep stop and the FM deviation (`TypeCut`).
    ModulationF2(ModValue),
    /// `:CHn:SCALe`, `:CHn:OFFSet`, `:CHn:PROBe:UNIT`.
    Scale(ChannelId),
    Offset(ChannelId),
    ProbeUnit(ChannelId),
    /// `:MEASurement:CHn:<item>?`, `:MEASurement:MATH:<level or power item>?`
    Measure(Source, Kind),
    /// `:DATa:WAVe:SCReen:HEAD?`, `:CHn?`
    ScreenHead,
    Screen(ChannelId),
    /// `:DECode:DATA?`, `:COUNt?`
    DecodeData,
    DecodeCount,
    /// `:DMM:CONFigure:VOLTage`, `:CURRent`.
    DmmGroup(Group),
}

/// A node with children that also does something itself: held behind a reference, so that these few
/// nodes do not widen the item of every leaf.
pub struct Parent {
    /// Neither a `Branch` nor a `Parent`.
    own: TreeItem,
    children: &'static [Node<Instrument>],
}

/// An item is at most three words: every node of the tree holds one.
const _: () = assert!(size_of::<TreeItem>() <= 3 * size_of::<usize>());

impl TreeItem {
    /// What the node does itself, without its children.
    fn own(&self) -> &TreeItem {
        match self {
            TreeItem::Parent(parent) => &parent.own,
            _ => self,
        }
    }
}

impl Item<Instrument> for TreeItem {
    fn children(&self) -> &'static [Node<Instrument>] {
        match self {
            TreeItem::Branch(children) => children,
            TreeItem::Parent(parent) => parent.children,
            _ => &[],
        }
    }

    fn has(&self, query: bool) -> bool {
        match self.own() {
            TreeItem::Branch(_) | TreeItem::Parent(_) => false,
            TreeItem::Own(own) => own.has(query),
            TreeItem::Measure(..)
            | TreeItem::ScreenHead
            | TreeItem::Screen(_)
            | TreeItem::DecodeData
            | TreeItem::DecodeCount => query,
            _ => true,
        }
    }

    fn set(&self, i: &mut Remote, call: &mut Call) -> Result<(), Error> {
        match *self.own() {
            TreeItem::Own(ref own) => own.set(i, call),
            TreeItem::Menu(s, on_option, vocab) => i.menu_set(s, vocab, on_option, call),
            TreeItem::Fft(item, vocab) => fft_set(item, vocab, i, call),
            TreeItem::Gen(field) => gen_set(field, i, call),
            TreeItem::Modulation(ref value) => modulation_value_set(value, i, call),
            TreeItem::ModulationF2(ref value) => modulation_f2_set(value, i, call),
            TreeItem::Scale(c) => scale_set(c, i, call),
            TreeItem::Offset(c) => offset_set(c, i, call),
            TreeItem::ProbeUnit(c) => probe_unit_set(c, i, call),
            TreeItem::DmmGroup(group) => dmm_conf_group_set(group, i, call),
            TreeItem::Branch(_)
            | TreeItem::Parent(_)
            | TreeItem::Measure(..)
            | TreeItem::ScreenHead
            | TreeItem::Screen(_)
            | TreeItem::DecodeData
            | TreeItem::DecodeCount => Err(Error::UNDEFINED_HEADER),
        }
    }

    fn query(&self, i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Stop> {
        let answered = match *self.own() {
            TreeItem::Branch(_) | TreeItem::Parent(_) => Err(Error::UNDEFINED_HEADER),
            TreeItem::Own(ref own) => return own.query(i, call, out),
            // these four may suspend the message
            TreeItem::ScreenHead => return head_query(i, call, out),
            TreeItem::Screen(c) => return screen_query(c, i, call, out),
            TreeItem::DecodeData => return decode_data_query(i, call, out),
            TreeItem::DecodeCount => return decode_count_query(i, call, out),
            TreeItem::Menu(s, _, vocab) => i.menu_query(s, vocab, call, out),
            TreeItem::Fft(item, vocab) => fft_query(item, vocab, i, call, out),
            TreeItem::Gen(field) => gen_query(field, i, call, out),
            TreeItem::Modulation(ref value) | TreeItem::ModulationF2(ref value) => {
                modulation_value_query(value, i, call, out)
            }
            TreeItem::Scale(c) => scale_query(c, i, call, out),
            TreeItem::Offset(c) => offset_query(c, i, call, out),
            TreeItem::ProbeUnit(c) => probe_unit_query(c, i, call, out),
            TreeItem::Measure(source, kind) => meas_query(source, kind, i, call, out),
            TreeItem::DmmGroup(group) => dmm_conf_group_query(group, i, call, out),
        };
        Ok(answered?)
    }
}

/// The root of the tree, in the order of the SCPI reference of the original firmware.
///
/// Reply formats (C printf notation; the tool-facing ones follow the original firmware, the rest is
/// our own):
/// - CHn:SCALe '%.0e' V/div at the probe tip; a set picks the nearest range (log scale). CHn:OFFSet
///   '%.2f' divisions.
/// - HORizontal:SCALe '%.0e' s/div, nearest timebase on a set; HORizontal:OFFSet '%.2f' divisions
///   (trigger right of the centre = positive).
/// - TRIGger:EDGe:LEVel = 3 significant digits + SI prefix + 'V' ('0.00V' for 0).
/// - MEASurement:CHn:`<item>` '%.4e' in V / s / Hz (GAIN dB, PHASe deg, DELay s, PDUTy percent; the
///   pair items are CH2 vs CH1 under either CHn); no value = 9.91e37 (SCPI NaN).
/// - MEASurement:ITEMs = the chosen types as `measure::TYPE_WORDS` writes them, comma-separated in
///   that order whatever the order of the set, NONE for an empty list.
/// - FFT:PEAK = one to five pairs of '%.6e' Hz and '%.1f' level, comma-separated, strongest first;
///   the level in the unit the FFT label names (dB of full scale; FFT:UNIT DBV: dBV or dBA). No
///   peak or no spectrum yet = 9.91e37,9.91e37; FFT off = -221.
/// - FUNCtion:* '%.6e' (V, Hz, s); SYMMetry '%.1f' percent; DTYCycle '%.3f' permille; LOAD INF |
///   ohm. FUNCtion* = the instrument's generator setting (GEN menu).
/// - DATa:WAVe:SCReen:HEAD? / CH1? / CH2? : binary framing as the original firmware sends it
///   (4-byte LE length, no '\n'); see `head_json`, `screen_query`.
/// - DMM (DMM mode with a running link, else -221 / no frame yet -241): CONFigure RES|DIOD|CONT|CAP
///   (query VOLT|CURR|RES|DIOD|CONT|CAP), CONFigure:VOLTage|CURRent DC|AC, REL ON|OFF (refused on
///   AC / held: -221), AUTo ON|OFF (OFF = one RANGE press to manual), RANGe `<name>` (200MV |
///   2V..1000V | 200MA | 10A | Ohm names 200OHM..100MOHM, 2400-count names too; MV V MA A = that
///   input; ON = auto range; the range is reached by a closed loop on the frames,
///   dmm::Session::goal_step), HOLD ON|OFF (local, no chip byte), MEAS? '%.4e' in V / A / ohm / F
///   (no reading / OL = 9.91e37, also after a new function, input or REL until the frames show it:
///   wait for the next reading; a held reading and a new range keep the value).
///
/// Not carried: the service nodes SERial SECurity AUTocalibration VIDEO VOLFULL PRACTISE DOWNload;
/// FUNCtion:BUZZer (the app has no buzzer setting).
pub static TREE: [Node<Instrument>; 20] = [
    branch!("CH1", &CH1),
    branch!("CH2", &CH2),
    branch!("HORizontal", &HORIZONTAL),
    branch!("ACQuire", &ACQUIRE),
    branch!("DATa", &DATA),
    branch!("DECode", &DECODE),
    branch!("FFT", &FFT),
    branch!("TRIGger", &TRIGGER),
    branch!("MEASurement", &MEASUREMENT),
    node!("FUNCtion", Some(function_s), Some(function_q), &FUNCTION),
    node!("CHANnel", Some(channel_s), Some(channel_q)),
    node!("DMM", Some(dmm_conf_s), Some(dmm_conf_q), &DMM_NODES),
    node!("MODe", Some(mode_s), Some(mode_q)),
    // All upper case: no short form that `MODe` also has.
    node!("MODEL", None, Some(model_q)),
    node!("AUToseton", Some(autoset_s), None),
    node!("Selfcorrec", Some(selfcal_s), None),
    branch!("SHUTdown", &SHUTDOWN_CHILDREN),
    branch!("DISPlay", &DISPLAY),
    node!("RUNNing", Some(running_s), Some(running_q)),
    branch!("SYSTem", &SYSTEM),
];

#[cfg(test)]
pub(crate) mod fmt_test {
    pub(crate) use super::{eng_sig, eng3, fixed, sci};
}

/// Drift test: a SCPI vocabulary that repeats the menu's option labels (own casing, so not derived
/// from them) must keep the menu setting's option count.
#[cfg(test)]
mod vocab_tests {
    use super::*;

    #[test]
    fn vocabulary_length_is_the_menu_option_count() {
        let max = ui::menu::value_max();
        for (s, vocab) in [
            (Setting::BacklightTime, BACKLIGHT),
            (Setting::MenuTime, MENU_TIME),
            (Setting::AutoDim, AUTO_DIM),
            (Setting::ShutdownTime, SHUTDOWN),
            (Setting::RecordLength, DEPMEM),
            (Setting::Acquisition, ACQ_TYPE),
            (Setting::AcqLowPass, ACQ_LPASS),
            (Setting::Ch1Coupling, COUPLING),
            (Setting::Ch1Probe, PROBE),
            (Setting::TriggerSource, CH_SRC),
            (Setting::TriggerCoupling, TRIG_COUPLING),
            (Setting::TriggerMode, SWEEP),
            (Setting::Ch1Switch, ON_OFF),
            (Setting::Ch1Bandwidth, OFF_ON),
        ] {
            assert_eq!(words::count(vocab), max[s as usize] as usize + 1, "{s:?}");
        }
    }

    /// `UserSettings::set` stores an index as it is, so every SCPI word of every menu node must be
    /// an option (the walk covers each `TreeItem::Menu` of the tree, not the listed ones above),
    /// and the values a handler computes (probe unit, serial data nibbles, brightness) stay inside
    /// their settings' maxima.
    #[test]
    fn every_menu_node_vocabulary_is_within_the_menu_options() {
        fn walk(nodes: &[Node<Instrument>], max: &[u8], seen: &mut usize) {
            for n in nodes {
                if let TreeItem::Menu(s, _, vocab) = *n.item.own() {
                    *seen += 1;
                    assert!(
                        words::count(vocab) <= max[s as usize] as usize + 1,
                        "{} {s:?}",
                        n.keyword
                    );
                }
                walk(n.item.children(), max, seen);
            }
        }
        let max = ui::menu::value_max();
        let mut seen = 0;
        walk(&TREE, &max, &mut seen);
        assert!(seen >= 14, "{seen} menu nodes");
        assert!(
            max[Setting::TriggerByteHi as usize] >= 15
                && max[Setting::TriggerByteLo as usize] >= 15
        );
        assert!(max[Setting::Brightness as usize] >= 9);
        assert!(
            max[Setting::Ch1Probe as usize] as usize + 1 >= scope_core::user::PROBE_FACTOR.len()
        );
        assert!(
            max[Setting::Ch2Probe as usize] as usize + 1 >= scope_core::user::PROBE_FACTOR.len()
        );
    }
}
