// Ported from libei 1.6.0 (MIT):
//   src/util-sources.c
//   src/util-sources.h
// See LICENSES/libei-MIT.txt.
//
// PORT: sources are shared with `Rc` and closures capture their own state; there is no `void *user_data`.
// PORT: the refcounted "removed" list is gone: a removed source leaves the map and its fd is closed at once.

use rustix::event::epoll;
use rustix::io::Errno;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd, RawFd};
use std::rc::{Rc, Weak};

type DispatchFn = Rc<dyn Fn()>;

struct SourceInner {
    id: u64,
    fd: RefCell<Option<OwnedFd>>,
    dispatch: DispatchFn,
    sink: Weak<SinkInner>,
    write_enabled: Cell<bool>,
}

struct SinkInner {
    epoll: OwnedFd,
    sources: RefCell<HashMap<u64, Rc<SourceInner>>>,
    next_id: Cell<u64>,
}

/// An epoll-based set of event sources (`struct sink`).
pub struct Sink(Rc<SinkInner>);

/// A file descriptor in a [`Sink`] together with its dispatch function (`struct source`).
#[derive(Clone)]
pub struct Source(Rc<SourceInner>);

impl Sink {
    /// `sink_new()`
    pub fn new() -> Result<Sink, Errno> {
        let epoll = epoll::create(epoll::CreateFlags::CLOEXEC)?;
        Ok(Sink(Rc::new(SinkInner {
            epoll,
            sources: RefCell::new(HashMap::new()),
            next_id: Cell::new(1),
        })))
    }

    /// `sink_get_fd()`: an fd that becomes readable when `dispatch` has work to do.
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.0.epoll.as_fd()
    }

    /// `sink_dispatch()`: calls the dispatch function of every source with pending events.
    pub fn dispatch(&self) -> Result<(), Errno> {
        let mut buf = [MaybeUninit::<epoll::Event>::uninit(); 32];
        let zero = rustix::time::Timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        let (events, _) = epoll::wait(&self.0.epoll, &mut buf, Some(&zero))?;
        let ids: Vec<u64> = events.iter().map(|e| e.data.u64()).collect();
        for id in ids {
            let source = self.0.sources.borrow().get(&id).cloned();
            // A source removed by an earlier dispatch in this round has no fd anymore.
            let Some(source) = source else { continue };
            let alive = source.fd.borrow().is_some();
            if alive {
                (source.dispatch)();
            }
        }
        Ok(())
    }

    /// `source_new()` + `sink_add_source()`; the sink takes ownership of the fd.
    pub fn add_source(&self, fd: OwnedFd, dispatch: impl Fn() + 'static) -> Result<Source, Errno> {
        let id = self.0.next_id.get();
        self.0.next_id.set(id + 1);
        epoll::add(
            &self.0.epoll,
            &fd,
            epoll::EventData::new_u64(id),
            epoll::EventFlags::IN,
        )?;
        let source = Rc::new(SourceInner {
            id,
            fd: RefCell::new(Some(fd)),
            dispatch: Rc::new(dispatch),
            sink: Rc::downgrade(&self.0),
            write_enabled: Cell::new(false),
        });
        self.0.sources.borrow_mut().insert(id, source.clone());
        Ok(Source(source))
    }

    /// The sink's destructor: removes every source, closing their fds.
    fn remove_all(&self) {
        let sources: Vec<Rc<SourceInner>> = self.0.sources.borrow().values().cloned().collect();
        for s in sources {
            Source(s).remove();
        }
    }
}

impl Drop for Sink {
    fn drop(&mut self) {
        self.remove_all();
    }
}

impl Source {
    /// `source_get_fd()`: the raw fd, or `None` once the source was removed.
    pub fn raw_fd(&self) -> Option<RawFd> {
        self.0.fd.borrow().as_ref().map(|f| f.as_raw_fd())
    }

    /// Runs `f` with the source's fd; `None` once the source was removed.
    pub fn with_fd<R>(&self, f: impl FnOnce(BorrowedFd<'_>) -> R) -> Option<R> {
        self.0.fd.borrow().as_ref().map(|fd| f(fd.as_fd()))
    }

    /// `source_enable_write()`
    pub fn enable_write(&self, enable: bool) {
        if self.0.write_enabled.get() == enable {
            return;
        }
        let Some(sink) = self.0.sink.upgrade() else {
            return;
        };
        let fd = self.0.fd.borrow();
        let Some(fd) = fd.as_ref() else { return };
        let mut flags = epoll::EventFlags::IN;
        if enable {
            flags |= epoll::EventFlags::OUT;
        }
        if epoll::modify(&sink.epoll, fd, epoll::EventData::new_u64(self.0.id), flags).is_ok() {
            self.0.write_enabled.set(enable);
        }
    }

    /// `source_remove()`: removes the source from its sink and closes the fd.
    pub fn remove(&self) {
        let Some(fd) = self.0.fd.borrow_mut().take() else {
            return;
        };
        if let Some(sink) = self.0.sink.upgrade() {
            let _ = epoll::delete(&sink.epoll, &fd);
            sink.sources.borrow_mut().remove(&self.0.id);
        }
        drop(fd);
    }
}
