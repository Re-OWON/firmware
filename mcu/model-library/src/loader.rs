//! The loader of the C library that std links already.
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::string::String;

unsafe extern "C" {
    fn dlopen(file: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(library: *mut c_void, name: *const c_char) -> *mut c_void;
    fn dlerror() -> *const c_char;
}
/// `RTLD_NOW`: a missing symbol fails at the load, not in a test.
const LOAD_ALL_NOW: c_int = 2;

/// A loaded library; it stays loaded until the process ends.
#[derive(Clone, Copy, Debug)]
pub struct ModelLibrary(*mut c_void);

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

impl ModelLibrary {
    pub fn load(path: &str) -> Result<ModelLibrary, String> {
        let file = CString::new(path).map_err(|e| e.to_string())?;
        // SAFETY: `file` is a C string that lives over the call. The start-up code of the library
        // is the model's own, built by the caller.
        let library = unsafe { dlopen(file.as_ptr(), LOAD_ALL_NOW) };
        if library.is_null() { Err(loader_error()) } else { Ok(ModelLibrary(library)) }
    }

    /// The address of the function `name`, never null.
    pub fn function(&self, name: &CStr) -> Result<*mut c_void, String> {
        // SAFETY: `self.0` is an open handle, `name` a C string.
        let symbol = unsafe { dlsym(self.0, name.as_ptr()) };
        if symbol.is_null() { Err(loader_error()) } else { Ok(symbol) }
    }
}
