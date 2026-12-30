// Shape of hyperwm-wayland-server's protocol description types, mirroring
// `struct wl_interface`, `struct wl_message`, `wl_fixed_t` and `union wl_argument`
// from wayland-util.h (libwayland, MIT).

use std::fmt;
use std::os::fd::OwnedFd;

use super::Resource;

/// `struct wl_interface`. Two interfaces are the same when their names match.
pub struct Interface {
    pub name: &'static str,
    pub version: u32,
    pub requests: &'static [Message],
    pub events: &'static [Message],
}

impl PartialEq for Interface {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}

impl Eq for Interface {}

impl fmt::Debug for Interface {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}@v{}", self.name, self.version)
    }
}

/// `struct wl_message`: `signature` uses libwayland's encoding (leading digits are
/// the `since` version, `?` marks a nullable argument); `types` has one entry per
/// argument, `Some` for typed `o`/`n` arguments.
pub struct Message {
    pub name: &'static str,
    pub signature: &'static str,
    pub types: &'static [Option<&'static Interface>],
}

impl Message {
    /// Argument kinds without the version prefix and nullability markers.
    pub fn arg_kinds(&self) -> impl Iterator<Item = (char, bool)> + '_ {
        let mut nullable = false;
        self.signature.chars().filter_map(move |c| match c {
            '0'..='9' => None,
            '?' => {
                nullable = true;
                None
            }
            kind => Some((kind, std::mem::take(&mut nullable))),
        })
    }

    /// `since` version encoded in the signature (1 when absent).
    pub fn since(&self) -> u32 {
        let digits: String = self.signature.chars().take_while(char::is_ascii_digit).collect();
        digits.parse().unwrap_or(1)
    }
}

/// `wl_fixed_t` (24.8 signed fixed point), with libwayland's conversions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Fixed(pub i32);

impl Fixed {
    /// `wl_fixed_from_double`.
    pub fn from_f64(value: f64) -> Self {
        Self((value * 256.0).round() as i32)
    }

    /// `wl_fixed_to_double`.
    pub fn to_f64(self) -> f64 {
        f64::from(self.0) / 256.0
    }

    /// `wl_fixed_from_int`.
    pub fn from_i32(value: i32) -> Self {
        Self(value.wrapping_mul(256))
    }

    /// `wl_fixed_to_int`.
    pub fn to_i32(self) -> i32 {
        self.0 / 256
    }
}

/// A decoded request argument handed to dispatchers (`union wl_argument` after
/// libwayland resolved object ids to `wl_resource*`).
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

/// An argument as it appears on the wire (object ids unresolved); what the
/// connection decoder produces and what event encoding consumes.
#[derive(Debug)]
pub enum RawArgument {
    Int(i32),
    Uint(u32),
    Fixed(Fixed),
    Str(Option<String>),
    Object(u32),
    NewId(u32),
    Array(Vec<u8>),
    Fd(OwnedFd),
}

/// Typed extraction used by generated dispatch code. The core has already
/// checked every message against its signature, so a mismatch is a scanner bug.
pub struct Args(std::vec::IntoIter<Argument>);

impl Args {
    pub fn new(args: Vec<Argument>) -> Self {
        Self(args.into_iter())
    }

    #[track_caller]
    fn next(&mut self) -> Argument {
        self.0.next().expect("argument count was validated by the core")
    }

    #[track_caller]
    pub fn int(&mut self) -> i32 {
        match self.next() {
            Argument::Int(v) => v,
            other => panic!("expected int, got {other:?}"),
        }
    }

    #[track_caller]
    pub fn uint(&mut self) -> u32 {
        match self.next() {
            Argument::Uint(v) => v,
            other => panic!("expected uint, got {other:?}"),
        }
    }

    #[track_caller]
    pub fn fixed(&mut self) -> Fixed {
        match self.next() {
            Argument::Fixed(v) => v,
            other => panic!("expected fixed, got {other:?}"),
        }
    }

    #[track_caller]
    pub fn string(&mut self) -> Option<String> {
        match self.next() {
            Argument::Str(v) => v,
            other => panic!("expected string, got {other:?}"),
        }
    }

    #[track_caller]
    pub fn object(&mut self) -> Option<Resource> {
        match self.next() {
            Argument::Object(v) => v,
            other => panic!("expected object, got {other:?}"),
        }
    }

    #[track_caller]
    pub fn new_id(&mut self) -> u32 {
        match self.next() {
            Argument::NewId(v) => v,
            other => panic!("expected new_id, got {other:?}"),
        }
    }

    #[track_caller]
    pub fn array(&mut self) -> Vec<u8> {
        match self.next() {
            Argument::Array(v) => v,
            other => panic!("expected array, got {other:?}"),
        }
    }

    #[track_caller]
    pub fn fd(&mut self) -> OwnedFd {
        match self.next() {
            Argument::Fd(v) => v,
            other => panic!("expected fd, got {other:?}"),
        }
    }
}
