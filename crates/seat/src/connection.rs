// Ported from seatd 0.9.3 (MIT):
//   common/connection.c
//   include/connection.h
// See LICENSES/seatd-MIT.txt.
//
// PORT: `struct connection` owns its socket as `OwnedFd` instead of borrowing an `int fd`
// PORT: the fd ring buffers (`fds_in`, `fds_out`) are bounded `VecDeque<OwnedFd>` of at most `MAX_FDS` entries, so no raw fd is ever reinterpreted from bytes
// PORT: functions return `Result<_, Errno>` instead of -1 plus `errno`

//! The buffered unix-socket connection of the seatd protocol, with SCM_RIGHTS
//! fd passing.

use std::collections::VecDeque;
use std::io::{IoSlice, IoSliceMut};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};

use rustix::io::Errno;
use rustix::net::{
    RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, SendAncillaryBuffer,
    SendAncillaryMessage, SendFlags,
};

pub const CONNECTION_BUFFER_SIZE: usize = 256;

pub const MAX_FDS: usize = CONNECTION_BUFFER_SIZE / size_of::<i32>();

const BUFFER_MASK: u32 = (CONNECTION_BUFFER_SIZE - 1) as u32;

/// `struct connection_buffer`: a byte ring buffer indexed by free-running
/// `head` and `tail` counters.
#[derive(Clone, Debug)]
struct ConnectionBuffer {
    head: u32,
    tail: u32,
    data: [u8; CONNECTION_BUFFER_SIZE],
}

impl Default for ConnectionBuffer {
    fn default() -> Self {
        Self {
            head: 0,
            tail: 0,
            data: [0; CONNECTION_BUFFER_SIZE],
        }
    }
}

fn connection_buffer_mask(idx: u32) -> usize {
    (idx & BUFFER_MASK) as usize
}

impl ConnectionBuffer {
    fn size(&self) -> usize {
        self.head.wrapping_sub(self.tail) as usize
    }

    fn consume(&mut self, size: usize) {
        self.tail = self.tail.wrapping_add(size as u32);
    }

    fn restore(&mut self, size: usize) {
        self.tail = self.tail.wrapping_sub(size as u32);
    }

    /// The readable region, up to two slices when the buffer has wrapped around
    /// (`connection_buffer_get_iov`).
    fn get_slices(&self) -> (&[u8], &[u8]) {
        let head = connection_buffer_mask(self.head);
        let tail = connection_buffer_mask(self.tail);
        if tail < head {
            (&self.data[tail..head], &[])
        } else if head == 0 {
            (&self.data[tail..], &[])
        } else {
            (&self.data[tail..], &self.data[..head])
        }
    }

    /// The writable region, up to two slices when the buffer has wrapped around
    /// (`connection_buffer_put_iov`).
    fn put_slices(&mut self) -> (&mut [u8], &mut [u8]) {
        let head = connection_buffer_mask(self.head);
        let tail = connection_buffer_mask(self.tail);
        if head < tail {
            (&mut self.data[head..tail], &mut [])
        } else if tail == 0 {
            (&mut self.data[head..], &mut [])
        } else {
            let (low, high) = self.data.split_at_mut(head);
            (high, &mut low[..tail])
        }
    }

    /// Copies from the ring buffer into a linear buffer (`connection_buffer_copy`).
    fn copy(&self, dst: &mut [u8]) {
        let count = dst.len();
        let tail = connection_buffer_mask(self.tail);
        if tail + count <= CONNECTION_BUFFER_SIZE {
            dst.copy_from_slice(&self.data[tail..tail + count]);
            return;
        }

        let size = CONNECTION_BUFFER_SIZE - tail;
        dst[..size].copy_from_slice(&self.data[tail..]);
        dst[size..].copy_from_slice(&self.data[..count - size]);
    }

    /// Copies from a linear buffer into the ring buffer (`connection_buffer_put`).
    fn put(&mut self, data: &[u8]) -> Result<(), Errno> {
        let count = data.len();
        if count > CONNECTION_BUFFER_SIZE {
            return Err(Errno::OVERFLOW);
        }

        let head = connection_buffer_mask(self.head);
        if head + count <= CONNECTION_BUFFER_SIZE {
            self.data[head..head + count].copy_from_slice(data);
        } else {
            let size = CONNECTION_BUFFER_SIZE - head;
            self.data[head..].copy_from_slice(&data[..size]);
            self.data[..count - size].copy_from_slice(&data[size..]);
        }

        self.head = self.head.wrapping_add(count as u32);
        Ok(())
    }
}

/// `struct connection`.
#[derive(Debug)]
pub struct Connection {
    in_: ConnectionBuffer,
    out: ConnectionBuffer,
    fds_in: VecDeque<OwnedFd>,
    fds_out: VecDeque<OwnedFd>,
    fd: OwnedFd,
    want_flush: bool,
}

impl Connection {
    /// Wraps a connected, non-blocking unix stream socket.
    pub fn new(fd: OwnedFd) -> Connection {
        Connection {
            in_: ConnectionBuffer::default(),
            out: ConnectionBuffer::default(),
            fds_in: VecDeque::new(),
            fds_out: VecDeque::new(),
            fd,
            want_flush: false,
        }
    }

