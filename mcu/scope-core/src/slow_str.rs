//! The `slow_str!` macro: texts that are read rarely, as statics the linker script can name.

/// A string literal whose bytes are a named static: `mcu/fw/memory.x` can place it by the path of
/// the function that shows it. A plain literal has no name there.
#[macro_export]
macro_rules! slow_str {
    ($s:literal) => {{
        static B: [u8; $s.len()] = {
            let mut a = [0u8; $s.len()];
            let mut i = 0;
            while i < a.len() {
                a[i] = $s.as_bytes()[i];
                i += 1;
            }
            a
        };
        // Checked at build time. A static, not a const: clippy cannot read a const that points to a
        // static.
        static S: &str = match core::str::from_utf8(&B) {
            Ok(s) => s,
            Err(_) => panic!("the bytes of a str are UTF-8"),
        };
        S
    }};
}
