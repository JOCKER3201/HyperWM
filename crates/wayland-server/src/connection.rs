// Ported from libwayland 1.26.0 (MIT):
//   src/connection.c
//   src/wayland-private.h (WL_CLOSURE_MAX_ARGS, WL_BUFFER_DEFAULT_*, WL_DEBUG_COLOR_*)
//
// PORT: `wl_connection_close_fds_in` and the queue-name part of
// `wl_closure_print` are client-side only and not ported.
// See LICENSES/wayland-MIT.txt.
//
// PORT: the ring buffers keep their bytes (and fds) in a `VecDeque` and track
// `size_bits`/`max_size_bits` exactly as `struct wl_ring_buffer`, so the
// limits, growth and E2BIG/EOVERFLOW points are upstream's.
// PORT: closures are not a separate type: requests decode into
// `Vec<Argument>` (objects resolved by `closure_lookup_objects`), events
// encode from `&[RawArgument]`.
// PORT: `verify_objects` has no counterpart: event object arguments are ids
// of the sending client's own map.

use std::collections::VecDeque;
use std::io::{self, IoSlice, IoSliceMut, Write as _};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd, RawFd};

use rustix::net::{
    RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, SendAncillaryBuffer,
    SendAncillaryMessage, SendFlags,
};

use crate::client::ObjectMap;
use crate::resource::Resource;
use crate::wire::{ArgKind, Argument, Fixed, Message, RawArgument};

/// `WL_BUFFER_DEFAULT_SIZE_POT`.
const BUFFER_DEFAULT_SIZE_POT: u32 = 12;
/// `WL_BUFFER_DEFAULT_MAX_SIZE`.
pub(crate) const BUFFER_DEFAULT_MAX_SIZE: usize = 1 << BUFFER_DEFAULT_SIZE_POT;
/// `MAX_FDS_OUT`: fds sent with one `sendmsg`.
const MAX_FDS_OUT: usize = 28;
/// `WL_MAX_MESSAGE_SIZE`.
pub(crate) const MAX_MESSAGE_SIZE: usize = 4096;
/// `WL_CLOSURE_MAX_ARGS`.
pub(crate) const CLOSURE_MAX_ARGS: usize = 20;
/// Header: object id and (size << 16 | opcode).
pub(crate) const HEADER_SIZE: usize = 8;
/// `sizeof(int32_t)`: one fd in an fd ring.
const FD_SIZE: usize = 4;

pub(crate) const DEBUG_COLOR_RESET: &str = "\x1b[0m";
pub(crate) const DEBUG_COLOR_RED: &str = "\x1b[31m";
pub(crate) const DEBUG_COLOR_GREEN: &str = "\x1b[32m";
pub(crate) const DEBUG_COLOR_BLUE: &str = "\x1b[34m";
pub(crate) const DEBUG_COLOR_MAGENTA: &str = "\x1b[35m";
pub(crate) const DEBUG_COLOR_CYAN: &str = "\x1b[36m";

fn errno(e: i32) -> io::Error {
    io::Error::from_raw_os_error(e)
}

/// Port of `size_pot`.
fn size_pot(size_bits: u32) -> usize {
    if size_bits >= usize::BITS {
        crate::log::wl_abort("Too many bits for size_t\n");
    }
    1usize << size_bits
}

/// Port of `get_max_size_bits_for_size`: 0 is unbounded.
fn get_max_size_bits_for_size(buffer_size: usize) -> u32 {
    let mut max_size_bits = BUFFER_DEFAULT_SIZE_POT;
    // buffer_size == 0 means unbound buffer size
    if buffer_size == 0 {
        return 0;
    }
    while max_size_bits < usize::BITS && size_pot(max_size_bits) < buffer_size {
        max_size_bits += 1;
    }
    max_size_bits
}

/// Port of `struct wl_ring_buffer`; `T` is `u8` for data and `OwnedFd` for
/// fds (`unit` bytes per element, as the C ring stores int32 fds).
pub(crate) struct RingBuffer<T> {
    data: VecDeque<T>,
    unit: usize,
    size_bits: u32,
    max_size_bits: u32,
}

impl<T> RingBuffer<T> {
    fn new(unit: usize) -> RingBuffer<T> {
        RingBuffer {
            data: VecDeque::new(),
            unit,
            size_bits: 0,
            max_size_bits: 0,
        }
    }

    /// Port of `ring_buffer_capacity`.
    fn capacity(&self) -> usize {
        size_pot(self.size_bits)
    }

    /// Port of `ring_buffer_size` (in bytes).
    pub(crate) fn size(&self) -> usize {
        self.data.len() * self.unit
    }

    /// Port of `ring_buffer_get_bits_for_size`.
    fn get_bits_for_size(&self, net_size: usize) -> u32 {
        let mut max_size_bits = get_max_size_bits_for_size(net_size);
        if max_size_bits < BUFFER_DEFAULT_SIZE_POT {
            max_size_bits = BUFFER_DEFAULT_SIZE_POT;
        }
        if self.max_size_bits > 0 && max_size_bits > self.max_size_bits {
            max_size_bits = self.max_size_bits;
        }
        max_size_bits
    }

    /// Port of `ring_buffer_is_max_size_reached`.
    fn is_max_size_reached(&self) -> bool {
        let net_size = self.size() + 1;
        let size_bits = self.get_bits_for_size(net_size);
        net_size >= size_pot(size_bits)
    }

    /// Port of `ring_buffer_ensure_space`.
    fn ensure_space(&mut self, count: usize) -> io::Result<()> {
        let net_size = self.size() + count;
        let size_bits = self.get_bits_for_size(net_size);
        // The 'size_bits' value represents the required size (in POT) to store
        // 'net_size', which depending whether the buffers are bounded or not
        // might not be sufficient (i.e. we might have reached the maximum size
        // allowed).
        if net_size > size_pot(size_bits) {
            crate::log::wl_log(&format!(
                "Data too big for buffer ({} + {} > {}).\n",
                self.size(),
                count,
                size_pot(size_bits)
            ));
            return Err(errno(libc::E2BIG));
        }
        // ring_buffer_allocate: the VecDeque grows on its own; only the
        // logical capacity changes.
        self.size_bits = size_bits;
        Ok(())
    }
}

