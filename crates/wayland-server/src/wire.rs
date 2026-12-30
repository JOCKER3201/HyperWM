// Ported from libwayland 1.26.0 (MIT):
//   src/wayland-util.h (wl_interface, wl_message, wl_fixed_t, wl_argument)
//   src/wayland-util.c (wl_interface_equal)
//   src/connection.c (signature parsing: get_next_argument, arg_count_for_signature,
//                     wl_message_get_since)
// See LICENSES/wayland-MIT.txt.
//
// PORT: wl_argument (a C union) becomes the owned `Argument` for requests and
// `RawArgument` for events; `Args` replaces the va_list/union array walk of
// wl_closure_invoke for generated dispatchers.

use std::fmt;
use std::ops::{BitAnd, BitOr, BitOrAssign};
use std::os::fd::{OwnedFd, RawFd};

use crate::resource::Resource;

/// Port of `struct wl_interface`. Equality is by name (`wl_interface_equal`:
/// pointer or name).
pub struct Interface {
    pub name: &'static str,
    pub version: u32,
    pub requests: &'static [Message],
    pub events: &'static [Message],
}

impl PartialEq for Interface {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other) || self.name == other.name
    }
}

impl Eq for Interface {}

impl fmt::Debug for Interface {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Interface({} v{})", self.name, self.version)
    }
}

/// Port of `struct wl_message`, with the libwayland signature encoding:
/// leading digits are the since version, `?` marks the next argument
/// nullable, and `i u f s o n a h` are the argument kinds.
#[derive(Debug)]
pub struct Message {
    pub name: &'static str,
    pub signature: &'static str,
    /// One entry per argument; `None` for arguments without an interface
    /// (including a `new_id` without one).
    pub types: &'static [Option<&'static Interface>],
}

impl Message {
    /// Port of `wl_message_get_since`: the leading digits, 1 when absent.
    pub fn since(&self) -> u32 {
        let digits: String = self
            .signature
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        match digits.parse::<u32>() {
            Ok(v) if v > 0 => v,
            _ => 1,
        }
    }

    /// The parsed signature (port of `get_next_argument`).
    pub fn args(&self) -> impl Iterator<Item = ArgSpec> + '_ {
        let types = self.types;
        let mut chars = self.signature.chars();
        let mut index = 0usize;
        std::iter::from_fn(move || {
            let mut nullable = false;
            loop {
                let c = chars.next()?;
                let kind = match c {
                    '?' => {
                        nullable = true;
                        continue;
                    }
                    'i' => ArgKind::Int,
                    'u' => ArgKind::Uint,
                    'f' => ArgKind::Fixed,
                    's' => ArgKind::Str,
                    'o' => ArgKind::Object,
                    'n' => ArgKind::NewId,
                    'a' => ArgKind::Array,
                    'h' => ArgKind::Fd,
                    _ => continue,
                };
                let interface = types.get(index).copied().flatten();
                index += 1;
                return Some(ArgSpec {
                    kind,
                    nullable,
                    interface,
                });
            }
        })
    }

    /// Port of `arg_count_for_signature`.
    pub fn arg_count(&self) -> usize {
        self.args().count()
    }
}

/// One parsed signature entry (`struct argument_details`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArgSpec {
    pub kind: ArgKind,
    pub nullable: bool,
    pub interface: Option<&'static Interface>,
}

/// Argument kinds of the wire format (`enum wl_arg_type`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ArgKind {
    Int,
    Uint,
    Fixed,
    Str,
    Object,
    NewId,
    Array,
    Fd,
}

impl ArgKind {
    pub(crate) fn letter(self) -> char {
        match self {
            ArgKind::Int => 'i',
            ArgKind::Uint => 'u',
            ArgKind::Fixed => 'f',
            ArgKind::Str => 's',
            ArgKind::Object => 'o',
            ArgKind::NewId => 'n',
            ArgKind::Array => 'a',
            ArgKind::Fd => 'h',
        }
    }
}

/// Port of `wl_fixed_t`: a signed 24.8 fixed-point number.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Debug)]
pub struct Fixed(pub i32);

impl Fixed {
    /// Port of `wl_fixed_from_double` (the libwayland rounding trick).
    pub fn from_f64(d: f64) -> Fixed {
        let u = d + (3i64 << (51 - 8)) as f64;
        Fixed(u.to_bits() as i64 as i32)
    }

