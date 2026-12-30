//! A design seen from its balls. The C side of `BallLibrary` is declared in
//! `mcu/model-library/ball_shim.h`.
use crate::ModelLibrary;
use core::ffi::{c_char, c_int, c_void};
use core::mem::transmute;
use std::ffi::CString;
use std::format;
use std::string::String;

/// The number that a design gave to one of its balls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ball(pub i32);

/// What a chip model or a test bench needs of the design under test.
pub trait Design {
    /// None = the design has no ball of this name.
    fn find(&mut self, name: &str) -> Option<Ball>;
    /// `advance` stops at each change of this ball from now on.
    fn watch(&mut self, ball: Ball);
    /// Drives the ball from outside; it acts in the next `advance`.
    fn set(&mut self, ball: Ball, level: bool);
    /// Stops driving a ball of both directions.
    fn release(&mut self, ball: Ball);
    fn get(&mut self, ball: Ball) -> bool;
    /// Runs for at most `ps` (above 0), stops early right after the first change of a watched
    /// ball, and gives the time that passed: 1 to `ps`.
    fn advance(&mut self, ps: u64) -> u64;
}

/// A design in a shared library.
#[derive(Debug)]
pub struct BallLibrary {
    find: unsafe extern "C" fn(*const c_char) -> c_int,
    watch: unsafe extern "C" fn(c_int),
    set: unsafe extern "C" fn(c_int, c_int),
    release: unsafe extern "C" fn(c_int),
    get: unsafe extern "C" fn(c_int) -> c_int,
    advance: unsafe extern "C" fn(u64) -> u64,
}

impl BallLibrary {
    /// Loads the library at `path` and builds its design. The design is a single one per library:
    /// load it once in a process.
    pub fn load(path: &str) -> Result<BallLibrary, String> {
        let library = ModelLibrary::load(path)?;
        let find = |name| library.function(name);
        // SAFETY: each symbol is a function with the signature of its field: `ball_shim.h`
        // declares them, the harness includes it, and none is null.
        let (init, balls) = unsafe {
            (
                transmute::<*mut c_void, unsafe extern "C" fn() -> c_int>(find(c"balls_init")?),
                BallLibrary {
                    find: transmute::<*mut c_void, unsafe extern "C" fn(*const c_char) -> c_int>(
                        find(c"ball_find")?,
                    ),
                    watch: transmute::<*mut c_void, unsafe extern "C" fn(c_int)>(find(
                        c"ball_watch",
                    )?),
                    set: transmute::<*mut c_void, unsafe extern "C" fn(c_int, c_int)>(find(
                        c"ball_set",
                    )?),
                    release: transmute::<*mut c_void, unsafe extern "C" fn(c_int)>(find(
                        c"ball_release",
                    )?),
                    get: transmute::<*mut c_void, unsafe extern "C" fn(c_int) -> c_int>(find(
                        c"ball_get",
                    )?),
                    advance: transmute::<*mut c_void, unsafe extern "C" fn(u64) -> u64>(find(
                        c"balls_advance",
                    )?),
                },
            )
        };
        // SAFETY: the first call into the harness, once per load.
        match unsafe { init() } {
            0 => Ok(balls),
            error => Err(format!("{path}: balls_init gave {error}")),
        }
    }
}

// SAFETY of every call below: `load` ran `balls_init`, the numbers of balls come from `ball_find`,
// and `&mut self` keeps the calls to one at a time.
impl Design for BallLibrary {
    fn find(&mut self, name: &str) -> Option<Ball> {
        let name = CString::new(name).ok()?;
        // SAFETY: as above; `name` is a C string that lives over the call.
        let ball = unsafe { (self.find)(name.as_ptr()) };
        (ball >= 0).then_some(Ball(ball))
    }
    fn watch(&mut self, ball: Ball) {
        // SAFETY: as above.
        unsafe { (self.watch)(ball.0) }
    }
    fn set(&mut self, ball: Ball, level: bool) {
        // SAFETY: as above.
        unsafe { (self.set)(ball.0, c_int::from(level)) }
    }
    fn release(&mut self, ball: Ball) {
        // SAFETY: as above.
        unsafe { (self.release)(ball.0) }
    }
    fn get(&mut self, ball: Ball) -> bool {
        // SAFETY: as above.
        unsafe { (self.get)(ball.0) != 0 }
    }
    fn advance(&mut self, ps: u64) -> u64 {
        // SAFETY: as above.
        unsafe { (self.advance)(ps) }
    }
}
