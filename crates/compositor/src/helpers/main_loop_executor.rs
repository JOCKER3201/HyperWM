// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The constructor registers a callback that captures the executor itself, so it is built with `make_shared_cyclic`/`make_unique_cyclic` (`new(this, callback)`; `create` returns an `Sp`).
// `Sp` is `!Send`, so a worker thread gets a `MainLoopSignaller` (`signaller()`), which shares the write end with the executor (`Arc<Mutex<..>>`) and writes to it while the executor has not fired. `signal()` itself stays for the owning thread.
// The callback is a `Box<dyn FnOnce()>` (it runs once).

use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::sync::{Arc, Mutex};

use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_utils::os::file_descriptor::FileDescriptor;
use hyperwm_wayland_server::{EventSource, FdMask};

use crate::log;
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::rassert;

/// The write end of the executor's pipe, shared with its signallers.
type SharedWriteFd = Arc<Mutex<Option<OwnedFd>>>;

fn signal_fd(write_fd: &SharedWriteFd) {
    let guard = write_fd.lock().unwrap_or_else(|e| e.into_inner());
    let amogus = b"h";
    match guard.as_ref() {
        Some(fd) => {
            if let Err(e) = rustix::io::write(fd, amogus) {
                log!(
                    Err,
                    "signal: failed to write to fd {}: {}",
                    fd.as_raw_fd(),
                    std::io::Error::from(e)
                );
            }
        }
        None => log!(
            Err,
            "signal: failed to write to fd -1: {}",
            std::io::Error::from(rustix::io::Errno::BADF)
        ),
    }
}

/// The thread-safe half of a `MainLoopExecutor`: `signal()` from a worker
/// thread.
#[derive(Clone)]
pub struct MainLoopSignaller {
    write_fd: SharedWriteFd,
}

impl MainLoopSignaller {
    /// Signals the executor, from any thread.
    pub fn signal(&self) {
        signal_fd(&self.write_fd);
    }
}

/// Executes a function on the main thread once the
/// write end has some data written to it, then destroys its pipe. Needs to
/// be kept owned, otherwise it dies and kills the fds.
pub struct MainLoopExecutor {
    read_fd: Mut<FileDescriptor>,
    write_fd: SharedWriteFd,
    event: Mut<Option<EventSource>>,
    fn_: Mut<Option<Box<dyn FnOnce()>>>,
}

impl Object for MainLoopExecutor {
    fn destructor(&self) {
        // FIXME: potential race in case of a weird destroy on a worker thread
        if let Some(event) = self.event.take() {
            event.remove();
        }
        // The members' destruction closes the pipe; signallers see the closed
        // write end from now on.
        let old = self
            .write_fd
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        drop(old);
    }
}
hyperwm_utils::impl_castable!(MainLoopExecutor);

impl MainLoopExecutor {
    /// Creates a new instance.
    pub fn new(this: &Wp<MainLoopExecutor>, callback: impl FnOnce() + 'static) -> MainLoopExecutor {
        let pipe = rustix::pipe::pipe();
        rassert!(pipe.is_ok(), "MainLoopExecutor: failed to open a pipe");
        let (read, write) = pipe.expect("MainLoopExecutor: failed to open a pipe");

        let weak = this.clone();
        let event_loop = G_EVENT_LOOP_MANAGER
            .pin()
            .wayland
            .with(|w| w.event_loop.clone());
        let event = event_loop
            .add_fd(read.as_fd(), FdMask::READABLE, move |_fd, _mask| {
                if let Some(this) = weak.try_pin() {
                    this.on_fired();
                }
                0
            })
            .ok();

        MainLoopExecutor {
            read_fd: Mut::new(FileDescriptor::from(read)),
            write_fd: Arc::new(Mutex::new(Some(write))),
            event: Mut::new(event),
            fn_: Mut::new(Some(Box::new(callback))),
        }
    }

    /// Creates a new instance.
    pub fn create(callback: impl FnOnce() + 'static) -> Sp<MainLoopExecutor> {
        make_shared_cyclic(|this| MainLoopExecutor::new(this, callback))
    }

    /// A handle that calls `signal()` from a worker thread.
    pub fn signaller(&self) -> MainLoopSignaller {
        MainLoopSignaller {
            write_fd: self.write_fd.clone(),
        }
    }

    /// `signal`: call from your worker thread (through `signaller()`):
    /// signals to the main thread. Destroy afterwards.
    pub fn signal(&self) {
        signal_fd(&self.write_fd);
    }

    /// Do not call.
    pub fn on_fired(&self) {
        let Some(fn_) = self.fn_.take() else {
            return;
        };

        fn_();

        // we need to remove the event here because we're on the main thread
        if let Some(event) = self.event.take() {
            event.remove();
        }

        self.read_fd.with_mut(|fd| fd.reset());
        let old = self
            .write_fd
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        drop(old);
    }
}
