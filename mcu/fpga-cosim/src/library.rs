//! The C functions of the model library, looked up by name with the loader of the C library that
//! std links already. The signatures are those of the `extern "C"` block of the model's harness.
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::string::String;

unsafe extern "C" {
    fn dlopen(file: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(library: *mut c_void, name: *const c_char) -> *mut c_void;
    fn dlerror() -> *const c_char;
}
/// `RTLD_NOW`: a missing symbol fails at the load, not in a test.
const LOAD_ALL_NOW: c_int = 2;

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

fn loader_error() -> String {
    // SAFETY: `dlerror` gives null or a C string that lives until the next loader call of this
    // thread; it is copied before one.
    unsafe {
        let text = dlerror();
        if text.is_null() {
            String::from("no reason given")
        } else {
            CStr::from_ptr(text).to_string_lossy().into_owned()
        }
    }
}

impl Library {
    /// Loads the library at `path`; it stays loaded until the process ends.
    pub(crate) fn load(path: &str) -> Result<Library, String> {
        let file = CString::new(path).map_err(|e| e.to_string())?;
        // SAFETY: `file` is a C string that lives over the call. The start-up code of the library
        // is the model's own, built from this tree.
        let library = unsafe { dlopen(file.as_ptr(), LOAD_ALL_NOW) };
        if library.is_null() {
            return Err(loader_error());
        }
        let find = |name: &CStr| {
            // SAFETY: `library` is an open handle, `name` a C string.
            let symbol = unsafe { dlsym(library, name.as_ptr()) };
            if symbol.is_null() { Err(loader_error()) } else { Ok(symbol) }
        };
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
