// Ported from libei 1.6.0 (MIT):
//   src/brei-shared.c
//   src/brei-shared.h
// See LICENSES/libei-MIT.txt.
//
// PORT: marshalling takes a typed `Arg` slice instead of a C signature string plus varargs.
// PORT: demarshalling returns owned `Value`s instead of a union array plus a string vector.
// PORT: `brei_dispatch` lives in `libeis_client.rs` (the only caller): the receive buffer is
// PORT: per client there, so a message split over two reads is completed instead of dropped.

use std::os::fd::{BorrowedFd, OwnedFd};

/// The size of the header in front of each message: sender id, length, opcode.
pub const HEADER_SIZE: usize = 16;

/// Maximum message size: 1MiB, plenty enough for the current protocol.
pub const MAX_MSGLEN: u32 = 1024 * 1024;

/// An object id as it appears on the wire.
pub type ObjectId = u64;

/// Server-created objects have ids in the upper range, client ids in the lower one.
#[allow(dead_code)]
pub fn is_server_id(id: ObjectId) -> bool {
    id >= 0xff00_0000_0000_0000
}

/// Client-created object ids are nonzero and below the server range.
pub fn is_client_id(id: ObjectId) -> bool {
    id != 0 && id < 0xff00_0000_0000_0000
}

/// One request or event of an interface.
#[derive(Debug)]
pub struct Message {
    pub name: &'static str,
    pub signature: &'static str,
    pub since: u32,
    pub destructor: bool,
}

/// Static description of a protocol interface (`struct brei_interface`).
#[derive(Debug)]
pub struct Interface {
    pub name: &'static str,
    pub version: u32,
    pub index: usize,
    pub requests: &'static [Message],
    pub events: &'static [Message],
}

/// The id and negotiated version of a protocol object (`struct brei_object`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProtoObject {
    pub id: ObjectId,
    pub version: u32,
}

/// The outcome of a failed message: a disconnect reason plus an explanation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BreiResult {
    pub reason: u32,
    pub explanation: String,
}

impl BreiResult {
    /// `brei_result_new()` for a failure.
    pub fn new(reason: u32, explanation: impl Into<String>) -> Self {
        Self {
            reason,
            explanation: explanation.into(),
        }
    }
}

/// What a request handler returns: `Ok(())` is the C `NULL` result.
pub type HandlerResult = Result<(), BreiResult>;

