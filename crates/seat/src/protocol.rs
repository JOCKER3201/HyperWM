// Ported from seatd 0.9.3 (MIT):
//   include/protocol.h
// See LICENSES/seatd-MIT.txt.
//
// PORT: the packed C structs become plain structs with explicit native-endian encode and decode, like the C code that copies the structs as raw bytes

//! The seatd wire protocol: constants and message layouts.

pub const MAX_PATH_LEN: usize = 256;
pub const MAX_SEAT_LEN: usize = 64;
pub const MAX_SEAT_DEVICES: usize = 128;
pub const MAX_SESSION_LEN: usize = 64;

pub const fn client_event(opcode: u16) -> u16 {
    opcode
}

pub const fn server_event(opcode: u16) -> u16 {
    opcode.wrapping_add(1 << 15)
}

pub const CLIENT_OPEN_SEAT: u16 = client_event(1);
pub const CLIENT_CLOSE_SEAT: u16 = client_event(2);
pub const CLIENT_OPEN_DEVICE: u16 = client_event(3);
pub const CLIENT_CLOSE_DEVICE: u16 = client_event(4);
pub const CLIENT_DISABLE_SEAT: u16 = client_event(5);
pub const CLIENT_SWITCH_SESSION: u16 = client_event(6);
pub const CLIENT_PING: u16 = client_event(7);

pub const SERVER_SEAT_OPENED: u16 = server_event(1);
pub const SERVER_SEAT_CLOSED: u16 = server_event(2);
pub const SERVER_DEVICE_OPENED: u16 = server_event(3);
pub const SERVER_DEVICE_CLOSED: u16 = server_event(4);
pub const SERVER_DISABLE_SEAT: u16 = server_event(5);
pub const SERVER_ENABLE_SEAT: u16 = server_event(6);
pub const SERVER_PONG: u16 = server_event(7);
pub const SERVER_SESSION_SWITCHED: u16 = server_event(8);
pub const SERVER_SEAT_DISABLED: u16 = server_event(9);
pub const SERVER_ERROR: u16 = server_event(0x7FFF);

/// `struct proto_header`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProtoHeader {
    pub opcode: u16,
    pub size: u16,
}

impl ProtoHeader {
    pub const SIZE: usize = 4;

    pub fn to_bytes(self) -> [u8; Self::SIZE] {
        let mut out = [0u8; Self::SIZE];
        out[0..2].copy_from_slice(&self.opcode.to_ne_bytes());
        out[2..4].copy_from_slice(&self.size.to_ne_bytes());
        out
    }

    pub fn from_bytes(bytes: [u8; Self::SIZE]) -> ProtoHeader {
        ProtoHeader {
            opcode: u16::from_ne_bytes([bytes[0], bytes[1]]),
            size: u16::from_ne_bytes([bytes[2], bytes[3]]),
        }
    }
}

/// `struct proto_client_open_device`: a NUL-terminated path of `path_len` bytes follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProtoClientOpenDevice {
    pub path_len: u16,
}

impl ProtoClientOpenDevice {
    pub const SIZE: usize = 2;

    pub fn to_bytes(self) -> [u8; Self::SIZE] {
        self.path_len.to_ne_bytes()
    }

    pub fn from_bytes(bytes: [u8; Self::SIZE]) -> Self {
        Self {
            path_len: u16::from_ne_bytes(bytes),
        }
    }
}

/// `struct proto_client_close_device`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProtoClientCloseDevice {
    pub device_id: i32,
}

impl ProtoClientCloseDevice {
    pub const SIZE: usize = 4;

    pub fn to_bytes(self) -> [u8; Self::SIZE] {
        self.device_id.to_ne_bytes()
    }

    pub fn from_bytes(bytes: [u8; Self::SIZE]) -> Self {
        Self {
            device_id: i32::from_ne_bytes(bytes),
        }
    }
}

/// `struct proto_client_switch_session`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProtoClientSwitchSession {
    pub session: i32,
}

impl ProtoClientSwitchSession {
    pub const SIZE: usize = 4;

    pub fn to_bytes(self) -> [u8; Self::SIZE] {
        self.session.to_ne_bytes()
    }

    pub fn from_bytes(bytes: [u8; Self::SIZE]) -> Self {
        Self {
            session: i32::from_ne_bytes(bytes),
        }
    }
}

/// `struct proto_server_seat_opened`: a NUL-terminated seat name of `seat_name_len` bytes follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProtoServerSeatOpened {
    pub seat_name_len: u16,
}

impl ProtoServerSeatOpened {
    pub const SIZE: usize = 2;

    pub fn to_bytes(self) -> [u8; Self::SIZE] {
        self.seat_name_len.to_ne_bytes()
    }

    pub fn from_bytes(bytes: [u8; Self::SIZE]) -> Self {
        Self {
            seat_name_len: u16::from_ne_bytes(bytes),
        }
    }
}

/// `struct proto_server_device_opened`: one fd in the ancillary data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProtoServerDeviceOpened {
    pub device_id: i32,
}

impl ProtoServerDeviceOpened {
    pub const SIZE: usize = 4;

    pub fn to_bytes(self) -> [u8; Self::SIZE] {
        self.device_id.to_ne_bytes()
    }

    pub fn from_bytes(bytes: [u8; Self::SIZE]) -> Self {
        Self {
            device_id: i32::from_ne_bytes(bytes),
        }
    }
}

/// `struct proto_server_error`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProtoServerError {
    pub error_code: i32,
}

impl ProtoServerError {
    pub const SIZE: usize = 4;

    pub fn to_bytes(self) -> [u8; Self::SIZE] {
        self.error_code.to_ne_bytes()
    }

    pub fn from_bytes(bytes: [u8; Self::SIZE]) -> Self {
        Self {
            error_code: i32::from_ne_bytes(bytes),
        }
    }
}
