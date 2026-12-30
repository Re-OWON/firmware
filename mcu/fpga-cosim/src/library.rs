//! The C functions of the model library, looked up by name. The signatures are
//! those of the `extern "C"` block of the model's harness.
use core::ffi::{CStr, c_int, c_void};
use model_library::ModelLibrary;
use std::string::String;

/// ADC input, shape, volts, hertz, codes per volt, code of 0 V.
type AdcInput = unsafe extern "C" fn(c_int, c_int, f64, f64, f64, f64) -> c_int;

#[derive(Clone, Copy)]
pub(crate) struct Library {
    pub(crate) init: unsafe extern "C" fn() -> c_int,
    pub(crate) time_ns: unsafe extern "C" fn() -> f64,
    pub(crate) advance: unsafe extern "C" fn(f64),
    pub(crate) write: unsafe extern "C" fn(c_int, c_int),
    pub(crate) read: unsafe extern "C" fn(c_int) -> c_int,
    pub(crate) write_n: unsafe extern "C" fn(c_int, *const u16, c_int),
    pub(crate) read_n: unsafe extern "C" fn(c_int, *mut u16, c_int),
    pub(crate) adc_src: unsafe extern "C" fn(c_int) -> c_int,
    pub(crate) adc_input: AdcInput,
    pub(crate) adc_input_noise: unsafe extern "C" fn(c_int, f64, f64) -> c_int,
    pub(crate) adc_noise: unsafe extern "C" fn(f64, c_int) -> c_int,
    pub(crate) lcd_cap: unsafe extern "C" fn(*mut u32, c_int) -> c_int,
}

impl Library {
    /// Loads the library at `path`; it stays loaded until the process ends.
    pub(crate) fn load(path: &str) -> Result<Library, String> {
        let library = ModelLibrary::load(path)?;
        let find = |name: &CStr| library.function(name);
        // SAFETY: every symbol is a function of the harness with the signature of its field: the
        // `extern "C"` block of the harness declares them, and none is null.
        unsafe {
            use core::mem::transmute;
            Ok(Library {
                init: transmute::<*mut c_void, unsafe extern "C" fn() -> c_int>(find(c"cs_init")?),
                time_ns: transmute::<*mut c_void, unsafe extern "C" fn() -> f64>(find(
                    c"cs_time_ns",
                )?),
                advance: transmute::<*mut c_void, unsafe extern "C" fn(f64)>(find(c"cs_advance")?),
                write: transmute::<*mut c_void, unsafe extern "C" fn(c_int, c_int)>(find(
                    c"cs_write",
                )?),
                read: transmute::<*mut c_void, unsafe extern "C" fn(c_int) -> c_int>(find(
                    c"cs_read",
                )?),
                write_n: transmute::<*mut c_void, unsafe extern "C" fn(c_int, *const u16, c_int)>(
                    find(c"cs_write_n")?,
                ),
                read_n: transmute::<*mut c_void, unsafe extern "C" fn(c_int, *mut u16, c_int)>(
                    find(c"cs_read_n")?,
                ),
                adc_src: transmute::<*mut c_void, unsafe extern "C" fn(c_int) -> c_int>(find(
                    c"cs_adc_src",
                )?),
                adc_input: transmute::<*mut c_void, AdcInput>(find(c"cs_adc_input")?),
                adc_input_noise: transmute::<
                    *mut c_void,
                    unsafe extern "C" fn(c_int, f64, f64) -> c_int,
                >(find(c"cs_adc_input_noise")?),
                adc_noise: transmute::<*mut c_void, unsafe extern "C" fn(f64, c_int) -> c_int>(
                    find(c"cs_adc_noise")?,
                ),
                lcd_cap: transmute::<*mut c_void, unsafe extern "C" fn(*mut u32, c_int) -> c_int>(
                    find(c"cs_lcd_cap")?,
                ),
            })
        }
    }
}