/// A value to put on the wire.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy)]
pub enum Arg<'a> {
    I32(i32),
    U32(u32),
    I64(i64),
    U64(u64),
    F32(f32),
    Fd(BorrowedFd<'a>),
    /// `None` is the zero-length string, which the wire uses for NULL.
    Str(Option<&'a str>),
}

/// A value received from the wire (`union brei_arg` plus the string storage).
#[derive(Debug)]
pub enum Value {
    I32(i32),
    U32(u32),
    I64(i64),
    U64(u64),
    F32(f32),
    Fd(Option<OwnedFd>),
    Str(Option<String>),
}

impl Value {
    pub fn as_u32(&self) -> u32 {
        match self {
            Value::U32(v) => *v,
            Value::I32(v) => *v as u32,
            other => unreachable!("not a u32: {other:?}"),
        }
    }
    pub fn as_i32(&self) -> i32 {
        match self {
            Value::I32(v) => *v,
            Value::U32(v) => *v as i32,
            other => unreachable!("not an i32: {other:?}"),
        }
    }
    pub fn as_u64(&self) -> u64 {
        match self {
            Value::U64(v) => *v,
            Value::I64(v) => *v as u64,
            other => unreachable!("not a u64: {other:?}"),
        }
    }
    pub fn as_i64(&self) -> i64 {
        match self {
            Value::I64(v) => *v,
            Value::U64(v) => *v as i64,
            other => unreachable!("not an i64: {other:?}"),
        }
    }
    pub fn as_f32(&self) -> f32 {
        match self {
            Value::F32(v) => *v,
            other => unreachable!("not an f32: {other:?}"),
        }
    }
    pub fn take_string(&mut self) -> Option<String> {
        match self {
            Value::Str(s) => s.take(),
            other => unreachable!("not a string: {other:?}"),
        }
    }
}

/// A marshalled message together with the descriptors that travel with it.
#[derive(Debug, Default)]
pub struct Iobuf {
    pub data: Vec<u8>,
    pub fds: Vec<OwnedFd>,
}

/// `brei_string_proto_length()`: a string is a length word plus the bytes, padded to 4.
///
/// PORT: computed in `u64`; the C version wraps for lengths near `u32::MAX`, which a client controls.
fn string_proto_length(slen: u32) -> u64 {
    let length = 4 + u64::from(slen);
    length.div_ceil(4) * 4
}

/// `brei_marshal_message()`: builds the header and the arguments of one message.
pub fn marshal_message(id: ObjectId, opcode: u32, args: &[Arg<'_>]) -> Result<Iobuf, BreiResult> {
    let mut body: Vec<u8> = Vec::with_capacity(64);
    let mut fds = Vec::new();
    for arg in args {
        match arg {
            Arg::I32(v) => body.extend_from_slice(&v.to_ne_bytes()),
            Arg::U32(v) => body.extend_from_slice(&v.to_ne_bytes()),
            Arg::I64(v) => body.extend_from_slice(&v.to_ne_bytes()),
            Arg::U64(v) => body.extend_from_slice(&v.to_ne_bytes()),
            Arg::F32(v) => body.extend_from_slice(&v.to_ne_bytes()),
            Arg::Fd(fd) => {
                let dup = fd.try_clone_to_owned().map_err(|e| {
                    BreiResult::new(
                        crate::ei_proto::ei_connection::DisconnectReason::ERROR.0,
                        format!("cannot dup fd: {e}"),
                    )
                })?;
                fds.push(dup);
            }
            Arg::Str(s) => {
                // FIXME (upstream): nullable strings
                let slen = s.map_or(0, |s| s.len() as u32 + 1);
                body.extend_from_slice(&slen.to_ne_bytes());
                if let Some(s) = s {
                    body.extend_from_slice(s.as_bytes());
                    body.push(0);
                    let pad = (4 - (slen % 4)) % 4;
                    body.extend(std::iter::repeat_n(0u8, pad as usize));
                }
            }
        }
    }
    let msglen = (body.len() + HEADER_SIZE) as u32;
    let mut data = Vec::with_capacity(msglen as usize);
    data.extend_from_slice(&id.to_ne_bytes());
    data.extend_from_slice(&msglen.to_ne_bytes());
    data.extend_from_slice(&opcode.to_ne_bytes());
    data.extend_from_slice(&body);
    Ok(Iobuf { data, fds })
}

fn protocol_error(msg: impl Into<String>) -> BreiResult {
    BreiResult::new(
        crate::ei_proto::ei_connection::DisconnectReason::PROTOCOL.0,
        msg,
    )
}

/// `brei_demarshal()`: parses the body of one message according to its signature.
/// File descriptors are taken from the front of `fds` in order.
pub fn demarshal(
    signature: &str,
    mut body: &[u8],
    fds: &mut std::collections::VecDeque<OwnedFd>,
) -> Result<Vec<Value>, BreiResult> {
    let nargs = signature.len();
    if nargs > 256 {
        return Err(protocol_error(format!(
            "Too many arguments in signature ({nargs})"
        )));
    }
    let mut args = Vec::with_capacity(nargs);
    for s in signature.chars() {
        match s {
            'i' | 'u' | 'f' => {
                if body.len() < 4 {
                    return Err(protocol_error(format!(
                        "Message truncated, need 4 bytes but only {} remaining",
                        body.len()
                    )));
                }
                let raw: [u8; 4] = body[..4].try_into().unwrap();
                body = &body[4..];
                args.push(match s {
                    'i' => Value::I32(i32::from_ne_bytes(raw)),
                    'u' => Value::U32(u32::from_ne_bytes(raw)),
                    _ => Value::F32(f32::from_ne_bytes(raw)),
                });
            }
            'x' | 'o' | 'n' | 't' => {
                if body.len() < 8 {
                    return Err(protocol_error(format!(
                        "Message truncated, need 8 bytes but only {} remaining",
                        body.len()
                    )));
                }
                let raw: [u8; 8] = body[..8].try_into().unwrap();
                body = &body[8..];
                args.push(if s == 'x' {
                    Value::I64(i64::from_ne_bytes(raw))
                } else {
                    Value::U64(u64::from_ne_bytes(raw))
                });
            }
            'h' => args.push(Value::Fd(fds.pop_front())),
            's' => {
                if body.len() < 4 {
                    return Err(protocol_error(
                        "Message truncated, need string length but 0 bytes remaining",
                    ));
                }
                let slen = u32::from_ne_bytes(body[..4].try_into().unwrap());
                let protolen = string_proto_length(slen);
                if (body.len() as u64) < protolen {
                    return Err(protocol_error(format!(
                        "Invalid string length {slen}, only {} bytes remaining",
                        body.len()
                    )));
                }
                if slen == 0 {
                    args.push(Value::Str(None));
                } else {
                    let bytes = &body[4..4 + slen as usize];
                    if bytes[slen as usize - 1] != 0 {
                        return Err(protocol_error("Message string not zero-terminated"));
                    }
                    // PORT: client strings are decoded lossily (docs/CONVENTIONS.md, section 8).
                    let text = String::from_utf8_lossy(&bytes[..slen as usize - 1]).into_owned();
                    args.push(Value::Str(Some(text)));
                }
                body = &body[protolen as usize..];
            }
            other => return Err(protocol_error(format!("Invalid signature '{other}'"))),
        }
    }
    Ok(args)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brei_string_proto_length() {
        assert_eq!(string_proto_length(0), 4);
        assert_eq!(string_proto_length(1), 8);
        assert_eq!(string_proto_length(4), 8);
        assert_eq!(string_proto_length(5), 12);
        assert_eq!(string_proto_length(8), 12);
        assert_eq!(string_proto_length(12), 16);
        assert_eq!(string_proto_length(13), 20);
    }

    #[test]
    fn brei_marshal() {
        let msg = marshal_message(
            7,
            3,
            &[
                Arg::U64(0xab),
                Arg::U64(0xcd),
                Arg::I32(-13),
                Arg::U32(0xfffd),
                Arg::Str(Some("eierspeise")),
                Arg::F32(1.45),
            ],
        )
        .unwrap();
        let header_msglen = u32::from_ne_bytes(msg.data[8..12].try_into().unwrap()) as usize;
        assert_eq!(header_msglen, msg.data.len());
        assert_eq!(u64::from_ne_bytes(msg.data[..8].try_into().unwrap()), 7);
        assert_eq!(u32::from_ne_bytes(msg.data[12..16].try_into().unwrap()), 3);

        let mut fds = std::collections::VecDeque::new();
        let args = demarshal("noiusf", &msg.data[HEADER_SIZE..], &mut fds).unwrap();
        assert_eq!(args.len(), 6);
        assert_eq!(args[0].as_u64(), 0xab);
        assert_eq!(args[1].as_u64(), 0xcd);
        assert_eq!(args[2].as_i32(), -13);
        assert_eq!(args[3].as_u32(), 0xfffd);
        assert!(matches!(&args[4], Value::Str(Some(s)) if s == "eierspeise"));
        assert!((args[5].as_f32() - 1.45).abs() < 1e-3);
    }

    #[test]
    fn brei_marshal_bad_sig() {
        let msg = marshal_message(
            1,
            0,
            &[
                Arg::U64(0xab),
                Arg::U64(0xcd),
                Arg::I32(-13),
                Arg::U32(0xfffd),
                Arg::Str(Some("eierspeise")),
                Arg::F32(1.45),
            ],
        )
        .unwrap();
        let mut fds = std::collections::VecDeque::new();
        let err = demarshal("nxoiusf", &msg.data[HEADER_SIZE..], &mut fds).unwrap_err();
        assert_eq!(
            err.reason,
            crate::ei_proto::ei_connection::DisconnectReason::PROTOCOL.0
        );
    }

    #[test]
    fn brei_null_string_and_padding() {
        let msg = marshal_message(1, 0, &[Arg::Str(None), Arg::Str(Some("ab"))]).unwrap();
        assert_eq!((msg.data.len() - HEADER_SIZE) % 4, 0);
        let mut fds = std::collections::VecDeque::new();
        let args = demarshal("ss", &msg.data[HEADER_SIZE..], &mut fds).unwrap();
        assert!(matches!(&args[0], Value::Str(None)));
        assert!(matches!(&args[1], Value::Str(Some(s)) if s == "ab"));
    }

    #[test]
    fn brei_string_not_terminated() {
        // length 3, bytes "abc" (no NUL), padded.
        let mut body = 3u32.to_ne_bytes().to_vec();
        body.extend_from_slice(b"abc\0");
        let mut fds = std::collections::VecDeque::new();
        assert!(demarshal("s", &body, &mut fds).is_err());
    }

    #[test]
    fn brei_truncated() {
        let mut fds = std::collections::VecDeque::new();
        assert!(demarshal("u", &[0, 0], &mut fds).is_err());
        assert!(demarshal("t", &[0, 0, 0, 0], &mut fds).is_err());
        assert!(demarshal("s", &[], &mut fds).is_err());
        let body = 100u32.to_ne_bytes();
        assert!(demarshal("s", &body, &mut fds).is_err());
        // A length near u32::MAX must not wrap around.
        for slen in [u32::MAX, u32::MAX - 3, u32::MAX - 4] {
            let mut body = slen.to_ne_bytes().to_vec();
            body.extend_from_slice(&[0; 8]);
            assert!(demarshal("s", &body, &mut fds).is_err());
        }
    }

    #[test]
    fn id_ranges() {
        assert!(!is_client_id(0));
        assert!(is_client_id(1));
        assert!(!is_client_id(0xff00_0000_0000_0000));
        assert!(is_server_id(0xff00_0000_0000_0000));
        assert!(!is_server_id(0xfeff_ffff_ffff_ffff));
    }
}
