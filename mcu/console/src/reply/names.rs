//! Reply texts of the enums the console prints by name. Each text equals what `derive(Debug)`
//! printed before (a unit variant = its name, a tuple variant = `Name(field, ..)` with integer
//! Display), but is a plain match on the variant: the fw does not link
//! `Formatter::debug_tuple_field*_finish` / `PadAdapter` / the `&dyn Debug` vtables for them .
//! Every match is exhaustive (macro `name_fn!`): a new variant is a compile error here.
use core::fmt::Write;
use scope_core::acq::{Depth, Slope, Sweep};
use scope_core::fe::Coupling;
use scope_core::fft::{MenuItem, Window};
use scope_core::ref_shown::Missing;
use scope_core::setup::AcqMode;
use scope_core::user::Setting;
use scope_core::window::Mode;
use ui::menu::Event;

/// `name_fn!(f, Enum: A, B, ..)` = `pub fn f(Enum) -> &'static str` with an exhaustive match
/// returning each variant's own identifier.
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
            ShutdownTime, AutoDim, TriggerType, TriggerCondition, TriggerTime, TriggerBand, TriggerHoldoff, TriggerDigit2,
            TriggerDigit1, TriggerDigit0, AcqLowPass, TriggerIdExt, TriggerDigit3, TriggerDigit4, TriggerDigit5, TriggerDigit6,
            TriggerDigit7, TriggerDataOn, TriggerByteHi, TriggerByteLo, TriggerRw,
            DecodeLo, DecodeHi, MeasuresHigh, TriggerQualifier);

/// `Pass` / `Zip(<n>)` / `Interp(<n>)` (scope_core::window::Mode).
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

#[cfg(test)]
mod tests {
    /// The numbers the host decoder reads: a reorder or an insert in one of the enums fails here.
    #[test]
    fn every_enum_in_a_record_keeps_its_number() {
        use scope_core::acq::{AcqMode, Depth, Slope, Sweep};
        use scope_core::decode::list::Kind;
        use scope_core::selfcal::Fail;
        use scope_core::{fe::Coupling, fft, gen_mod::ModMode, take::DeferMode};
        use ui::menu::UpgradeState;
        macro_rules! codes {
            ($t:ty: $($v:ident $n:literal),+) => { $(assert_eq!(<$t>::$v.wire_code(), $n);)+ };
        }
        codes!(Sweep: Auto 0, Normal 1, Single 2);
        codes!(Depth: K4 0, K8 1, S8K 2, S16K 3, K32 4, K64 5);
        codes!(Slope: Rising 0, Falling 1);
        codes!(AcqMode: Sample 0, Peak 1, HiRes 2);
        codes!(Coupling: Dc 0, Ac 1, Gnd 2);
        codes!(ModMode: Off 0, Sweep 1, Am 2, Fm 3, Burst 4);
        codes!(DeferMode: Off 0, Wanted 1, Overdue 2);
        codes!(fft::Size: K8 0, K4 1, K2 2, K1 3, K16 4);
        codes!(fft::Window: Rect 0, Hann 1, FlatTop 2);
        codes!(fft::Mode: Normal 0, Average 1, MaxHold 2);
        codes!(Fail: NoData 0, Signal 1, Clipped 2, Range 3, NoConverge 4, NoMaster 5, NoAcq 6);
        codes!(UpgradeState: Idle 0, Armed 1, Error 2);
        codes!(Kind: Data 0, Address 1, Start 2, Stop 3, Id 4, Control 5, Check 6, Break 7);
        codes!(Kind: Sync 8, Ack 9, Error 10, Code 11, Reset 12, Device 13, Command 14, Repeat 15);
    }
}
