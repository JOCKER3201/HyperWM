// HyperWM (mock-drm): a libseat backend
// for tests (hyperwm-seat's `SeatImpl`), behaving as the libseat API
// documents: devices open only while the seat is active, enable and disable
// events arrive through the pollable seat fd and `dispatch`, and a disable is
// acknowledged with `disable_seat`.

//! A fake libseat backend for session tests: opens registered paths with
//! test callbacks (mock DRM nodes, simulated evdev devices) and simulates
//! seat enable and disable (VT switches).

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::io;
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::Arc;

use hyperwm_seat::{Errno, Libseat, SeatImpl, SeatListener};
use rustix::net::{AddressFamily, SocketFlags, SocketType, socketpair};

use crate::device::MockDrm;

type Opener = Rc<dyn Fn() -> io::Result<OwnedFd>>;

/// A fake seat; implements `hyperwm_seat::SeatImpl`.
pub struct FakeSeat {
    name: String,
    this: Weak<FakeSeat>,
    openers: RefCell<Vec<(PathBuf, Opener)>>,
    /// Mock GPUs whose master follows the seat (revoked on a disable
    /// acknowledgement, restored before an enable).
    gpus: RefCell<Vec<Arc<MockDrm>>>,
    open: RefCell<BTreeMap<i32, PathBuf>>,
    next_id: Cell<i32>,
    active: Cell<bool>,
    closed: Cell<bool>,
    listener: RefCell<Option<SeatListener>>,
    queue: RefCell<VecDeque<bool>>,
    switches: RefCell<Vec<i32>>,
    /// (the end `get_fd` returns, the end events are signalled on).
    sockets: (OwnedFd, OwnedFd),
}

impl std::fmt::Debug for FakeSeat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FakeSeat")
            .field("name", &self.name)
            .field("active", &self.active.get())
            .finish()
    }
}

impl FakeSeat {
    /// A seat named `seat_name` (`seat0`) that is active.
    pub fn new(seat_name: &str) -> Rc<FakeSeat> {
        let sockets = socketpair(
            AddressFamily::UNIX,
            SocketType::STREAM,
            SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
            None,
        )
        .expect("create the fake seat's socket pair");
        Rc::new_cyclic(|this| FakeSeat {
            name: seat_name.to_string(),
            this: this.clone(),
            openers: RefCell::new(Vec::new()),
            gpus: RefCell::new(Vec::new()),
            open: RefCell::new(BTreeMap::new()),
            next_id: Cell::new(1),
            active: Cell::new(true),
            closed: Cell::new(false),
            listener: RefCell::new(None),
            queue: RefCell::new(VecDeque::new()),
            switches: RefCell::new(Vec::new()),
            sockets,
        })
    }

    /// Makes `path` openable; `open` returns a fresh fd for each open.
    pub fn add_device(
        &self,
        path: impl Into<PathBuf>,
        open: impl Fn() -> io::Result<OwnedFd> + 'static,
    ) {
        let path = path.into();
        let mut openers = self.openers.borrow_mut();
        openers.retain(|(p, _)| *p != path);
        openers.push((path, Rc::new(open)));
    }

    /// Makes `path` open the primary node of `gpu`, and lets the seat drop
    /// and restore the GPU's DRM master on disable and enable, as seatd and
    /// logind do.
    pub fn add_mock_drm(&self, path: impl Into<PathBuf>, gpu: &Arc<MockDrm>) {
        let opener = gpu.clone();
        self.add_device(path, move || opener.open_primary());
        let mut gpus = self.gpus.borrow_mut();
        if !gpus.iter().any(|g| Arc::ptr_eq(g, gpu)) {
            gpus.push(gpu.clone());
        }
    }

    /// The `open_seat` replacement for the backend's session environment:
    /// stores `listener` and returns a `Libseat` on this seat. An active seat
    /// queues its first enable event, delivered by the first `dispatch`.
    pub fn open(self: &Rc<Self>, listener: SeatListener) -> hyperwm_seat::Result<Libseat> {
        if self.closed.get() {
            return Err(Errno::INVAL);
        }
        *self.listener.borrow_mut() = Some(listener);
        if self.active.get() {
            self.queue_active(true);
        }
        let seat: Rc<dyn SeatImpl> = self.clone();
        Ok(Libseat::from_impl(seat))
    }

