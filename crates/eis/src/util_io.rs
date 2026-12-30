// Ported from libei 1.6.0 (MIT):
//   src/util-io.c
//   src/util-io.h
// See LICENSES/libei-MIT.txt.
//
// PORT: only the socket parts libeis uses are ported: `xread_with_fds`, `xsend_with_fd`.
// PORT: file descriptors are `OwnedFd`/`BorrowedFd` (close-on-drop) instead of `int` and -1.

use rustix::io::Errno;
use rustix::net::{
    RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, SendAncillaryBuffer,
    SendAncillaryMessage, SendFlags, recvmsg, sendmsg,
};
use std::collections::VecDeque;
use std::io::{IoSlice, IoSliceMut};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};

/// The most descriptors one message may carry (`MAX_FDS` upstream).
pub const MAX_FDS: usize = 32;

/// `xread_with_fds()`: reads into `buf` and appends any received descriptors to `fds`.
/// A return of 0 means the peer closed the connection.
pub fn read_with_fds(
    sock: impl AsFd,
    buf: &mut [u8],
    fds: &mut VecDeque<OwnedFd>,
) -> Result<usize, Errno> {
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(MAX_FDS))];
    let mut control = RecvAncillaryBuffer::new(&mut space);
    let received = recvmsg(
        sock.as_fd(),
        &mut [IoSliceMut::new(buf)],
        &mut control,
        RecvFlags::CMSG_CLOEXEC,
    )?;
    for msg in control.drain() {
        if let RecvAncillaryMessage::ScmRights(received_fds) = msg {
            fds.extend(received_fds);
        }
    }
    Ok(received.bytes)
}

/// `xsend_with_fd()`: sends `data` with the descriptors attached (`SCM_RIGHTS`).
/// Returns how many bytes were written, which may be fewer than `data.len()`.
pub fn send_with_fds(sock: impl AsFd, data: &[u8], fds: &[OwnedFd]) -> Result<usize, Errno> {
    if fds.len() > MAX_FDS {
        return Err(Errno::INVAL);
    }
    let borrowed: Vec<BorrowedFd<'_>> = fds.iter().map(|f| f.as_fd()).collect();
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(MAX_FDS))];
    let mut control = SendAncillaryBuffer::new(&mut space);
    if !borrowed.is_empty() {
        control.push(SendAncillaryMessage::ScmRights(&borrowed));
    }
    sendmsg(
        sock.as_fd(),
        &[IoSlice::new(data)],
        &mut control,
        SendFlags::NOSIGNAL,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustix::net::{AddressFamily, SocketFlags, SocketType, socketpair};
    use std::io::{Read, Seek, SeekFrom, Write};

    fn pair() -> (OwnedFd, OwnedFd) {
        socketpair(
            AddressFamily::UNIX,
            SocketType::STREAM,
            SocketFlags::NONBLOCK | SocketFlags::CLOEXEC,
            None,
        )
        .unwrap()
    }

    #[test]
    fn pass_fd() {
        let (left, right) = pair();
        let mut files = Vec::new();
        for idx in 0..4 {
            // anonymous files, nothing touches the file system
            let fd =
                rustix::fs::memfd_create("util-io-test", rustix::fs::MemfdFlags::CLOEXEC).unwrap();
            let mut f = std::fs::File::from(fd);
            writeln!(f, "foo {idx}").unwrap();
            files.push(f);
        }
        let owned: Vec<OwnedFd> = files
            .iter()
            .map(|f| f.as_fd().try_clone_to_owned().unwrap())
            .collect();

        let data = b"some data\n";
        assert_eq!(send_with_fds(&left, data, &owned).unwrap(), data.len());

        let mut buf = [0u8; 64];
        let mut fds = VecDeque::new();
        let n = read_with_fds(&right, &mut buf, &mut fds).unwrap();
        assert_eq!(&buf[..n], data);
        assert_eq!(fds.len(), 4);
        for (idx, fd) in fds.into_iter().enumerate() {
            let mut f = std::fs::File::from(fd);
            f.seek(SeekFrom::Start(0)).unwrap();
            let mut s = String::new();
            f.read_to_string(&mut s).unwrap();
            assert_eq!(s, format!("foo {idx}\n"));
        }
    }

    #[test]
    fn plain_send_and_eof() {
        let (left, right) = pair();
        assert_eq!(send_with_fds(&left, b"abc", &[]).unwrap(), 3);
        let mut buf = [0u8; 8];
        let mut fds = VecDeque::new();
        assert_eq!(read_with_fds(&right, &mut buf, &mut fds).unwrap(), 3);
        assert_eq!(read_with_fds(&right, &mut buf, &mut fds), Err(Errno::AGAIN));
        drop(left);
        assert_eq!(read_with_fds(&right, &mut buf, &mut fds).unwrap(), 0);
    }

    #[test]
    fn too_many_fds() {
        let (left, _right) = pair();
        let (a, _b) = pair();
        let fds: Vec<OwnedFd> = (0..MAX_FDS + 1)
            .map(|_| a.as_fd().try_clone_to_owned().unwrap())
            .collect();
        assert_eq!(send_with_fds(&left, b"x", &fds), Err(Errno::INVAL));
    }
}