/// Port of `struct wl_connection`.
pub(crate) struct Connection {
    fd: OwnedFd,
    in_: RingBuffer<u8>,
    out: RingBuffer<u8>,
    fds_in: RingBuffer<OwnedFd>,
    fds_out: RingBuffer<OwnedFd>,
    want_flush: bool,
}

impl Connection {
    /// Port of `wl_connection_create`.
    pub(crate) fn new(fd: OwnedFd, max_buffer_size: usize) -> Connection {
        let mut c = Connection {
            fd,
            in_: RingBuffer::new(1),
            out: RingBuffer::new(1),
            fds_in: RingBuffer::new(FD_SIZE),
            fds_out: RingBuffer::new(FD_SIZE),
            want_flush: false,
        };
        c.set_max_buffer_size(max_buffer_size);
        c
    }

    /// Port of `wl_connection_set_max_buffer_size`.
    pub(crate) fn set_max_buffer_size(&mut self, max_buffer_size: usize) {
        let max_size_bits = get_max_size_bits_for_size(max_buffer_size);
        self.fds_in.max_size_bits = max_size_bits;
        let _ = self.fds_in.ensure_space(0);
        self.fds_out.max_size_bits = max_size_bits;
        let _ = self.fds_out.ensure_space(0);
        self.in_.max_size_bits = max_size_bits;
        let _ = self.in_.ensure_space(0);
        self.out.max_size_bits = max_size_bits;
        let _ = self.out.ensure_space(0);
    }

    /// Port of `wl_connection_pending_input`.
    pub(crate) fn pending_input(&self) -> usize {
        self.in_.size()
    }

    /// HyperWM addition: the bytes queued in the output ring, not yet
    /// flushed to the socket.
    pub(crate) fn queued_output_size(&self) -> usize {
        self.out.size()
    }

    /// Port of `wl_connection_copy`: copies `dst.len()` bytes from the start
    /// of the input without consuming them.
    pub(crate) fn copy_in(&self, dst: &mut [u8]) {
        for (d, s) in dst.iter_mut().zip(self.in_.data.iter()) {
            *d = *s;
        }
    }

    /// Port of `wl_connection_consume`.
    pub(crate) fn consume(&mut self, size: usize) {
        let n = size.min(self.in_.data.len());
        self.in_.data.drain(..n);
    }