    /// Port of `wl_fixed_to_double`.
    pub fn to_f64(self) -> f64 {
        let i: i64 = ((1023i64 + 44i64) << 52) + (1i64 << 51) + self.0 as i64;
        f64::from_bits(i as u64) - (3i64 << 43) as f64
    }

    /// Port of `wl_fixed_from_int`.
    pub fn from_i32(i: i32) -> Fixed {
        Fixed(i.wrapping_mul(256))
    }

    /// Port of `wl_fixed_to_int` (C integer division truncates toward zero).
    pub fn to_i32(self) -> i32 {
        self.0 / 256
    }
}

/// A decoded request argument, owned by the dispatcher.
#[derive(Debug)]
pub enum Argument {
    Int(i32),
    Uint(u32),
    Fixed(Fixed),
    Str(Option<String>),
    Object(Option<Resource>),
    NewId(u32),
    Array(Vec<u8>),
    Fd(OwnedFd),
}

/// An event argument as sent: objects and new_ids as ids. The core dups `Fd`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RawArgument {
    Int(i32),
    Uint(u32),
    Fixed(Fixed),
    Str(Option<String>),
    Object(u32),
    NewId(u32),
    Array(Vec<u8>),
    Fd(RawFd),
}

/// Typed extraction of validated request arguments for generated dispatch.
pub struct Args(std::vec::IntoIter<Argument>);

impl Args {
    pub fn new(args: Vec<Argument>) -> Args {
        Args(args.into_iter())
    }

    #[track_caller]
    fn next(&mut self, what: &str) -> Argument {
        match self.0.next() {
            Some(a) => a,
            None => panic!("Args: missing {what} argument (core validation bug)"),
        }
    }

    #[track_caller]
    pub fn int(&mut self) -> i32 {
        match self.next("int") {
            Argument::Int(v) => v,
            other => panic!("Args: expected int, got {other:?}"),
        }
    }

    #[track_caller]
    pub fn uint(&mut self) -> u32 {
        match self.next("uint") {
            Argument::Uint(v) => v,
            other => panic!("Args: expected uint, got {other:?}"),
        }
    }

    #[track_caller]
    pub fn fixed(&mut self) -> Fixed {
        match self.next("fixed") {
            Argument::Fixed(v) => v,
            other => panic!("Args: expected fixed, got {other:?}"),
        }
    }

    /// Non-nullable string arguments are `Some`, guaranteed by validation.
    #[track_caller]
    pub fn string(&mut self) -> Option<String> {
        match self.next("string") {
            Argument::Str(v) => v,
            other => panic!("Args: expected string, got {other:?}"),
        }
    }

    #[track_caller]
    pub fn object(&mut self) -> Option<Resource> {
        match self.next("object") {
            Argument::Object(v) => v,
            other => panic!("Args: expected object, got {other:?}"),
        }
    }

    #[track_caller]
    pub fn new_id(&mut self) -> u32 {
        match self.next("new_id") {
            Argument::NewId(v) => v,
            other => panic!("Args: expected new_id, got {other:?}"),
        }
    }

    #[track_caller]
    pub fn array(&mut self) -> Vec<u8> {
        match self.next("array") {
            Argument::Array(v) => v,
            other => panic!("Args: expected array, got {other:?}"),
        }
    }

    #[track_caller]
    pub fn fd(&mut self) -> OwnedFd {
        match self.next("fd") {
            Argument::Fd(v) => v,
            other => panic!("Args: expected fd, got {other:?}"),
        }
    }

    /// The arguments not yet extracted.
    pub fn remaining(&self) -> usize {
        self.0.len()
    }
}

/// Port of `enum wl_display_error`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct DisplayError(pub u32);

impl DisplayError {
    pub const INVALID_OBJECT: Self = Self(0);
    pub const INVALID_METHOD: Self = Self(1);
    pub const NO_MEMORY: Self = Self(2);
    pub const IMPLEMENTATION: Self = Self(3);
}

impl From<DisplayError> for u32 {
    fn from(e: DisplayError) -> u32 {
        e.0
    }
}

/// The `WL_EVENT_*` mask of fd sources.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct FdMask(pub u32);

