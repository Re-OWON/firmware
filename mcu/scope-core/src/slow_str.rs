//! The `slow_str!` macro: texts that are read rarely stay out of the fast flash.

/// A string literal whose bytes live in the slow flash region (the plain literals go to the hot
/// `.rodata_fast`, fw memory.x: they would eat the fast-flash margin; the panel texts are only read
/// while a prompt is up).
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
        match core::str::from_utf8(&B) {
            Ok(s) => s,
            Err(_) => "",
        }
    }};
}