    /// Port of `wl_connection_flush`: returns the number of bytes written.
    pub(crate) fn flush(&mut self) -> io::Result<usize> {
        if !self.want_flush {
            return Ok(0);
        }
        let start = self.out.size();
        while self.out.size() > 0 {
            // build_cmsg
            let nfds = self.fds_out.data.len().min(MAX_FDS_OUT);
            let borrowed: Vec<BorrowedFd<'_>> = self
                .fds_out
                .data
                .iter()
                .take(nfds)
                .map(|f| f.as_fd())
                .collect();
            let mut space =
                [MaybeUninit::<u8>::uninit(); rustix::cmsg_space!(ScmRights(MAX_FDS_OUT))];
            let mut control = SendAncillaryBuffer::new(&mut space);
            if !borrowed.is_empty() {
                control.push(SendAncillaryMessage::ScmRights(&borrowed));
            }
            let (a, b) = self.out.data.as_slices();
            let one = [IoSlice::new(&a[..1])];
            let both = [IoSlice::new(a), IoSlice::new(b)];
            // UNIX domain sockets allows to send file descriptors using
            // ancillary data. As per the UNIX domain sockets man page (man 7
            // unix), "at least one byte of real data should be sent when
            // sending ancillary data". This is why we send only a single byte
            // here, to ensure all file descriptors are sent before the bytes
            // are cleared out.
            let iov: &[IoSlice<'_>] = if nfds >= MAX_FDS_OUT { &one } else { &both };
            let len = loop {
                match rustix::net::sendmsg(
                    &self.fd,
                    iov,
                    &mut control,
                    SendFlags::NOSIGNAL | SendFlags::DONTWAIT,
                ) {
                    Err(rustix::io::Errno::INTR) => continue,
                    Err(e) => return Err(e.into()),
                    Ok(n) => break n,
                }
            };
            drop(borrowed);
            // close_fds(&connection->fds_out, MAX_FDS_OUT)
            self.fds_out.data.drain(..nfds);
            self.out.data.drain(..len);
        }
        self.want_flush = false;
        Ok(start)
    }

    /// Port of `decode_cmsg`.
    fn decode_cmsg(
        fds_in: &mut RingBuffer<OwnedFd>,
        control: &mut RecvAncillaryBuffer<'_>,
    ) -> io::Result<()> {
        let mut overflow = false;
        for cmsg in control.drain() {
            let RecvAncillaryMessage::ScmRights(fds) = cmsg else {
                continue;
            };
            let fds: Vec<OwnedFd> = fds.collect();
            let size = fds.len() * FD_SIZE;
            if overflow || fds_in.ensure_space(size).is_err() {
                overflow = true;
                drop(fds);
            } else {
                fds_in.data.extend(fds);
            }
        }
        if overflow {
            return Err(errno(libc::EOVERFLOW));
        }
        Ok(())
    }

    /// Port of `wl_connection_read`: reads until the input reaches its maximum
    /// size or the socket has no more data, and returns the pending input
    /// length. `Ok(0)` means the peer closed the connection with nothing
    /// pending.
    pub(crate) fn read(&mut self) -> io::Result<usize> {
        loop {
            let data_size = self.in_.size();
            // Stop once we've read the max buffer size.
            if self.in_.is_max_size_reached() {
                return Ok(data_size);
            }
            self.in_.ensure_space(1)?;
            let free = self.in_.capacity() - data_size;
            let mut buf = vec![0u8; free];
            let mut space =
                [MaybeUninit::<u8>::uninit(); rustix::cmsg_space!(ScmRights(MAX_FDS_OUT))];
            let mut control = RecvAncillaryBuffer::new(&mut space);
            let r = loop {
                match rustix::net::recvmsg(
                    &self.fd,
                    &mut [IoSliceMut::new(&mut buf)],
                    &mut control,
                    RecvFlags::CMSG_CLOEXEC | RecvFlags::DONTWAIT,
                ) {
                    Err(rustix::io::Errno::INTR) => continue,
                    r => break r,
                }
            };
            let len = match r {
                // EOF, return previously read data first
                Ok(m) if m.bytes == 0 => return Ok(data_size),
                Ok(m) => m.bytes,
                // nothing new read, return previously read data
                Err(rustix::io::Errno::AGAIN) if data_size > 0 => return Ok(data_size),
                Err(e) => return Err(e.into()),
            };
            Self::decode_cmsg(&mut self.fds_in, &mut control)?;
            self.in_.data.extend(&buf[..len]);
        }
    }

    /// Port of `wl_connection_write`.
    pub(crate) fn write(&mut self, data: &[u8]) -> io::Result<()> {
        self.queue(data)?;
        self.want_flush = true;
        Ok(())
    }

    /// Port of `wl_connection_queue`.
    pub(crate) fn queue(&mut self, data: &[u8]) -> io::Result<()> {
        // We want to try to flush when the buffer reaches the default maximum
        // size even if the buffer has been previously expanded.
        //
        // Otherwise the larger buffer will cause us to flush less frequently,
        // which could increase lag.
        //
        // We'd like to flush often and get the buffer size back down if possible.
        if self.out.size() + data.len() > BUFFER_DEFAULT_MAX_SIZE {
            self.want_flush = true;
            match self.flush() {
                Err(e) if e.raw_os_error() != Some(libc::EAGAIN) => return Err(e),
                _ => {}
            }
        }
        self.out.ensure_space(data.len())?;
        self.out.data.extend(data);
        Ok(())
    }

    /// Port of `wl_connection_put_fd`.
    fn put_fd(&mut self, fd: OwnedFd) -> io::Result<()> {
        if self.fds_out.size() >= MAX_FDS_OUT * FD_SIZE {
            self.want_flush = true;
            match self.flush() {
                Err(e) if e.raw_os_error() != Some(libc::EAGAIN) => return Err(e),
                _ => {}
            }
        }
        self.fds_out.ensure_space(FD_SIZE)?;
        self.fds_out.data.push_back(fd);
        Ok(())
    }

    /// Takes the next received fd (the `WL_ARG_FD` case of `wl_connection_demarshal`).
    pub(crate) fn pop_fd(&mut self) -> Option<OwnedFd> {
        self.fds_in.data.pop_front()
    }
}

/// Port of `copy_fds_to_connection`.
fn copy_fds_to_connection(fds: Vec<OwnedFd>, connection: &mut Connection) -> io::Result<()> {
    for fd in fds {
        if let Err(e) = connection.put_fd(fd) {
            crate::log::wl_log("request could not be marshaled: can't send file descriptor\n");
            return Err(e);
        }
    }
    Ok(())
}

/// Port of `wl_closure_send`.
pub(crate) fn closure_send(
    bytes: &[u8],
    fds: Vec<OwnedFd>,
    connection: &mut Connection,
) -> io::Result<()> {
    copy_fds_to_connection(fds, connection)?;
    connection.write(bytes)
}

/// Port of `wl_closure_queue`.
pub(crate) fn closure_queue(
    bytes: &[u8],
    fds: Vec<OwnedFd>,
    connection: &mut Connection,
) -> io::Result<()> {
    copy_fds_to_connection(fds, connection)?;
    connection.queue(bytes)
}

/// `div_roundup(n, 4) * 4`.
fn pad4(n: usize) -> usize {
    n.div_ceil(4) * 4
}

/// Why decoding a request failed (errno of `wl_connection_demarshal`).
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum DecodeError {
    /// EINVAL: the client sent a malformed message. (ENOMEM cannot happen:
    /// allocation failure aborts in Rust.)
    Invalid,
}

/// A demarshalled request whose object arguments are still ids
/// (`struct wl_closure` between `wl_connection_demarshal` and
/// `wl_closure_lookup_objects`).
pub(crate) struct Closure {
    pub(crate) sender_id: u32,
    pub(crate) opcode: u32,
    pub(crate) args: Vec<Argument>,
    object_ids: Vec<(usize, u32)>,
}

/// Port of `wl_closure_init`'s argument-count check.
fn closure_init(message: &Message) -> Result<usize, DecodeError> {
    let count = message.arg_count();
    if count > CLOSURE_MAX_ARGS {
        crate::log::wl_log(&format!(
            "too many args ({}) for {} (signature {})\n",
            count, message.name, message.signature
        ));
        return Err(DecodeError::Invalid);
    }
    Ok(count)
}

/// Port of `wl_connection_demarshal`: consumes `size` bytes of input (header
/// included), validates every argument against `message` and reserves new
/// ids in `objects`. Object ids are resolved later by
/// `closure_lookup_objects`.
pub(crate) fn demarshal(
    connection: &mut Connection,
    size: usize,
    objects: &mut ObjectMap,
    message: &Message,
) -> Result<Closure, DecodeError> {
    // Space for sender_id and opcode
    if size < HEADER_SIZE {
        crate::log::wl_log("message too short, invalid header\n");
        connection.consume(size);
        return Err(DecodeError::Invalid);
    }
    let count = match closure_init(message) {
        Ok(c) => c,
        Err(e) => {
            connection.consume(size);
            return Err(e);
        }
    };
    let mut bytes = vec![0u8; size];
    connection.copy_in(&mut bytes);
    let r = demarshal_args(connection, &bytes, objects, message, count);
    connection.consume(size);
    r
}

fn demarshal_args(
    connection: &mut Connection,
    bytes: &[u8],
    objects: &mut ObjectMap,
    message: &Message,
    count: usize,
) -> Result<Closure, DecodeError> {
    let words: Vec<u32> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_ne_bytes(*c))
        .collect();
    let sender_id = words[0];
    let opcode = words[1] & 0x0000_ffff;
    let mut p = 2usize;
    let end = words.len();
    let mut args = Vec::with_capacity(count);
    let mut object_ids = Vec::new();
    let too_short = || {
        crate::log::wl_log(&format!(
            "message too short, object ({}), message {}({})\n",
            sender_id as i32, message.name, message.signature
        ));
        DecodeError::Invalid
    };
    for (i, arg) in message.args().enumerate() {
        if arg.kind != ArgKind::Fd && p >= end {
            return Err(too_short());
        }
        match arg.kind {
            ArgKind::Uint => {
                args.push(Argument::Uint(words[p]));
                p += 1;
            }
            ArgKind::Int => {
                args.push(Argument::Int(words[p] as i32));
                p += 1;
            }
            ArgKind::Fixed => {
                args.push(Argument::Fixed(Fixed(words[p] as i32)));
                p += 1;
            }
            ArgKind::Str => {
                let length = words[p] as usize;
                p += 1;
                if length == 0 && !arg.nullable {
                    crate::log::wl_log(&format!(
                        "NULL string received on non-nullable type, message {}({})\n",
                        message.name, message.signature
                    ));
                    return Err(DecodeError::Invalid);
                }
                if length == 0 {
                    args.push(Argument::Str(None));
                    continue;
                }
                let length_in_u32 = length.div_ceil(4);
                if end - p < length_in_u32 {
                    return Err(too_short());
                }
                let next = p + length_in_u32;
                let start = p * 4;
                let s = &bytes[start..start + length];
                if s[length - 1] != 0 {
                    crate::log::wl_log(&format!(
                        "string not nul-terminated, message {}({})\n",
                        message.name, message.signature
                    ));
                    return Err(DecodeError::Invalid);
                }
                let strlen = s.iter().position(|b| *b == 0).unwrap_or(length);
                if strlen != length - 1 {
                    crate::log::wl_log(&format!(
                        "string has embedded nul at offset {}, message {}({})\n",
                        strlen, message.name, message.signature
                    ));
                    return Err(DecodeError::Invalid);
                }
                // PORT: invalid UTF-8 is decoded lossily (Rust strings).
                args.push(Argument::Str(Some(
                    String::from_utf8_lossy(&s[..strlen]).into_owned(),
                )));
                p = next;
            }
            ArgKind::Object => {
                let id = words[p];
                p += 1;
                if id == 0 && !arg.nullable {
                    crate::log::wl_log(&format!(
                        "NULL object received on non-nullable type, message {}({})\n",
                        message.name, message.signature
                    ));
                    return Err(DecodeError::Invalid);
                }
                object_ids.push((i, id));
                args.push(Argument::Object(None));
            }
            ArgKind::NewId => {
                let id = words[p];
                p += 1;
                if id == 0 {
                    crate::log::wl_log(&format!(
                        "NULL new ID received on non-nullable type, message {}({})\n",
                        message.name, message.signature
                    ));
                    return Err(DecodeError::Invalid);
                }
                match objects.reserve_new(id) {
                    Ok(()) => {}
                    Err(e) => {
                        if e == libc::EINVAL {
                            crate::log::wl_log(&format!(
                                "not a valid new object id ({}), message {}({})\n",
                                id, message.name, message.signature
                            ));
                        }
                        return Err(DecodeError::Invalid);
                    }
                }
                args.push(Argument::NewId(id));
            }
            ArgKind::Array => {
                let length = words[p] as usize;
                p += 1;
                let length_in_u32 = length.div_ceil(4);
                if end - p < length_in_u32 {
                    return Err(too_short());
                }
                let next = p + length_in_u32;
                let start = p * 4;
                args.push(Argument::Array(bytes[start..start + length].to_vec()));
                p = next;
            }
            ArgKind::Fd => {
                let Some(fd) = connection.pop_fd() else {
                    crate::log::wl_log(&format!(
                        "file descriptor expected, object ({}), message {}({})\n",
                        sender_id as i32, message.name, message.signature
                    ));
                    return Err(DecodeError::Invalid);
                };
                args.push(Argument::Fd(fd));
            }
        }
    }
    Ok(Closure {
        sender_id,
        opcode,
        args,
        object_ids,
    })
}

