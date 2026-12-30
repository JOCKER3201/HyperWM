// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The open dialogs are a thread-local list (`Wp` is `!Send`; the compositor runs on one thread).
// The event source is a `Mut<Option<EventSource>>`; the callback that receives the box captures a `Wp` of it and locks that, which keeps the box alive while it runs.
// A removed event source is cleared, so `is_running` reports false after the dialog hung up or failed to start.
// The pipe is created with `O_CLOEXEC` (`pipe2`), so concurrent forks cannot keep the write end open; the process helper dup2s the write end onto the dialog's stdout, which clears the flag there. Both ends are owned, so the early-return paths close them.
// A failed `run_async` also drops the self reference, so the box is not leaked.
// The collected stdout is bytes, decoded lossily when the promise resolves.
// Without an event loop manager `open` fails like a failed `wl_event_loop_add_fd`.
// `on_fd_write`/`on_write` take the mask as hyperwm-wayland-server's `FdMask`; `fcntl` and `read` go through rustix.

use std::cell::RefCell;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, RawFd};

use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared};
use hyperwm_utils::os::file_descriptor::FileDescriptor;
use hyperwm_utils::os::process::Process;
use hyperwm_utils::upcast;
use hyperwm_wayland_server::{EventSource, FdMask};
use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
use rustix::pipe::{PipeFlags, pipe_with};
use rustix::process::{Pid, Signal, kill_process};

use crate::desktop::rule::engine::rule_engine;
use crate::desktop::rule::rule::IRule;
use crate::desktop::rule::window_rule::window_rule::{EXEC_RULE_ENV_NAME, WindowRule};
use crate::helpers::defer::promise::{Promise, PromiseResolver};
use crate::helpers::fs::fs_utils;
use crate::log;
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;

thread_local! {
    static ASYNC_DIALOG_BOXES: RefCell<Vec<(i32, Wp<AsyncDialogBox>)>> = const { RefCell::new(Vec::new()) };
}

/// A dialog shown by the dialog helper program; its result arrives asynchronously through a promise.
pub struct AsyncDialogBox {
    /// focus priority, only permission popups
    pub priority: Mut<bool>,

    dialog_pid: Mut<i32>,
    read_event_source: Mut<Option<EventSource>>,
    pipe_read_fd: Mut<FileDescriptor>,
    stdout: Mut<Vec<u8>>,
    exec_rule_token: Mut<String>,

    title: String,
    description: String,
    buttons: Vec<String>,

    promise_resolver: Mut<Sp<PromiseResolver<String>>>,

    // WARNING: cyclic reference. This will be removed once the event source is removed to avoid dangling pointers
    self_reference: Mut<Sp<AsyncDialogBox>>,
    self_weak_reference: Mut<Wp<AsyncDialogBox>>,
}

impl Object for AsyncDialogBox {}
hyperwm_utils::impl_castable!(AsyncDialogBox);

/// Handles the fd write event.
fn on_fd_write(box_: &Wp<AsyncDialogBox>, fd: RawFd, mask: FdMask) -> i32 {
    // lock the box to prevent a UAF
    let lock = box_.lock();
    if let Some(dialog) = lock.try_deref() {
        dialog.on_write(fd, mask);
    }

    0
}

impl AsyncDialogBox {
    /// Creates a new instance.
    fn new(title: &str, description: &str, buttons: Vec<String>) -> AsyncDialogBox {
        AsyncDialogBox {
            priority: Mut::new(false),
            dialog_pid: Mut::new(0),
            read_event_source: Mut::new(None),
            pipe_read_fd: Mut::new(FileDescriptor::default()),
            stdout: Mut::new(Vec::new()),
            exec_rule_token: Mut::new(String::new()),
            title: title.to_string(),
            description: description.to_string(),
            buttons,
            promise_resolver: Mut::new(Sp::null()),
            self_reference: Mut::new(Sp::null()),
            self_weak_reference: Mut::new(Wp::default()),
        }
    }

    /// Creates a new instance.
    pub fn create(title: &str, description: &str, buttons: Vec<String>) -> Sp<AsyncDialogBox> {
        if !fs_utils::executable_exists_in_path("hyperwm-dialog") {
            log!(Err, "AsyncDialogBox: cannot create, no hyperwm-dialog");
            return Sp::null();
        }

        let dialog = make_shared(AsyncDialogBox::new(title, description, buttons));

        dialog.self_weak_reference.set(dialog.downgrade());

        dialog
    }

    /// Returns whether it is async dialog box.
    pub fn is_async_dialog_box(pid: i32) -> bool {
        ASYNC_DIALOG_BOXES.with(|boxes| boxes.borrow().iter().any(|e| e.0 == pid))
    }

    /// Returns whether it is priority dialog box.
    pub fn is_priority_dialog_box(pid: i32) -> bool {
        let entry = ASYNC_DIALOG_BOXES.with(|boxes| {
            boxes
                .borrow()
                .iter()
                .find(|(p, _)| *p == pid)
                .map(|(_, db)| db.clone())
        });

        match entry {
            Some(db) => db.try_pin().is_some_and(|db| db.priority.get()),
            None => false,
        }
    }

