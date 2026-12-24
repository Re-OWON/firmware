//! Reply texts of the enums the console prints by name. Each text equals what `derive(Debug)`
//! printed before (a unit variant = its name, a tuple variant = `Name(field, ..)` with integer
//! Display), but is a plain match on the variant: the fw does not link
//! `Formatter::debug_tuple_field*_finish` / `PadAdapter` / the `&dyn Debug` vtables for them .
//! Every match is exhaustive (macro `name_fn!`): a new variant is a compile error here.
use core::fmt::Write;
use fpgamap::acq::{Depth, Slope, Sweep};
use fpgamap::fe::Coupling;
use fpgamap::fft::{MenuItem, Window};
use fpgamap::start::AcqMode;
use fpgamap::user::Setting;
use fpgamap::window::Mode;
use ui::menu::Event;
use ui::refs::Missing;

/// `name_fn!(f, Enum: A, B, ..)` = `pub fn f(Enum) -> &'static str` with an exhaustive match returning each variant's own
/// identifier.
macro_rules! name_fn {
    ($f:ident, $t:ident: $($v:ident),+ $(,)?) => {
               pub fn $f(x: $t) -> &'static str {
                   match x {
                       $($t::$v => stringify!($v),)+
                   }
               }
    };
}

name_fn!(depth_name, Depth: K4, K8, S8K, S16K, K32, K64);
name_fn!(slope_name, Slope: Rising, Falling);
name_fn!(sweep_name, Sweep: Auto, Normal, Single);
name_fn!(acq_mode_name, AcqMode: Sample, Peak, HiRes);
name_fn!(coupling_name, Coupling: Dc, Ac, Gnd);
name_fn!(window_name, Window: Rect, Hann, FlatTop);
name_fn!(missing_name, Missing: Empty, NoDrive, UsbBusy, ReadError, NoLayer, OtherFormat, Lost, DriveError, DriveFull, BadFile);
name_fn!(menu_item_name, MenuItem: OnOff, Source, Window, Mode, Zoom, Unit, Peaks);
name_fn!(setting_name, Setting: Ch1Switch, Ch1Coupling, Ch1Probe, Ch1Bandwidth, Ch2Switch, Ch2Coupling, Ch2Probe,
            Ch2Bandwidth, Acquisition, RecordLength, XyMode, Refresh, Counter, MeasureOn, MeasureSource, MeasureType,
            CursorType, CursorActive, TriggerSource, TriggerCoupling, TriggerMode, TriggerSlope, SaveSlot, RefSource,
            RefSlot, RefDisplay, FileKind, FileNumber, FileSource, Brightness, BacklightTime, MenuTime, LogInterval,
            ShutdownTime, AutoDim, TriggerType, TriggerCondition, TriggerTime, TriggerBand, TriggerHoldoff, TriggerDataHi,
            TriggerDataMid, TriggerDataLo, AcqLowPass, TriggerIdExt, TriggerDigit3, TriggerDigit4, TriggerDigit5, TriggerDigit6,
            TriggerDigit7, TriggerDataOn, TriggerByteHi, TriggerByteLo, TriggerRw,
            DecodeLo, DecodeHi);

/// `Pass` / `Zip(<n>)` / `Interp(<n>)` (fpgamap::window::Mode).
pub fn write_window_mode(out: &mut impl Write, m: Mode) -> core::fmt::Result {
    match m {
               Mode::Pass => out.write_str("Pass"),
               Mode::Zip(n) => write!(out, "Zip({})", u32::from(n)),
               Mode::Interp(n) => write!(out, "Interp({})", u32::from(n)),
    }
}

/// The `ui::menu::Event` text: `Ignored`, `Set(<setting>, <n>)`, `Fft(<item>)`, `Do(<act>)`, ...
pub fn write_event(out: &mut impl Write, e: Event) -> core::fmt::Result {
    match e {
               Event::Ignored => out.write_str("Ignored"),
               Event::Redraw => out.write_str("Redraw"),
               Event::Set(s, v) => write!(out, "Set({}, {})", setting_name(s), u32::from(v)),
               Event::Reapply => out.write_str("Reapply"),
               Event::Fft(i) => write!(out, "Fft({})", menu_item_name(i)),
               Event::FftBack(i) => write!(out, "FftBack({})", menu_item_name(i)),
               Event::Do(a) => write!(out, "Do({})", a.name()),
    }
}
