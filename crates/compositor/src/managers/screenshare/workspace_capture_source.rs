// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit capture; docs/PICTURE.md section
// "Screen sharing".
//
// The constructor's listeners capture `this`, so the source is built with `make_shared_cyclic` (`WorkspaceCaptureSource::create`); the weak self pointer is a plain field set at construction.
// The destroy listener resets every listener, the running one included; the signal's emission snapshot keeps the running call alive (docs/CONVENTIONS.md, section 3).

use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_utils::signal::{ListenerHandle, SignalT};

use crate::desktop::desktop_types::{MonitorSp, MonitorWp, WorkspaceSp, WorkspaceWp};

/// The listeners of the workspace capture source.
#[derive(Default)]
struct WorkspaceCaptureSourceListeners {
    destroy: ListenerHandle,
    monitor_changed: ListenerHandle,
    renamed: ListenerHandle,
    id_changed: ListenerHandle,
    mode_changed: ListenerHandle,
}

/// The workspace capture source.
pub struct WorkspaceCaptureSource {
    pub changed: SignalT<()>,

    self_: Wp<WorkspaceCaptureSource>,
    workspace: Mut<WorkspaceWp>,
    last_monitor: Mut<MonitorWp>,
    buffer_size: Mut<Vector2D>,
    name: Mut<String>,
    removed: Mut<bool>,
    mode: u32,

    listeners: Mut<WorkspaceCaptureSourceListeners>,
}

impl Object for WorkspaceCaptureSource {}
hyperwm_utils::impl_castable!(WorkspaceCaptureSource);

impl WorkspaceCaptureSource {
    pub fn create(workspace: WorkspaceSp, mode: u32) -> Sp<WorkspaceCaptureSource> {
        // the caller's reference outlives the construction (a by-value parameter would die after the constructor body, when the object can already receive the workspace's destroy event).
        let keep = workspace.clone();
        let source = make_shared_cyclic(|this| WorkspaceCaptureSource::new(this, workspace, mode));
        drop(keep);
        source
    }

    pub fn new(
        this: &Wp<WorkspaceCaptureSource>,
        workspace: WorkspaceSp,
        mode: u32,
    ) -> WorkspaceCaptureSource {
        let s = WorkspaceCaptureSource {
            changed: SignalT::new(),
            self_: this.clone(),
            workspace: Mut::new(workspace.downgrade()),
            last_monitor: Mut::new(Wp::null()),
            buffer_size: Mut::new(Vector2D::new(0.0, 0.0)),
            name: Mut::new(String::new()),
            removed: Mut::new(!workspace.valid()),
            mode,
            listeners: Mut::new(WorkspaceCaptureSourceListeners::default()),
        };

        if !workspace.valid() {
            return s;
        }

        s.name.set(workspace.addressable_name());
        s.update_monitor();

        let t = this.clone();
        let destroy = workspace.events.destroy.listen(move |_| {
            let Some(this) = t.try_pin() else { return };
            this.removed.set(true);
            this.workspace.set(Wp::null());
            let old = this
                .listeners
                .replace(WorkspaceCaptureSourceListeners::default());
            drop(old);
            this.changed.emit(());
        });
        let t = this.clone();
        let monitor_changed = workspace.events.monitor_changed.listen(move |_| {
            let Some(this) = t.try_pin() else { return };
            this.update_monitor();
            this.changed.emit(());
        });
        let update_name = |t: Wp<WorkspaceCaptureSource>| {
            move |_: &()| {
                let Some(this) = t.try_pin() else { return };
                let workspace = this.workspace.get().lock();
                if workspace.valid() {
                    this.name.set(workspace.addressable_name());
                }
                drop(workspace);
                this.changed.emit(());
            }
        };
        let renamed = workspace.events.renamed.listen(update_name(this.clone()));
        let id_changed = workspace
            .events
            .id_changed
            .listen(update_name(this.clone()));

        {
            let mut l = s.listeners.borrow_mut(); // leaf
            l.destroy = destroy;
            l.monitor_changed = monitor_changed;
            l.renamed = renamed;
            l.id_changed = id_changed;
        }

        s
    }

    pub fn workspace(&self) -> WorkspaceSp {
        if self.removed.get() {
            Sp::null()
        } else {
            self.workspace.get().lock()
        }
    }

    pub fn monitor(&self) -> MonitorSp {
        if self.removed.get() {
            return self.last_monitor.get().lock();
        }

        let workspace = self.workspace.get().lock();
        if workspace.valid() {
            workspace.monitor.get().lock()
        } else {
            Sp::null()
        }
    }

    pub fn buffer_size(&self) -> Vector2D {
        self.buffer_size.get()
    }

    pub fn name(&self) -> String {
        self.name.get()
    }

    pub fn removed(&self) -> bool {
        self.removed.get()
    }

    pub fn mode(&self) -> u32 {
        self.mode
    }

    fn update_monitor(&self) {
        let old = std::mem::take(&mut self.listeners.borrow_mut().mode_changed);
        drop(old);

        let monitor = self.monitor();
        if !monitor.valid() {
            return;
        }

        self.last_monitor.set(monitor.downgrade());
        let t = self.self_.clone();
        let mode_changed = monitor.events.mode_changed.listen(move |_| {
            let Some(this) = t.try_pin() else { return };
            this.update_size();
            this.changed.emit(());
        });
        self.listeners.borrow_mut().mode_changed = mode_changed;
        self.update_size();
    }

    fn update_size(&self) {
        let monitor = self.monitor();
        if !monitor.valid() || self.removed.get() {
            return;
        }

        let size = monitor.transformed_size.get();
        if size.x > 0.0 && size.y > 0.0 {
            self.buffer_size.set(size);
        }
    }
}