    /// Queues a disable (`active = false`) or enable event; the seat's fd
    /// becomes readable and `dispatch` delivers it to the listener.
    pub fn queue_active(&self, active: bool) {
        self.queue.borrow_mut().push_back(active);
        let _ = crate::user::send_packet(&self.sockets.1, &[1u8]);
    }

    /// The paths opened so far and not yet closed.
    pub fn open_devices(&self) -> Vec<PathBuf> {
        self.open.borrow().values().cloned().collect()
    }

    /// Whether the seat is active.
    pub fn is_active(&self) -> bool {
        self.active.get()
    }

    /// The sessions `switch_session` was asked for, in order.
    pub fn switch_requests(&self) -> Vec<i32> {
        self.switches.borrow().clone()
    }

    fn libseat(&self) -> Libseat {
        let seat: Rc<dyn SeatImpl> = self
            .this
            .upgrade()
            .expect("the fake seat is alive while dispatching");
        Libseat::from_impl(seat)
    }

    fn opener(&self, path: &Path) -> Option<Opener> {
        self.openers
            .borrow()
            .iter()
            .find(|(p, _)| p == path)
            .map(|(_, o)| o.clone())
    }
}

impl SeatImpl for FakeSeat {
    fn disable_seat(&self) -> hyperwm_seat::Result<()> {
        // The acknowledgement: the seat manager now revokes the devices.
        for gpu in self.gpus.borrow().iter() {
            gpu.set_master_revoked(true);
        }
        Ok(())
    }

    fn close_seat(&self) -> hyperwm_seat::Result<()> {
        self.closed.set(true);
        self.listener.borrow_mut().take();
        Ok(())
    }

    fn seat_name(&self) -> &str {
        &self.name
    }

    fn open_device(&self, path: &Path) -> hyperwm_seat::Result<(i32, OwnedFd)> {
        if self.closed.get() {
            return Err(Errno::INVAL);
        }
        if !self.active.get() {
            return Err(Errno::PERM);
        }
        let opener = self.opener(path).ok_or(Errno::NOENT)?;
        let fd = opener().map_err(|e| Errno::from_io_error(&e).unwrap_or(Errno::IO))?;
        let id = self.next_id.get();
        self.next_id.set(id + 1);
        self.open.borrow_mut().insert(id, path.to_path_buf());
        Ok((id, fd))
    }

    fn close_device(&self, device_id: i32) -> hyperwm_seat::Result<()> {
        match self.open.borrow_mut().remove(&device_id) {
            Some(_) => Ok(()),
            None => Err(Errno::NOENT),
        }
    }

    fn switch_session(&self, session: i32) -> hyperwm_seat::Result<()> {
        if session <= 0 {
            return Err(Errno::INVAL);
        }
        self.switches.borrow_mut().push(session);
        Ok(())
    }

    fn get_fd(&self) -> hyperwm_seat::Result<RawFd> {
        Ok(self.sockets.0.as_raw_fd())
    }

    fn dispatch(&self, _timeout: i32) -> hyperwm_seat::Result<usize> {
        let mut count = 0;
        loop {
            let Some(active) = self.queue.borrow_mut().pop_front() else {
                break;
            };
            let mut byte = [0u8; 1];
            let _ = rustix::io::read(&self.sockets.0, &mut byte);
            count += 1;
            let listener = self.listener.borrow().clone();
            if active {
                for gpu in self.gpus.borrow().iter() {
                    gpu.set_master_revoked(false);
                }
                self.active.set(true);
                if let Some(listener) = listener {
                    (listener.enable_seat)(&self.libseat());
                }
            } else {
                self.active.set(false);
                if let Some(listener) = listener {
                    (listener.disable_seat)(&self.libseat());
                }
            }
        }
        Ok(count)
    }
}