/// Port of `wl_closure_lookup_objects` (server side: no zombies).
pub(crate) fn closure_lookup_objects(
    closure: &mut Closure,
    objects: &ObjectMap,
    message: &Message,
) -> Result<(), DecodeError> {
    for &(i, id) in &closure.object_ids {
        let object = objects.lookup(id);
        if object.is_none() && id != 0 {
            crate::log::wl_log(&format!(
                "unknown object ({}), message {}({})\n",
                id, message.name, message.signature
            ));
            return Err(DecodeError::Invalid);
        }
        if let Some(object) = &object
            && let Some(Some(expected)) = message.types.get(i)
            && object.interface() != *expected
        {
            crate::log::wl_log(&format!(
                "invalid object ({}), type ({}), message {}({})\n",
                id,
                object.interface().name,
                message.name,
                message.signature
            ));
            return Err(DecodeError::Invalid);
        }
        closure.args[i] = Argument::Object(object);
    }
    Ok(())
}

/// Why encoding an event failed (`wl_closure_marshal`).
#[derive(Debug)]
pub(crate) enum EncodeError {
    /// EINVAL: a NULL value for a non-nullable argument (the logged message
    /// is upstream's).
    NullValue,
    /// The fd could not be duplicated.
    DupFailed,
}

fn kind_matches(kind: ArgKind, arg: &RawArgument) -> bool {
    matches!(
        (kind, arg),
        (ArgKind::Int, RawArgument::Int(_))
            | (ArgKind::Uint, RawArgument::Uint(_))
            | (ArgKind::Fixed, RawArgument::Fixed(_))
            | (ArgKind::Str, RawArgument::Str(_))
            | (ArgKind::Object, RawArgument::Object(_))
            | (ArgKind::NewId, RawArgument::NewId(_))
            | (ArgKind::Array, RawArgument::Array(_))
            | (ArgKind::Fd, RawArgument::Fd(_))
    )
}

