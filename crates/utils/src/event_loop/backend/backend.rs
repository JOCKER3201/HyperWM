// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Only the epoll backend exists, which is what the Linux (musl and glibc) build
// needs.
// The backend state is flattened into `EventLoopBackend`. `errno` texts come from
// `std::io::Error` (POSIX `strerror_r` through std), so they carry a trailing
// "(os error N)".
// The executor's wake function cannot capture a raw pointer to the backend; it
// captures `wake_handle()`, a shared handle on the same eventfd, and
// `signal_wake_fd` writes to it. The loop clears the wake function before the
// backend is destroyed.

use std::collections::HashMap;
use std::io;
use std::os::fd::RawFd;
use std::sync::Arc;

use crate::animation::animated_variable::steady_now;
use crate::event_loop::event_mask::{EventMask, FdEventMask};
use crate::event_loop::timer::Timestamp;
use crate::memory::{Mut, Object, Up, make_unique};
use crate::os::FileDescriptor;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum BackendEventType {
    Fd,
    Timer,
    Wake,
}

#[derive(Clone, Copy, Debug)]
pub struct BackendEvent {
    pub type_: BackendEventType,
    pub source_id: usize,
    pub events: FdEventMask,
}

const TIMER_ID: usize = usize::MAX;
const WAKE_ID: usize = 0;

fn system_error(operation: &str) -> String {
    format!("{operation}: {}", io::Error::last_os_error())
}

