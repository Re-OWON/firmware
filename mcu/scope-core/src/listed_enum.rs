//! The `listed_enum!` macro: an enum and the list of its variants from one source.

/// Declares the enum and `ALL` (every variant in declaration order), so a new variant cannot be
/// missing from the list. The derives and the representation are written at the enum.
macro_rules! listed_enum {
    ($(#[$em:meta])* pub enum $E:ident { $( $(#[$m:meta])* $v:ident, )* }) => {
        $(#[$em])*
        pub enum $E { $( $(#[$m])* $v, )* }

        impl $E {
            /// Every variant in declaration order.
            pub const ALL: &'static [$E] = &[$($E::$v),*];
        }
    };
}