/// Port of `wl_closure_marshal` + `buffer_size_for_closure` +
/// `serialize_closure`: the message bytes and the duplicated fds. A kind
/// mismatch between `args` and the signature is a compositor bug and panics
/// (upstream reads the va_list with the wrong type).
#[track_caller]
pub(crate) fn marshal(
    id: u32,
    opcode: u16,
    message: &Message,
    args: &[RawArgument],
) -> Result<(Vec<u8>, Vec<OwnedFd>), EncodeError> {
    let specs: Vec<_> = message.args().collect();
    if specs.len() > CLOSURE_MAX_ARGS {
        crate::log::wl_log(&format!(
            "too many args ({}) for {} (signature {})\n",
            specs.len(),
            message.name,
            message.signature
        ));
        return Err(EncodeError::NullValue);
    }
    assert!(
        specs.len() == args.len(),
        "event {} expects {} arguments, got {}",
        message.name,
        specs.len(),
        args.len()
    );
    let mut buf: Vec<u8> = Vec::with_capacity(64);
    buf.extend_from_slice(&id.to_ne_bytes());
    buf.extend_from_slice(&0u32.to_ne_bytes());
    let mut fds = Vec::new();
    let err_null = |i: usize| {
        crate::log::wl_log(&format!(
            "error marshalling arguments for {} (signature {}): null value passed for arg {}\n",
            message.name, message.signature, i
        ));
        EncodeError::NullValue
    };
    for (i, (spec, arg)) in specs.iter().zip(args).enumerate() {
        assert!(
            kind_matches(spec.kind, arg),
            "event {} argument {} must be '{}', got {:?}",
            message.name,
            i,
            spec.kind.letter(),
            arg
        );
        match arg {
            RawArgument::Int(v) => buf.extend_from_slice(&v.to_ne_bytes()),
            RawArgument::Uint(v) => buf.extend_from_slice(&v.to_ne_bytes()),
            RawArgument::Fixed(v) => buf.extend_from_slice(&v.0.to_ne_bytes()),
            RawArgument::Str(s) => match s {
                None => {
                    if !spec.nullable {
                        return Err(err_null(i));
                    }
                    buf.extend_from_slice(&0u32.to_ne_bytes());
                }
                Some(s) => {
                    // strlen: the C string ends at the first NUL.
                    let bytes = s.as_bytes();
                    let bytes = &bytes[..bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len())];
                    let size = bytes.len() + 1;
                    buf.extend_from_slice(&(size as u32).to_ne_bytes());
                    buf.extend_from_slice(bytes);
                    buf.resize(buf.len() + pad4(size) - bytes.len(), 0);
                }
            },
            RawArgument::Object(v) => {
                if *v == 0 && !spec.nullable {
                    return Err(err_null(i));
                }
                buf.extend_from_slice(&v.to_ne_bytes());
            }
            RawArgument::NewId(v) => {
                if *v == 0 {
                    return Err(err_null(i));
                }
                buf.extend_from_slice(&v.to_ne_bytes());
            }
            RawArgument::Array(a) => {
                buf.extend_from_slice(&(a.len() as u32).to_ne_bytes());
                buf.extend_from_slice(a);
                buf.resize(buf.len() + pad4(a.len()) - a.len(), 0);
            }
            RawArgument::Fd(fd) => {
                // SAFETY: the caller guarantees `fd` is open for this call.
                let borrowed = unsafe { BorrowedFd::borrow_raw(*fd) };
                match rustix::io::fcntl_dupfd_cloexec(borrowed, 0) {
                    Ok(dup) => fds.push(dup),
                    Err(e) => {
                        let e = io::Error::from(e);
                        crate::log::wl_log(&format!(
                            "error marshalling arguments for {}: dup failed: {}\n",
                            message.name, e
                        ));
                        return Err(EncodeError::DupFailed);
                    }
                }
            }
        }
    }
    // PORT: like upstream, the 16-bit size field is not checked here; the
    // ring buffer limit (E2BIG) bounds the message for bounded connections.
    let size = buf.len() as u32;
    buf[4..8].copy_from_slice(&((size << 16) | opcode as u32).to_ne_bytes());
    Ok((buf, fds))
}