fn last_errno() -> i32 {
    io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

fn epoll_mask(mask: FdEventMask) -> u32 {
    let mut events: u32 = 0;
    if (mask & EventMask::Readable).is_set() {
        events |= libc::EPOLLIN as u32;
    }
    if (mask & EventMask::Writable).is_set() {
        events |= libc::EPOLLOUT as u32;
    }
    events |= libc::EPOLLRDHUP as u32;
    events
}

fn event_mask(events: u32) -> FdEventMask {
    let mut mask: FdEventMask = EventMask::Empty.into();
    if events & libc::EPOLLIN as u32 != 0 {
        mask |= EventMask::Readable.into();
    }
    if events & libc::EPOLLOUT as u32 != 0 {
        mask |= EventMask::Writable.into();
    }
    if events & (libc::EPOLLHUP | libc::EPOLLRDHUP) as u32 != 0 {
        mask |= EventMask::Hup.into();
    }
    if events & libc::EPOLLERR as u32 != 0 {
        mask |= EventMask::Error.into();
    }
    mask
}

fn drain_counter_fd(fd: RawFd) {
    let mut value: u64 = 0;
    loop {
        // SAFETY: `value` is a valid 8-byte buffer for the duration of the call.
        let r = unsafe { libc::read(fd, (&mut value as *mut u64).cast(), size_of::<u64>()) };
        if !(r < 0 && last_errno() == libc::EINTR) {
            break;
        }
    }
}

/// Wakes the event loop by writing to a shared handle of its wake eventfd.
pub fn signal_wake_fd(wake_fd: &FileDescriptor) {
    let value: u64 = 1;
    loop {
        // SAFETY: `value` is a valid 8-byte buffer for the duration of the call.
        let r = unsafe {
            libc::write(
                wake_fd.get(),
                (&value as *const u64).cast(),
                size_of::<u64>(),
            )
        };
        if r >= 0 {
            return;
        }
        if last_errno() == libc::EINTR {
            continue;
        }
        return;
    }
}

struct Registration {
    fd: RawFd,
    mask: FdEventMask,
    registered: bool,
}

pub struct EventLoopBackend {
    epoll_fd: FileDescriptor,
    timer_fd: FileDescriptor,
    wake_fd: Arc<FileDescriptor>,
    registrations: Mut<HashMap<usize, Registration>>,
}

impl Object for EventLoopBackend {}

fn raw_fd(fd: RawFd) -> FileDescriptor {
    // SAFETY: `fd` is -1 or a freshly created descriptor that nothing else owns.
    unsafe { FileDescriptor::from_raw(fd) }
}

impl EventLoopBackend {
    pub fn create() -> Result<Up<EventLoopBackend>, String> {
        // SAFETY: plain syscalls with constant flags.
        let epoll_fd = raw_fd(unsafe { libc::epoll_create1(libc::EPOLL_CLOEXEC) });
        if !epoll_fd.is_valid() {
            return Err(system_error("epoll_create1"));
        }

        // SAFETY: as above.
        let timer_fd = raw_fd(unsafe {
            libc::timerfd_create(
                libc::CLOCK_MONOTONIC,
                libc::TFD_CLOEXEC | libc::TFD_NONBLOCK,
            )
        });
        if !timer_fd.is_valid() {
            return Err(system_error("timerfd_create"));
        }

        // SAFETY: as above.
        let wake_fd = raw_fd(unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) });
        if !wake_fd.is_valid() {
            return Err(system_error("eventfd"));
        }

        let mut timer_event = libc::epoll_event {
            events: libc::EPOLLIN as u32,
            u64: TIMER_ID as u64,
        };
        // SAFETY: both descriptors are open and `timer_event` is valid.
        if unsafe {
            libc::epoll_ctl(
                epoll_fd.get(),
                libc::EPOLL_CTL_ADD,
                timer_fd.get(),
                &mut timer_event,
            )
        } < 0
        {
            return Err(system_error("epoll_ctl(ADD timer)"));
        }

        let mut wake_event = libc::epoll_event {
            events: libc::EPOLLIN as u32,
            u64: WAKE_ID as u64,
        };
        // SAFETY: both descriptors are open and `wake_event` is valid.
        if unsafe {
            libc::epoll_ctl(
                epoll_fd.get(),
                libc::EPOLL_CTL_ADD,
                wake_fd.get(),
                &mut wake_event,
            )
        } < 0
        {
            return Err(system_error("epoll_ctl(ADD wake)"));
        }

        Ok(make_unique(EventLoopBackend {
            epoll_fd,
            timer_fd,
            wake_fd: Arc::new(wake_fd),
            registrations: Mut::new(HashMap::new()),
        }))
    }

    pub fn fd(&self) -> RawFd {
        self.epoll_fd.get()
    }

    pub fn add_fd(&self, source_id: usize, fd: RawFd, mask: FdEventMask) -> Result<(), String> {
        if self.registrations.borrow().contains_key(&source_id) {
            return Err("file descriptor source is already registered".to_string());
        }

        let mut registration = Registration {
            fd,
            mask,
            registered: false,
        };

        if mask.is_set() {
            let mut event = libc::epoll_event {
                events: epoll_mask(mask),
                u64: source_id as u64,
            };
            // SAFETY: the epoll descriptor is open and `event` is valid.
            if unsafe { libc::epoll_ctl(self.epoll_fd.get(), libc::EPOLL_CTL_ADD, fd, &mut event) }
                < 0
            {
                return Err(system_error("epoll_ctl(ADD)"));
            }
            registration.registered = true;
        }

        self.registrations
            .borrow_mut()
            .insert(source_id, registration);
        Ok(())
    }

    pub fn update_fd(&self, source_id: usize, fd: RawFd, mask: FdEventMask) -> Result<(), String> {
        let mut registrations = self.registrations.borrow_mut();
        let Some(registration) = registrations.get_mut(&source_id).filter(|r| r.fd == fd) else {
            return Err("file descriptor source has been removed".to_string());
        };

        if !mask.is_set() && registration.registered {
            // SAFETY: the epoll descriptor is open; DEL ignores the event pointer.
            if unsafe {
                libc::epoll_ctl(
                    self.epoll_fd.get(),
                    libc::EPOLL_CTL_DEL,
                    fd,
                    std::ptr::null_mut(),
                )
            } < 0
            {
                return Err(system_error("epoll_ctl(DEL)"));
            }
            registration.registered = false;
        } else if mask.is_set() {
            let mut event = libc::epoll_event {
                events: epoll_mask(mask),
                u64: source_id as u64,
            };
            let operation = if registration.registered {
                libc::EPOLL_CTL_MOD
            } else {
                libc::EPOLL_CTL_ADD
            };
            // SAFETY: the epoll descriptor is open and `event` is valid.
            if unsafe { libc::epoll_ctl(self.epoll_fd.get(), operation, fd, &mut event) } < 0 {
                return Err(system_error(if operation == libc::EPOLL_CTL_MOD {
                    "epoll_ctl(MOD)"
                } else {
                    "epoll_ctl(ADD)"
                }));
            }
            registration.registered = true;
        }

        registration.mask = mask;
        Ok(())
    }

    pub fn remove_fd(&self, source_id: usize, fd: RawFd) {
        let mut registrations = self.registrations.borrow_mut();
        let Some(registration) = registrations.get(&source_id).filter(|r| r.fd == fd) else {
            return;
        };

        if registration.registered {
            // SAFETY: the epoll descriptor is open; DEL ignores the event pointer.
            unsafe {
                libc::epoll_ctl(
                    self.epoll_fd.get(),
                    libc::EPOLL_CTL_DEL,
                    fd,
                    std::ptr::null_mut(),
                )
            };
        }
        registrations.remove(&source_id);
    }

    pub fn rearm_fd(
        &self,
        _source_id: usize,
        _fd: RawFd,
        _mask: FdEventMask,
    ) -> Result<(), String> {
        Ok(())
    }

    pub fn arm_timer(&self, deadline: Option<Timestamp>) -> Result<(), String> {
        // SAFETY: itimerspec is plain old data; all-zero disarms the timer.
        let mut spec: libc::itimerspec = unsafe { std::mem::zeroed() };
        if let Some(deadline) = deadline {
            let mut remaining = deadline.saturating_sub(steady_now());
            if remaining.is_zero() {
                remaining = std::time::Duration::from_nanos(1);
            }

            // The largest value of the (platform dependent) signed `time_t`.
            let max_seconds = (1u64 << (8 * size_of_val(&spec.it_value.tv_sec) - 1)) - 1;
            let seconds = remaining.as_secs().min(max_seconds);
            let nanos =
                (remaining - std::time::Duration::from_secs(remaining.as_secs())).subsec_nanos();
            spec.it_value = libc::timespec {
                tv_sec: seconds as _,
                tv_nsec: nanos.min(999_999_999) as _,
            };
        }

        // SAFETY: the timer descriptor is open and `spec` is valid.
        if unsafe { libc::timerfd_settime(self.timer_fd.get(), 0, &spec, std::ptr::null_mut()) } < 0
        {
            return Err(system_error("timerfd_settime"));
        }
        Ok(())
    }

    pub fn signal_wake(&self) {
        signal_wake_fd(&self.wake_fd);
    }

    /// A shared handle on the wake eventfd (see the header of this file).
    pub fn wake_handle(&self) -> Arc<FileDescriptor> {
        self.wake_fd.clone()
    }

    pub fn wait(&self, timeout: i32, maximum_events: usize) -> Result<Vec<BackendEvent>, String> {
        let mut events = vec![libc::epoll_event { events: 0, u64: 0 }; maximum_events.max(1)];

        let count = loop {
            // SAFETY: `events` is a valid buffer of `events.len()` entries.
            let count = unsafe {
                libc::epoll_wait(
                    self.epoll_fd.get(),
                    events.as_mut_ptr(),
                    events.len().min(i32::MAX as usize) as i32,
                    timeout,
                )
            };
            if count >= 0 {
                break count as usize;
            }
            if last_errno() == libc::EINTR {
                continue;
            }
            return Err(system_error("epoll_wait"));
        };

        let mut result = Vec::with_capacity(count);
        for event in &events[..count] {
            // Copies: the struct is packed on some targets.
            let data = event.u64 as usize;
            let flags = event.events;
            if data == TIMER_ID {
                drain_counter_fd(self.timer_fd.get());
                result.push(BackendEvent {
                    type_: BackendEventType::Timer,
                    source_id: 0,
                    events: EventMask::Empty.into(),
                });
            } else if data == WAKE_ID {
                drain_counter_fd(self.wake_fd.get());
                result.push(BackendEvent {
                    type_: BackendEventType::Wake,
                    source_id: 0,
                    events: EventMask::Empty.into(),
                });
            } else {
                result.push(BackendEvent {
                    type_: BackendEventType::Fd,
                    source_id: data,
                    events: event_mask(flags),
                });
            }
        }

        Ok(result)
    }
}