    /// The socket, for polling and `shutdown`.
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }

    /// Queues the fds received in the ancillary data (`decode_cmsg`).
    fn decode_cmsg(
        fds_in: &mut VecDeque<OwnedFd>,
        control: &mut RecvAncillaryBuffer<'_>,
    ) -> Result<(), Errno> {
        let mut overflow = false;
        for message in control.drain() {
            let RecvAncillaryMessage::ScmRights(fds) = message else {
                continue;
            };

            let fds: Vec<OwnedFd> = fds.collect();
            let max = MAX_FDS - fds_in.len();
            if fds.len() > max || overflow {
                overflow = true;
                // The fds are closed when `fds` drops.
            } else {
                fds_in.extend(fds);
            }
        }

        if overflow {
            return Err(Errno::OVERFLOW);
        }
        Ok(())
    }

    /// Reads whatever is available without blocking. Returns the number of
    /// bytes now buffered.
    pub fn read(&mut self) -> Result<usize, Errno> {
        if self.in_.size() >= CONNECTION_BUFFER_SIZE {
            return Err(Errno::OVERFLOW);
        }

        let mut cmsg_space =
            vec![MaybeUninit::<u8>::uninit(); rustix::cmsg_space!(ScmRights(MAX_FDS))];
        let mut control = RecvAncillaryBuffer::new(&mut cmsg_space);

        let len = loop {
            let (first, second) = self.in_.put_slices();
            let mut iov = [IoSliceMut::new(first), IoSliceMut::new(second)];
            let iov = if iov[1].is_empty() {
                &mut iov[..1]
            } else {
                &mut iov[..]
            };
            match rustix::net::recvmsg(
                &self.fd,
                iov,
                &mut control,
                RecvFlags::DONTWAIT | RecvFlags::CMSG_CLOEXEC,
            ) {
                Ok(msg) => break msg.bytes,
                Err(Errno::INTR) => continue,
                Err(e) => return Err(e),
            }
        };

        Self::decode_cmsg(&mut self.fds_in, &mut control)?;
        self.in_.head = self.in_.head.wrapping_add(len as u32);

        Ok(self.in_.size())
    }

    /// Sends everything buffered, with the queued fds attached to the first
    /// message. Returns the number of bytes sent.
    pub fn flush(&mut self) -> Result<usize, Errno> {
        if !self.want_flush {
            return Ok(0);
        }

        let tail = self.out.tail;
        while self.out.head.wrapping_sub(self.out.tail) > 0 {
            let len = loop {
                let (first, second) = self.out.get_slices();
                let iov = [IoSlice::new(first), IoSlice::new(second)];
                let iov = if iov[1].is_empty() {
                    &iov[..1]
                } else {
                    &iov[..]
                };

                let mut cmsg_space =
                    vec![MaybeUninit::<u8>::uninit(); rustix::cmsg_space!(ScmRights(MAX_FDS))];
                let mut control = SendAncillaryBuffer::new(&mut cmsg_space);
                let borrowed: Vec<BorrowedFd<'_>> = self
                    .fds_out
                    .iter()
                    .take(MAX_FDS)
                    .map(|fd| fd.as_fd())
                    .collect();
                if !borrowed.is_empty() {
                    control.push(SendAncillaryMessage::ScmRights(&borrowed));
                }

                match rustix::net::sendmsg(
                    &self.fd,
                    iov,
                    &mut control,
                    SendFlags::NOSIGNAL | SendFlags::DONTWAIT,
                ) {
                    Ok(len) => break len,
                    Err(Errno::INTR) => continue,
                    Err(e) => return Err(e),
                }
            };
            self.fds_out.clear(); // closes the fds that were sent
            self.out.tail = self.out.tail.wrapping_add(len as u32);
        }
        self.want_flush = false;
        Ok(self.out.head.wrapping_sub(tail) as usize)
    }

    /// Appends `data` to the output buffer, flushing first if it would not fit.
    pub fn put(&mut self, data: &[u8]) -> Result<(), Errno> {
        if self.out.size() + data.len() > CONNECTION_BUFFER_SIZE {
            self.want_flush = true;
            self.flush()?;
        }

        self.out.put(data)?;

        self.want_flush = true;
        Ok(())
    }

    /// Queues an fd to be sent with the next flush; the connection takes
    /// ownership.
    pub fn put_fd(&mut self, fd: OwnedFd) -> Result<(), Errno> {
        if self.fds_out.len() >= MAX_FDS {
            return Err(Errno::OVERFLOW);
        }

        self.fds_out.push_back(fd);
        Ok(())
    }

    /// Number of received bytes not yet consumed.
    pub fn pending(&self) -> usize {
        self.in_.size()
    }

    /// Consumes `dst.len()` received bytes into `dst`, or fails with `EAGAIN`
    /// without consuming anything.
    pub fn get(&mut self, dst: &mut [u8]) -> Result<usize, Errno> {
        let count = dst.len();
        if count > self.in_.size() {
            return Err(Errno::AGAIN);
        }
        self.in_.copy(dst);
        self.in_.consume(count);
        Ok(count)
    }

    /// Takes the oldest received fd, or fails with `EAGAIN`.
    pub fn get_fd(&mut self) -> Result<OwnedFd, Errno> {
        self.fds_in.pop_front().ok_or(Errno::AGAIN)
    }

    /// Puts back the last `count` consumed bytes.
    pub fn restore(&mut self, count: usize) {
        self.in_.restore(count);
    }

    /// Closes every fd still queued in either direction.
    pub fn close_fds(&mut self) {
        self.fds_in.clear();
        self.fds_out.clear();
    }
}
