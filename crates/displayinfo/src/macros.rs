// HyperWM: C enums are open newtypes
// (a C enum is an `int` and the parsers store raw values), see docs/CONVENTIONS.md
// section 7.

/// Declares an open enum: a `u32` newtype with one associated constant per
/// C enumerator, `Default` being the zero value like a zero-initialized C enum.
macro_rules! open_enum {
    (
        $(#[$meta:meta])*
        $vis:vis struct $name:ident {
            $($(#[$cmeta:meta])* $variant:ident = $value:expr),* $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
        $vis struct $name(pub u32);

        #[allow(dead_code)]
        impl $name {
            $($(#[$cmeta])* pub const $variant: Self = Self($value);)*
        }

        impl From<$name> for u32 {
            fn from(v: $name) -> u32 {
                v.0
            }
        }
    };
}

/// `add_failure(logger, fmt, ...)`.
macro_rules! add_failure {
    ($logger:expr, $($arg:tt)*) => {
        $logger.add_failure(format_args!($($arg)*))
    };
}

/// `add_failure_until(obj, revision, fmt, ...)`: `$current` is `obj->revision`.
macro_rules! add_failure_until {
    ($logger:expr, $current:expr, $revision:expr, $($arg:tt)*) => {
        $logger.add_failure_until($current, $revision, format_args!($($arg)*))
    };
}