/// One argument of a trace line, independent of request or event form.
pub(crate) enum TraceArg<'a> {
    Int(i32),
    Uint(u32),
    Fixed(Fixed),
    Str(Option<&'a str>),
    Object(Option<(&'static str, u32)>),
    NewId(Option<&'static str>, u32),
    Array(usize),
    Fd(RawFd),
}

/// Port of `wl_check_env_token`: whether the comma-separated `env` contains
/// `token` exactly.
pub(crate) fn check_env_token(env: Option<&str>, token: &str) -> bool {
    let Some(env) = env else { return false };
    env.split(',').any(|t| !t.is_empty() && t == token)
}

/// Port of `wl_closure_print` (server side: no queue name, no `n_parse`).
pub(crate) fn closure_print(
    interface: &str,
    id: u32,
    message: &Message,
    args: &[TraceArg<'_>],
    send: bool,
    discarded: bool,
    color: bool,
) {
    let c = |code: &'static str| if color { code } else { "" };
    let tp = rustix::time::clock_gettime(rustix::time::ClockId::Realtime);
    let mut line = format!(
        "{}[{:02}:{:02}:{:02}.{:06}] ",
        c(DEBUG_COLOR_GREEN),
        ((tp.tv_sec / 3600) % 24) as u32,
        ((tp.tv_sec / 60) % 60) as u32,
        (tp.tv_sec % 60) as u32,
        (tp.tv_nsec / 1000) as u32
    );
    if crate::log::include_tid() {
        line.push_str(&format!(
            "{}TID#{} ",
            c(DEBUG_COLOR_CYAN),
            rustix::thread::gettid().as_raw_nonzero()
        ));
    }
    line.push_str(&format!(
        "{}{}{}{}{}{}{}#{}{}.{}{}(",
        c(DEBUG_COLOR_RED),
        if discarded { "discarded " } else { "" },
        c(DEBUG_COLOR_RESET),
        if send { " -> " } else { "" },
        c(DEBUG_COLOR_BLUE),
        interface,
        c(DEBUG_COLOR_MAGENTA),
        id,
        c(DEBUG_COLOR_CYAN),
        message.name,
        c(DEBUG_COLOR_RESET)
    ));
    for (i, arg) in args.iter().enumerate() {
        if i > 0 {
            line.push_str(", ");
        }
        match arg {
            TraceArg::Uint(v) => line.push_str(&format!("{v}")),
            TraceArg::Int(v) => line.push_str(&format!("{v}")),
            TraceArg::Fixed(f) => line.push_str(&format_fixed(*f)),
            TraceArg::Str(Some(s)) => line.push_str(&format!("\"{s}\"")),
            TraceArg::Str(None) => line.push_str("nil"),
            TraceArg::Object(Some((name, id))) => line.push_str(&format!("{name}#{id}")),
            TraceArg::Object(None) => line.push_str("nil"),
            TraceArg::NewId(name, nval) => {
                line.push_str(&format!("new id {}#", name.unwrap_or("[unknown]")));
                if *nval != 0 {
                    line.push_str(&format!("{nval}"));
                } else {
                    line.push_str("nil");
                }
            }
            TraceArg::Array(n) => line.push_str(&format!("array[{n}]")),
            TraceArg::Fd(fd) => line.push_str(&format!("fd {fd}")),
        }
    }
    line.push_str(&format!("){}\n", c(DEBUG_COLOR_RESET)));
    let _ = io::stderr().write_all(line.as_bytes());
}

/// The `WL_ARG_FIXED` case of `wl_closure_print` (C integer division and
/// remainder; the magic number 390625 is 1e8 / 256).
pub(crate) fn format_fixed(f: Fixed) -> String {
    let f = f.0;
    if f >= 0 {
        format!("{}.{:08}", f / 256, 390625 * (f % 256))
    } else {
        format!("-{}.{:08}", f / -256, -390625 * (f % 256))
    }
}

pub(crate) fn trace_request_args<'a>(message: &Message, args: &'a [Argument]) -> Vec<TraceArg<'a>> {
    use std::os::fd::AsRawFd;
    args.iter()
        .zip(message.args())
        .map(|(a, spec)| match a {
            Argument::Int(v) => TraceArg::Int(*v),
            Argument::Uint(v) => TraceArg::Uint(*v),
            Argument::Fixed(v) => TraceArg::Fixed(*v),
            Argument::Str(s) => TraceArg::Str(s.as_deref()),
            Argument::Object(o) => {
                TraceArg::Object(o.as_ref().map(|r: &Resource| (r.class(), r.id())))
            }
            Argument::NewId(id) => TraceArg::NewId(spec.interface.map(|i| i.name), *id),
            Argument::Array(v) => TraceArg::Array(v.len()),
            Argument::Fd(fd) => TraceArg::Fd(fd.as_raw_fd()),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    //! Ported from libwayland 1.26.0 (MIT): tests/connection-test.c (the
    //! server-relevant cases; the va_list, invoke and client-side cases have
    //! no counterpart). See LICENSES/wayland-MIT.txt.
    use super::*;
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;

    const MESSAGE: &[u8; 16] = b"Hello, world\0\0\0\0";

    fn setup() -> (Connection, UnixStream) {
        let (a, b) = UnixStream::pair().unwrap();
        (
            Connection::new(OwnedFd::from(a), BUFFER_DEFAULT_MAX_SIZE),
            b,
        )
    }

    fn msg(signature: &'static str) -> &'static Message {
        Box::leak(Box::new(Message {
            name: "test",
            signature,
            types: Box::leak(vec![None; 8].into_boxed_slice()),
        }))
    }

    #[test]
    fn connection_create() {
        let (c, s) = setup();
        drop(c);
        drop(s);
    }

    #[test]
    fn connection_write() {
        let (mut c, mut s) = setup();
        c.write(MESSAGE).unwrap();
        assert_eq!(c.flush().unwrap(), MESSAGE.len());
        let mut buf = [0u8; 64];
        assert_eq!(s.read(&mut buf).unwrap(), MESSAGE.len());
        assert_eq!(&buf[..MESSAGE.len()], MESSAGE);
    }

    #[test]
    fn connection_data() {
        let (mut c, mut s) = setup();
        s.write_all(MESSAGE).unwrap();
        assert_eq!(c.read().unwrap(), MESSAGE.len());
        let mut buf = [0u8; 16];
        c.copy_in(&mut buf);
        assert_eq!(&buf, MESSAGE);
        c.consume(MESSAGE.len());
        assert_eq!(c.pending_input(), 0);
    }

    #[test]
    fn connection_queue() {
        let (mut c, mut s) = setup();
        // queue() puts data in the output buffer without flushing it.
        c.queue(MESSAGE).unwrap();
        assert_eq!(c.flush().unwrap(), 0);
        c.write(MESSAGE).unwrap();
        assert_eq!(c.flush().unwrap(), 2 * MESSAGE.len());
        let mut buf = [0u8; 64];
        assert_eq!(s.read(&mut buf).unwrap(), 2 * MESSAGE.len());
        assert_eq!(&buf[..16], MESSAGE);
        assert_eq!(&buf[16..32], MESSAGE);
    }

    #[test]
    fn read_returns_pending_data_before_eof() {
        let (mut c, mut s) = setup();
        s.write_all(MESSAGE).unwrap();
        drop(s);
        assert_eq!(c.read().unwrap(), MESSAGE.len());
        c.consume(MESSAGE.len());
        assert_eq!(c.read().unwrap(), 0);
    }

    #[test]
    fn read_stops_at_the_maximum_size() {
        let (mut c, mut s) = setup();
        s.write_all(&[0u8; 8192]).unwrap();
        // One recvmsg fills the 4096-byte ring; the next call stops at once.
        assert_eq!(c.read().unwrap(), 4096);
        assert_eq!(c.read().unwrap(), 4096);
    }

    fn words(bytes: &[u8]) -> Vec<u32> {
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| u32::from_ne_bytes(*c))
            .collect()
    }

    #[test]
    fn connection_marshal() {
        let m = |sig, args: &[RawArgument]| words(&marshal(1234, 4444, msg(sig), args).unwrap().0);
        let hdr = |size: u32| (size << 16) | 4444;
        assert_eq!(m("i", &[RawArgument::Int(42)]), vec![1234, hdr(12), 42]);
        assert_eq!(m("u", &[RawArgument::Uint(55)]), vec![1234, hdr(12), 55]);
        let s = m("s", &[RawArgument::Str(Some("frappo".into()))]);
        assert_eq!(&s[..3], &[1234, hdr(20), 7]);
        assert_eq!(
            &s[3..]
                .iter()
                .flat_map(|w| w.to_ne_bytes())
                .collect::<Vec<_>>()[..7],
            b"frappo\0"
        );
        assert_eq!(
            m("o", &[RawArgument::Object(557799)]),
            vec![1234, hdr(12), 557799]
        );
        assert_eq!(
            m("n", &[RawArgument::NewId(557799)]),
            vec![1234, hdr(12), 557799]
        );
        let a = m(
            "a",
            &[RawArgument::Array(b"abcdefghijklmnopqrstuvwxyz\0".to_vec())],
        );
        assert_eq!(&a[..3], &[1234, hdr(8 + 4 + 28), 27]);
        // An fd travels out of band.
        let file = std::fs::File::open("/dev/null").unwrap();
        let (bytes, fds) = marshal(
            1234,
            4444,
            msg("h"),
            &[RawArgument::Fd(std::os::fd::AsRawFd::as_raw_fd(&file))],
        )
        .unwrap();
        assert_eq!(words(&bytes), vec![1234, hdr(8)]);
        assert_eq!(fds.len(), 1);
    }

    #[test]
    fn connection_marshal_nullables() {
        assert!(matches!(
            marshal(1, 0, msg("o"), &[RawArgument::Object(0)]),
            Err(EncodeError::NullValue)
        ));
        assert!(matches!(
            marshal(1, 0, msg("s"), &[RawArgument::Str(None)]),
            Err(EncodeError::NullValue)
        ));
        // A new_id is never nullable, even with '?'.
        assert!(matches!(
            marshal(1, 0, msg("?n"), &[RawArgument::NewId(0)]),
            Err(EncodeError::NullValue)
        ));
        assert_eq!(
            words(
                &marshal(1, 0, msg("?o"), &[RawArgument::Object(0)])
                    .unwrap()
                    .0
            )[2],
            0
        );
        assert_eq!(
            words(
                &marshal(1, 0, msg("?s"), &[RawArgument::Str(None)])
                    .unwrap()
                    .0
            )[2],
            0
        );
    }

    #[test]
    #[should_panic(expected = "must be 'u'")]
    fn marshal_kind_mismatch_panics() {
        let _ = marshal(5, 0, msg("u"), &[RawArgument::Int(7)]);
    }

    fn demarshal_words(sig: &'static str, msg_words: &[u32]) -> Result<Closure, DecodeError> {
        let (mut c, _s) = setup();
        let bytes: Vec<u8> = msg_words.iter().flat_map(|w| w.to_ne_bytes()).collect();
        c.in_.data.extend(&bytes);
        let mut map = ObjectMap::new();
        let size = (msg_words[1] >> 16) as usize;
        let r = demarshal(&mut c, size, &mut map, msg(sig));
        assert_eq!(c.pending_input(), bytes.len() - size.min(bytes.len()));
        r
    }

    #[test]
    fn connection_demarshal() {
        let c = demarshal_words("u", &[400200, 12 << 16, 8000]).unwrap();
        assert_eq!(c.sender_id, 400200);
        assert!(matches!(c.args[0], Argument::Uint(8000)));
        let c = demarshal_words("i", &[400200, 12 << 16, (-557799i32) as u32]).unwrap();
        assert!(matches!(c.args[0], Argument::Int(-557799)));
        let mut w = vec![400200, 0, 0];
        w.extend(words(b"superdude\0\0\0"));
        w[1] = (w.len() as u32 * 4) << 16;
        w[2] = 10;
        let c = demarshal_words("s", &w).unwrap();
        assert!(matches!(&c.args[0], Argument::Str(Some(s)) if s == "superdude"));
        let c = demarshal_words("f", &[400200, 12 << 16, 0x7fff_ffff]).unwrap();
        assert!(matches!(c.args[0], Argument::Fixed(Fixed(0x7fff_ffff))));
    }

    #[test]
    fn connection_demarshal_null_strings() {
        let c = demarshal_words("?s", &[400200, 12 << 16, 0]).unwrap();
        assert!(matches!(&c.args[0], Argument::Str(None)));
        assert!(demarshal_words("s", &[400200, 12 << 16, 0]).is_err());
    }

    #[test]
    fn connection_demarshal_failures() {
        let overflowing_values = [
            0xffff_ffffu32,
            0xffff_fffe,
            0xffff_fffd,
            0xffff_fffc,
            0xffff_f000,
            0xffff_d000,
            0xffff_c000,
            0xffff_b000,
        ];
        for v in overflowing_values {
            assert!(demarshal_words("s", &[0, 12 << 16, v]).is_err());
            assert!(demarshal_words("a", &[0, 12 << 16, v]).is_err());
        }
    }

    #[test]
    fn demarshal_rejects_embedded_nul_and_short_header() {
        let mut w = vec![1, 0, 4];
        w.extend(words(b"a\0b\0"));
        w[1] = (w.len() as u32 * 4) << 16;
        assert!(demarshal_words("s", &w).is_err());
        assert!(demarshal_words("u", &[5, 4 << 16, 1]).is_err());
        assert!(demarshal_words("u", &[5, 8 << 16, 1]).is_err());
    }

    #[test]
    fn demarshal_rejects_too_many_args() {
        let sig: &'static str = Box::leak("u".repeat(CLOSURE_MAX_ARGS + 1).into_boxed_str());
        let m = Box::leak(Box::new(Message {
            name: "test",
            signature: sig,
            types: Box::leak(vec![None; 21].into_boxed_slice()),
        }));
        let (mut c, _s) = setup();
        c.in_.data.extend([0u8; 8]);
        let mut map = ObjectMap::new();
        assert!(demarshal(&mut c, 8, &mut map, m).is_err());
        assert_eq!(c.pending_input(), 0);
    }

    fn marshal_send(c: &mut Connection, sig: &'static str, args: &[RawArgument]) -> io::Result<()> {
        let (bytes, fds) = marshal(1234, 0, msg(sig), args).map_err(|_| errno(libc::EINVAL))?;
        closure_send(&bytes, fds, c)
    }

    #[test]
    fn connection_marshal_alot() {
        // Enough iterations to wrap the circular buffers for both regular
        // data and fds.
        let (a, b) = UnixStream::pair().unwrap();
        let mut tx = Connection::new(OwnedFd::from(a), BUFFER_DEFAULT_MAX_SIZE);
        let mut rx = Connection::new(OwnedFd::from(b), BUFFER_DEFAULT_MAX_SIZE);
        let file = std::fs::File::open("/dev/null").unwrap();
        let raw = std::os::fd::AsRawFd::as_raw_fd(&file);
        for _ in 0..2000 {
            marshal_send(&mut tx, "h", &[RawArgument::Fd(raw)]).unwrap();
            tx.flush().unwrap();
            assert_eq!(rx.read().unwrap(), 8);
            let mut map = ObjectMap::new();
            let c = demarshal(&mut rx, 8, &mut map, msg("h")).unwrap();
            assert!(matches!(c.args[0], Argument::Fd(_)));
        }
    }

    fn big_string(len: usize) -> RawArgument {
        RawArgument::Str(Some(" ".repeat(len - 1)))
    }

    #[test]
    fn connection_marshal_too_big() {
        let (mut c, _s) = setup();
        let e = marshal_send(&mut c, "s", &[big_string(5000)]).unwrap_err();
        assert_eq!(e.raw_os_error(), Some(libc::E2BIG));
    }

    #[test]
    fn connection_marshal_big_enough() {
        let (mut c, _s) = setup();
        c.set_max_buffer_size(5120);
        marshal_send(&mut c, "s", &[big_string(5000)]).unwrap();
    }

    #[test]
    fn connection_marshal_unbounded_boundary_size() {
        // A string of length 8178 requires a buffer size of exactly 2^13.
        let (mut c, _s) = setup();
        c.set_max_buffer_size(0);
        marshal_send(&mut c, "s", &[big_string(8178)]).unwrap();
    }

    #[test]
    fn buffer_size_bits() {
        assert_eq!(get_max_size_bits_for_size(0), 0);
        assert_eq!(get_max_size_bits_for_size(1), 12);
        assert_eq!(get_max_size_bits_for_size(4096), 12);
        assert_eq!(get_max_size_bits_for_size(4097), 13);
    }

    #[test]
    fn more_fds_than_one_sendmsg_carries_arrive_before_their_messages() {
        let (a, b) = UnixStream::pair().unwrap();
        let mut tx = Connection::new(OwnedFd::from(a), 0);
        let mut rx = Connection::new(OwnedFd::from(b), 0);
        let file = std::fs::File::open("/dev/null").unwrap();
        let raw = std::os::fd::AsRawFd::as_raw_fd(&file);
        for _ in 0..40 {
            let (bytes, fds) = marshal(1, 0, msg("h"), &[RawArgument::Fd(raw)]).unwrap();
            closure_queue(&bytes, fds, &mut tx).unwrap();
        }
        tx.write(&[]).unwrap();
        tx.flush().unwrap();
        assert!(tx.fds_out.data.is_empty());
        let mut fds = 0;
        while rx.pending_input() < 40 * 8 {
            rx.read().unwrap();
            while rx.pop_fd().is_some() {
                fds += 1;
            }
            // Every message received so far has its fd.
            assert!(fds * 8 >= rx.pending_input());
        }
        assert_eq!(fds, 40);
    }

    #[test]
    fn check_env_token_matches_whole_tokens() {
        assert!(check_env_token(Some("server"), "server"));
        assert!(check_env_token(Some("client,,server"), "server"));
        assert!(check_env_token(Some("1"), "1"));
        assert!(!check_env_token(Some("10"), "1"));
        assert!(!check_env_token(Some("servers"), "server"));
        assert!(!check_env_token(None, "server"));
    }

    #[test]
    fn fixed_trace_format() {
        assert_eq!(format_fixed(Fixed::from_i32(5)), "5.00000000");
        assert_eq!(format_fixed(Fixed(128)), "0.50000000");
        assert_eq!(format_fixed(Fixed(-384)), "-1.50000000");
    }
}