    /// Handles the write event.
    pub fn on_write(&self, fd: RawFd, mask: FdMask) {
        if mask.contains(FdMask::READABLE) {
            let mut buf = [0u8; 1024];

            // SAFETY: `fd` is this box's pipe read end, which the event source
            // watches; it stays open for the whole call.
            let borrowed = unsafe { BorrowedFd::borrow_raw(fd) };

            // make the FD nonblock for a moment
            // TODO: can we avoid this without risking a blocking read()?
            let Ok(fd_flags) = fcntl_getfl(borrowed)
                .and_then(|flags| fcntl_setfl(borrowed, flags | OFlags::NONBLOCK).map(|()| flags))
            else {
                log!(Err, "AsyncDialogBox::on_write: fcntl 1 failed!");
                return;
            };

            let read_fd = self.pipe_read_fd.with(|f| f.get());
            if read_fd >= 0 {
                // SAFETY: the pipe read end is owned by this box and stays
                // open for the whole loop.
                let pipe = unsafe { BorrowedFd::borrow_raw(read_fd) };
                while let Ok(ret) = rustix::io::read(pipe, &mut buf[..1023]) {
                    if ret == 0 {
                        break;
                    }
                    self.stdout
                        .with_mut(|out| out.extend_from_slice(&buf[..ret]));
                }
            }

            // restore the flags (otherwise libwayland won't give us a hangup)
            if fcntl_setfl(borrowed, fd_flags).is_err() {
                log!(Err, "AsyncDialogBox::on_write: fcntl 2 failed!");
                return;
            }
        }

        if !(mask & (FdMask::HANGUP | FdMask::ERROR)).is_empty() {
            log!(Debug, "AsyncDialogBox: dialog {{:x}} hung up, closed.");

            let answer = String::from_utf8_lossy(&self.stdout.borrow()).into_owned();
            let resolver = self.promise_resolver.get();
            if resolver.valid() {
                resolver.resolve(answer);
            }

            let pid = self.dialog_pid.get();
            ASYNC_DIALOG_BOXES.with(|boxes| boxes.borrow_mut().retain(|e| e.0 != pid));

            if let Some(source) = self.read_event_source.take() {
                source.remove();
            }
            let self_reference = self.self_reference.replace(Sp::null());
            drop(self_reference);
        }
    }

    /// `open`.
    pub fn open(&self) -> Sp<Promise<String>> {
        let buttons_string = self.buttons.join(";");

        let mut proc = Process::new(
            "hyperwm-dialog",
            [
                "--title",
                self.title.as_str(),
                "--text",
                self.description.as_str(),
                "--buttons",
                buttons_string.as_str(),
            ],
        );

        let Ok((pipe_read, pipe_write)) = pipe_with(PipeFlags::CLOEXEC) else {
            log!(Err, "AsyncDialogBox::open: failed to pipe()");
            return Sp::null();
        };

        proc.set_stdout_fd(pipe_write.as_raw_fd());

        let weak = self.self_weak_reference.get();
        let source = if G_EVENT_LOOP_MANAGER.valid() {
            G_EVENT_LOOP_MANAGER
                .pin()
                .event_loop()
                .add_fd(pipe_read.as_fd(), FdMask::READABLE, move |fd, mask| {
                    on_fd_write(&weak, fd, mask)
                })
                .ok()
        } else {
            None
        };

        self.pipe_read_fd.set(FileDescriptor::from(pipe_read));

        let Some(source) = source else {
            log!(Err, "AsyncDialogBox::open: failed to add read fd to loop");
            return Sp::null();
        };
        self.read_event_source.set(Some(source));

        self.self_reference
            .set(self.self_weak_reference.get().lock());

        let exec_rule_token = self.exec_rule_token.get();
        if !exec_rule_token.is_empty() {
            proc.add_env(EXEC_RULE_ENV_NAME, &exec_rule_token);
        }

        if !proc.run_async() {
            log!(Err, "AsyncDialogBox::open: failed to run async");
            if let Some(source) = self.read_event_source.take() {
                source.remove();
            }
            let self_reference = self.self_reference.replace(Sp::null());
            drop(self_reference);
            return Sp::null();
        }

        self.dialog_pid.set(proc.pid());
        let entry = (proc.pid(), self.self_weak_reference.get());
        ASYNC_DIALOG_BOXES.with(|boxes| boxes.borrow_mut().push(entry));

        // close the write fd, only the dialog owns it now
        drop(pipe_write);

        Promise::make(|r| self.promise_resolver.set(r))
    }

    /// `kill`.
    pub fn kill(&self) {
        let pid = self.dialog_pid.get();
        if pid <= 0 {
            return;
        }

        if let Some(pid) = Pid::from_raw(pid) {
            let _ = kill_process(pid, Signal::KILL);
        }
    }

    /// Returns whether it is running.
    pub fn is_running(&self) -> bool {
        self.read_event_source.borrow().is_some()
    }

    /// Returns the pid.
    pub fn get_pid(&self) -> i32 {
        self.dialog_pid.get()
    }

    /// Locks the self.
    pub fn lock_self(&self) -> Sp<AsyncDialogBox> {
        self.self_weak_reference.get().lock()
    }

    /// Sets the exec rule of the dialog's window. The token is the fresh
    /// rule's exec token, which is empty (the rule is never marked as an exec
    /// rule here), so `open` passes no exec-rule variable.
    pub fn set_exec_rule(&self, s: String) {
        let rule = match WindowRule::build_from_exec_string(s) {
            Ok(rule) => rule,
            Err(e) => {
                log!(Err, "AsyncDialogBox: failed to parse exec rule: {}", e);
                return;
            }
        };

        self.exec_rule_token.set(rule.exec_token());
        rule_engine().register_rule(upcast!(rule, dyn IRule));
    }
}