impl FdMask {
    pub const READABLE: Self = Self(0x01);
    pub const WRITABLE: Self = Self(0x02);
    pub const HANGUP: Self = Self(0x04);
    pub const ERROR: Self = Self(0x08);

    pub fn contains(self, other: FdMask) -> bool {
        self.0 & other.0 == other.0
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl BitOr for FdMask {
    type Output = FdMask;
    fn bitor(self, rhs: FdMask) -> FdMask {
        FdMask(self.0 | rhs.0)
    }
}

impl BitOrAssign for FdMask {
    fn bitor_assign(&mut self, rhs: FdMask) {
        self.0 |= rhs.0;
    }
}

impl BitAnd for FdMask {
    type Output = FdMask;
    fn bitand(self, rhs: FdMask) -> FdMask {
        FdMask(self.0 & rhs.0)
    }
}

/// Port of `enum wl_protocol_logger_type`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum ProtocolLoggerType {
    Request,
    Event,
}

/// Port of `struct wl_protocol_logger_message`.
pub struct ProtocolLoggerMessage<'a> {
    pub resource: &'a Resource,
    pub opcode: u16,
    pub message: &'a Message,
    pub arguments: &'a [Argument],
}

#[cfg(test)]
mod tests {
    use super::*;

    static IFACE: Interface = Interface {
        name: "test_iface",
        version: 3,
        requests: &[],
        events: &[],
    };

    #[test]
    fn fixed_conversions_match_libwayland() {
        assert_eq!(Fixed::from_f64(1.0).0, 256);
        assert_eq!(Fixed::from_f64(-1.0).0, -256);
        assert_eq!(Fixed::from_f64(0.5).0, 128);
        assert_eq!(Fixed::from_f64(1.0 / 512.0).0, 0); // ties to even
        assert_eq!(Fixed::from_f64(3.0 / 512.0).0, 2);
        assert_eq!(Fixed(256).to_f64(), 1.0);
        assert_eq!(Fixed(-384).to_f64(), -1.5);
        assert_eq!(Fixed(1).to_f64(), 1.0 / 256.0);
        assert_eq!(Fixed::from_i32(-7).0, -7 * 256);
        assert_eq!(Fixed(-300).to_i32(), -1);
        assert_eq!(Fixed(300).to_i32(), 1);
        for v in [-1000.25, -0.75, 0.0, 12.5, 4096.0] {
            assert_eq!(Fixed::from_f64(v).to_f64(), v);
        }
    }

    #[test]
    fn message_signature_parsing() {
        static TYPES: [Option<&Interface>; 3] = [Some(&IFACE), None, None];
        let m = Message {
            name: "attach",
            signature: "2?oih",
            types: &TYPES,
        };
        assert_eq!(m.since(), 2);
        let args: Vec<ArgSpec> = m.args().collect();
        assert_eq!(args.len(), 3);
        assert_eq!(args[0].kind, ArgKind::Object);
        assert!(args[0].nullable);
        assert_eq!(args[0].interface.map(|i| i.name), Some("test_iface"));
        assert_eq!(args[1].kind, ArgKind::Int);
        assert!(!args[1].nullable);
        assert_eq!(args[2].kind, ArgKind::Fd);
        let empty = Message {
            name: "destroy",
            signature: "",
            types: &[],
        };
        assert_eq!(empty.since(), 1);
        assert_eq!(empty.arg_count(), 0);
        let big = Message {
            name: "x",
            signature: "12u",
            types: &[None],
        };
        assert_eq!(big.since(), 12);
    }

    #[test]
    fn fd_mask_ops() {
        let m = FdMask::READABLE | FdMask::HANGUP;
        assert!(m.contains(FdMask::READABLE));
        assert!(!m.contains(FdMask::WRITABLE));
        assert_eq!(m & FdMask::HANGUP, FdMask::HANGUP);
    }

    #[test]
    fn interface_equality_by_name() {
        static OTHER: Interface = Interface {
            name: "test_iface",
            version: 1,
            requests: &[],
            events: &[],
        };
        assert_eq!(IFACE, OTHER);
    }

    #[test]
    #[should_panic(expected = "expected uint")]
    fn args_kind_mismatch_panics() {
        let mut a = Args::new(vec![Argument::Int(1)]);
        a.uint();
    }
}
