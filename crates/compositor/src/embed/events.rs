// HyperWM (unit embed): forwarding the event bus to
// the shell.
//
// Contract (architect of the fleet Skeleton): the entry points; owner: embed.
//
// Events come from `crate::event::event_bus::bus()`, and the state changes of the embedding
// interface from the managers that own them (the seat's selections, the
// session lock manager, tablet mode and rotation, the shell's idle state and
// text inputs: fleet Desktop). The info types come from
// `crate::embed::model`.
// The host never calls into the shell while a call into it runs: events
// raised meanwhile wait in `EmbedManager::queue` and are delivered in order
// after the call returns.

use hyperwm_embed::clipboard::SelectionKind;
use hyperwm_embed::events::CustomArg;
use hyperwm_embed::{Event, LayerId, OutputId, WindowId};
use hyperwm_utils::memory::Sp;
use hyperwm_utils::signal::ListenerHandle;

use crate::desktop::desktop_types::{
    LayerSurfaceSp, MonitorSp, WindowSp, WorkspaceSp, WorkspaceWp,
};
use crate::embed::isolation::call_shell;
use crate::embed::model::{
    INVALID_ID, layer_info, output_id, output_info, release_workspace_id, window_info,
    workspace_id, workspace_info, workspace_ref_id,
};
use crate::embed::registration::{G_EMBED_MANAGER, report_lock};
use crate::embed::{idle, snapshot, text_input};
use crate::event::event_bus::{CustomEvent, ValidVariant, bus};
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::managers::rotation_manager::G_ROTATION_MANAGER;
use crate::managers::seat_manager::G_SEAT_MANAGER;
use crate::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;
use crate::managers::tablet_mode_manager::G_TABLET_MODE_MANAGER;
use crate::protocols::idle_inhibit::PROTO_IDLE_INHIBIT;
use crate::state::monitor_state_tracker::IMonitorStateTracker as _;

/// Installs the listeners on the event bus.
pub fn install_event_forwarding() {
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return;
    };
    let bus = bus();
    let ev = &bus.events;

    let mut listeners = vec![
        ev.config
            .reloaded
            .listen(|_| forward(Event::ConfigReloaded)),
    ];
    listeners.push(
        ev.keybinds
            .submap
            .listen(|submap: &String| forward(Event::Submap(submap.clone()))),
    );
    listeners.push(ev.exit.listen(|_| forward(Event::Exit)));
    // HyperWM's `keybinds.triggered` (docs/DESKTOP.md section 4.7): a press
    // fired a bind.
    listeners.push(
        ev.keybinds
            .triggered
            .listen(|meta: &crate::keybinds::bind::BindMetadata| {
                forward_bind_triggered(&meta.display_key, &meta.handler, &meta.argument)
            }),
    );
    listeners.push(
        ev.screenshare
            .state
            .listen(|(active, kind, owner): &(bool, u8, String)| {
                forward(Event::Screencast {
                    active: *active,
                    kind: *kind,
                    owner: owner.clone(),
                })
            }),
    );

    // Events that carry only the identity of their object.
    listeners.push(ev.window.close.listen(|w| {
        // HyperWM: the shell does not know a kiosk window (docs/KIOSK.md section 3)
        if !crate::kiosk::kiosk_manager::is_kiosk_window(w) {
            forward(Event::WindowClosed(WindowId(w.addr() as u64)))
        }
    }));
    listeners.push(ev.window.active.listen(|(w, _reason)| {
        let window = w.valid().then(|| WindowId(w.addr() as u64));
        forward(Event::WindowFocused(window));
        // A `focus` idle inhibit rule follows the focus.
        idle::recheck();
    }));
    listeners.push(ev.window.bell.listen(|(w, _info)| {
        let window = w.valid().then(|| WindowId(w.addr() as u64));
        forward(Event::Bell(window))
    }));
    listeners.push(ev.monitor.removed.listen(|m| {
        // HyperWM: nor a kiosk output
        if crate::kiosk::kiosk_manager::is_kiosk_output(m) {
            return;
        }
        let id = m.try_deref().map_or(INVALID_ID, |m| m.id.get());
        monitor_gone(OutputId(id));
        forward(Event::OutputRemoved(OutputId(id)))
    }));
    listeners.push(ev.monitor.focused.listen(|m| {
        let id = m.try_deref().map_or(INVALID_ID, |m| m.id.get());
        forward(Event::OutputFocused(OutputId(id)))
    }));
    listeners.push(ev.workspace.removed.listen(|w: &WorkspaceWp| {
        let id = workspace_ref_id(w);
        release_workspace_id(w);
        forward(Event::WorkspaceRemoved(id))
    }));
    listeners.push(ev.layer.closed.listen(|l| {
        if !crate::embed::model::layer_on_kiosk_output(l) {
            forward(Event::LayerClosed(LayerId(l.addr() as u64)))
        }
    }));

    install_desktop_forwarding(&mut listeners);

    // Fleet Picture and tools (unit embed-render) sends the drawing's events
    // itself: `Presented` (the frame clock) and `ImageReleased` (the shell's
    // images) from `crate::embed::render`, `WindowTextureUpdated` from
    // `crate::embed::textures`, `Notification` from
    // `crate::embed::render::forward_new_notifications` (the notification
    // overlay's new notifications, caught with every frame). The
    // notifications shown when the shell registers reach it with its first
    // frame.

    // Custom events: those on the bus now, and those added later.
    let existing: Vec<Sp<CustomEvent>> = ev.plugin.borrow().values().cloned().collect();
    let monitors = crate::state::monitor_state::monitor_state().monitors();
    listeners.push(
        ev.plugin_event_added
            .listen(|custom: &Sp<CustomEvent>| listen_custom(custom)),
    );
    listeners.push(ev.plugin_event_removed.listen(|name: &String| {
        if let Some(mgr) = G_EMBED_MANAGER.try_pin() {
            let removed = mgr.custom_listeners.borrow_mut().remove(name);
            drop(removed);
        }
    }));
    drop(bus);

    let old = mgr.listeners.replace(listeners);
    drop(mgr);
    drop(old);

    for custom in existing {
        listen_custom(&custom);
    }
    // Monitors that exist already get their listeners too.
    for monitor in monitors {
        listen_monitor(&monitor);
    }
}

/// Removes the listeners.
pub fn remove_event_forwarding() {
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return;
    };
    let listeners = mgr.listeners.take();
    let custom = mgr.custom_listeners.take();
    let monitors = mgr.monitor_listeners.take();
    drop(mgr);
    drop(listeners);
    drop(custom);
    drop(monitors);
}

/// Hands an event to the shell now, or queues it while a shell call runs.
///
/// Without a registered shell the event is dropped: the snapshot of the
/// next registration covers the state it reports.
pub fn forward(event: Event) {
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return;
    };
    if mgr.in_call.get() || mgr.flushing.get() {
        mgr.queue.borrow_mut().push_back(event);
        return;
    }
    if !mgr.active() {
        return;
    }
    mgr.queue.borrow_mut().push_back(event);
    drop(mgr);
    flush_queue();
}

/// Delivers the queued events (after a shell call returns).
pub fn flush_queue() {
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return;
    };
    if mgr.flushing.get() || mgr.in_call.get() {
        // The running delivery (or the call's end) picks the queue up.
        return;
    }
    mgr.flushing.set(true);
    drop(mgr);

    loop {
        let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
            return;
        };
        if mgr.shell.is_none() {
            mgr.queue.borrow_mut().clear();
            mgr.flushing.set(false);
            return;
        }
        let next = mgr.queue.borrow_mut().pop_front();
        let Some(event) = next else {
            mgr.flushing.set(false);
            return;
        };
        drop(mgr);

        call_shell(|shell| shell.event(&event));
    }
}

/// The `custom` event of the event socket (the `event` dispatcher)
/// as [`Event::Custom`]: named `custom`, with the
/// dispatcher's argument as its one string, as a socket client reads
/// `custom>>DATA`.
pub fn forward_socket_custom(data: &str) {
    forward(Event::Custom {
        name: "custom".to_string(),
        args: vec![CustomArg::String(data.to_string())],
    });
}

/// Forwards a custom event of the bus as [`Event::Custom`].
fn listen_custom(custom: &Sp<CustomEvent>) {
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return;
    };
    let name = custom.name.clone();
    let event_name = name.clone();
    let listener = custom.event.listen(move |args: &Vec<ValidVariant>| {
        forward(Event::Custom {
            name: event_name.clone(),
            args: args.iter().map(custom_arg).collect(),
        })
    });
    let old = mgr.custom_listeners.borrow_mut().insert(name, listener);
    drop(mgr);
    drop(old);
}

/// A custom event argument as the shell receives it: objects by the
/// identifiers of the embedding interface.
fn custom_arg(arg: &ValidVariant) -> CustomArg {
    match arg {
        ValidVariant::Bool(v) => CustomArg::Bool(*v),
        ValidVariant::Int(v) => CustomArg::Int(*v),
        ValidVariant::Double(v) => CustomArg::Double(*v),
        ValidVariant::String(v) => CustomArg::String(v.clone()),
        ValidVariant::Window(w) => CustomArg::Window(WindowId(w.addr() as u64)),
        ValidVariant::Workspace(w) => CustomArg::Workspace(workspace_ref_id(w)),
        ValidVariant::LayerSurface(l) => CustomArg::Layer(LayerId(l.addr() as u64)),
        ValidVariant::Monitor(m) => {
            CustomArg::Output(OutputId(m.try_pin().map_or(INVALID_ID, |m| m.id.get())))
        }
    }
}

/// The window model's, the monitor model's, the workspace model's and the
/// layer model's events, and the state changes of the managers the
/// embedding reports.
fn install_desktop_forwarding(listeners: &mut Vec<ListenerHandle>) {
    let bus = bus();
    let ev = &bus.events;

    // Windows.
    listeners.push(ev.window.open.listen(|w: &WindowSp| {
        if crate::kiosk::kiosk_manager::is_kiosk_window(w) {
            return;
        }
        forward(Event::WindowOpened(window_info(w)));
        idle::recheck();
    }));
    listeners.push(ev.window.close.listen(|w: &WindowSp| {
        crate::embed::model::set_minimized(w, false);
        idle::recheck();
    }));
    listeners.push(ev.window.title.listen(window_changed));
    listeners.push(ev.window.class_.listen(window_changed));
    listeners.push(ev.window.urgent.listen(window_changed));
    listeners.push(ev.window.pin.listen(window_changed));
    listeners.push(ev.window.fullscreen.listen(|w: &WindowSp| {
        window_changed(w);
        // A `fullscreen` idle inhibit rule follows the fullscreen state.
        idle::recheck();
    }));
    listeners.push(ev.window.floating.listen(window_changed));
    listeners.push(ev.window.update_rules.listen(|w: &WindowSp| {
        window_changed(w);
        idle::recheck();
    }));
    listeners.push(
        ev.window
            .minimize
            .listen(|(w, minimized): &(WindowSp, bool)| {
                crate::embed::model::set_minimized(w, *minimized);
                window_changed(w);
            }),
    );
    listeners.push(ev.window.update_state.listen(|(w, _)| window_changed(w)));
    listeners.push(
        ev.window
            .move_to_workspace
            .listen(|(w, _)| window_changed(w)),
    );

    // Outputs.
    listeners.push(ev.monitor.added.listen(|m: &MonitorSp| {
        // HyperWM: the shell is not told of a kiosk output (docs/KIOSK.md section 3)
        if crate::kiosk::kiosk_manager::is_kiosk_output(m) {
            return;
        }
        listen_monitor(m);
        let info = output_info(m);
        if let Some(mgr) = G_EMBED_MANAGER.try_pin() {
            let old = mgr
                .reported_outputs
                .borrow_mut()
                .insert(info.id.0, info.clone());
            drop(mgr);
            drop(old);
        }
        forward(Event::OutputAdded(info));
    }));
    listeners.push(ev.monitor.layout_changed.listen(|_| {
        // Positions, scales and the reserved areas of the layout.
        for m in crate::state::monitor_state::monitor_state().monitors() {
            output_changed(&m);
        }
    }));

    // Workspaces.
    listeners.push(ev.workspace.created_late.listen(|w: &WorkspaceWp| {
        let ws = w.lock();
        if ws.valid() {
            forward(Event::WorkspaceCreated(workspace_info(&ws)));
        }
    }));
    listeners.push(ev.workspace.renamed.listen(|w: &WorkspaceWp| {
        let ws = w.lock();
        if ws.valid() {
            forward(Event::WorkspaceChanged(workspace_info(&ws)));
        }
    }));
    listeners.push(
        ev.workspace
            .move_to_monitor
            .listen(|(w, _): &(WorkspaceSp, MonitorSp)| {
                // The shell's output overrides follow the output (contract 1.6).
                crate::embed::settings::workspace_moved(w);
                if w.valid() {
                    forward(Event::WorkspaceChanged(workspace_info(w)));
                }
            }),
    );
    listeners.push(ev.workspace.active.listen(|w: &WorkspaceSp| {
        let Some(ws) = w.try_deref() else {
            return;
        };
        let monitor = ws.monitor.get().lock();
        forward(Event::WorkspaceActivated {
            output: output_id(&monitor),
            workspace: workspace_id(w),
        });
        output_changed(&monitor);
        // A `fullscreen` idle inhibit rule needs the workspace visible.
        idle::recheck();
    }));
    listeners.push(
        ev.workspace
            .special_active
            .listen(|(w, m): &(WorkspaceSp, MonitorSp)| {
                // A special workspace opened on another output (contract 1.6).
                if w.valid() {
                    crate::embed::settings::workspace_moved(w);
                }
                forward(Event::SpecialWorkspaceActivated {
                    output: output_id(m),
                    workspace: w.valid().then(|| workspace_id(w)),
                });
                output_changed(m);
            }),
    );

    // Layer surfaces.
    listeners.push(ev.layer.opened.listen(|l: &LayerSurfaceSp| {
        if !crate::embed::model::layer_on_kiosk_output(l) {
            forward(Event::LayerOpened(layer_info(l)))
        }
    }));
    listeners.push(ev.layer.update_rules.listen(|l: &LayerSurfaceSp| {
        if !crate::embed::model::layer_on_kiosk_output(l) {
            forward(Event::LayerChanged(layer_info(l)))
        }
    }));

    // The keyboard's layout (`keyboard.layout`, emitted when the active
    // layout or the keymap changes).
    listeners.push(ev.input.keyboard.layout.listen(|_| {
        if let Some(state) = snapshot::keyboard_state() {
            forward(Event::KeyboardChanged(state));
        }
    }));
    drop(bus);

    // The seat's selections.
    if let Some(seat) = G_SEAT_MANAGER.try_pin() {
        listeners.push(
            seat.events
                .set_selection
                .listen(|_| forward(Event::SelectionChanged(SelectionKind::Clipboard))),
        );
        listeners.push(
            seat.events
                .set_primary_selection
                .listen(|_| forward(Event::SelectionChanged(SelectionKind::Primary))),
        );
    }

    // The session lock of clients.
    if let Some(slm) = G_SESSION_LOCK_MANAGER.try_pin() {
        listeners.push(slm.events.lock.listen(|_| report_lock()));
        listeners.push(slm.events.unlock.listen(|_| report_lock()));
    }

    // Tablet mode, orientation and the rotation lock.
    if let Some(tablet) = G_TABLET_MODE_MANAGER.try_pin() {
        listeners.push(tablet.events.changed.listen(|_| report_tablet_mode()));
    }
    if let Some(rotation) = G_ROTATION_MANAGER.try_pin() {
        listeners.push(rotation.events.changed.listen(|_| report_tablet_mode()));
    }

    // New idle inhibitors of clients: the input manager files them in its
    // own listener, so the recheck waits for the event loop's next turn.
    if let Some(proto) = PROTO_IDLE_INHIBIT.try_pin() {
        listeners.push(proto.events.new_idle_inhibitor.listen(|_| {
            match G_EVENT_LOOP_MANAGER.try_pin() {
                Some(event_loop) => {
                    event_loop.do_later(idle::recheck);
                }
                None => idle::recheck(),
            }
        }));
    }
}

/// `WindowChanged` for `w` (not for kiosk windows, which the shell does not
/// see).
pub(crate) fn window_changed(w: &WindowSp) {
    if w.valid() && !crate::kiosk::kiosk_manager::is_kiosk_window(w) {
        forward(Event::WindowChanged(window_info(w)));
    }
}

/// `OutputChanged` for a monitor whose info differs from what the shell was
/// last told (the snapshot, `OutputAdded` or an earlier `OutputChanged`).
pub(crate) fn output_changed(monitor: &MonitorSp) {
    if !monitor.valid() || !G_EMBED_MANAGER.valid() {
        return;
    }
    let info = output_info(monitor);
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return;
    };
    let old = mgr
        .reported_outputs
        .borrow_mut()
        .insert(info.id.0, info.clone());
    drop(mgr);
    if old.as_ref() == Some(&info) {
        return;
    }
    forward(Event::OutputChanged(info));
}

/// The layer surfaces of a monitor were arranged (by the renderer): changed exclusive zones of layer-shell
/// clients reach the shell as `OutputChanged` (`OutputInfo::layer_reserved`).
pub fn layers_arranged(monitor: &MonitorSp) {
    // Also reached while the thread's state is torn down (a layer surface
    // destroyed then): only a live embedding with a shell looks further.
    if !G_EMBED_MANAGER
        .try_pin_if_alive()
        .is_some_and(|mgr| mgr.active())
    {
        return;
    }
    output_changed(monitor);
}

/// HyperWM: a monitor's image description or HDR metadata changed (a monitor
/// rule, automatic HDR for a fullscreen window, the metadata of a fullscreen
/// surface): `OutputChanged` (`OutputInfo::color`, `OutputInfo::hdr`) for an
/// output the shell already knows. An output the shell was not told of yet
/// reaches it with `OutputAdded`, which carries the new values.
pub fn output_color_changed(monitor: &MonitorSp) {
    let Some(mgr) = G_EMBED_MANAGER.try_pin_if_alive() else {
        return;
    };
    let id = output_id(monitor);
    let known = mgr.active() && mgr.reported_outputs.borrow().contains_key(&id.0);
    drop(mgr);
    if known {
        output_changed(monitor);
    }
}

/// Listens to a monitor's own events (its mode) for `OutputChanged`.
fn listen_monitor(monitor: &MonitorSp) {
    let Some(m) = monitor.try_deref() else {
        return;
    };
    let weak = monitor.downgrade();
    let mode = m.events.mode_changed.listen(move |_| {
        output_changed(&weak.lock());
    });
    let id = m.id.get();
    if let Some(mgr) = G_EMBED_MANAGER.try_pin() {
        let old = mgr.monitor_listeners.borrow_mut().insert(id, vec![mode]);
        drop(mgr);
        drop(old);
    }
}

/// A monitor went away: its listeners and the shell's elements on it go.
fn monitor_gone(output: OutputId) {
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return;
    };
    let old = mgr.monitor_listeners.borrow_mut().remove(&output.0);
    let reported = mgr.reported_outputs.borrow_mut().remove(&output.0);
    mgr.scene.remove_output(output);
    drop(mgr);
    drop(old);
    drop(reported);
    crate::embed::input::scene_changed();
    // The shell's override of the output goes with it (contract 1.6).
    crate::embed::settings::output_gone(output);
}

/// Tells the shell a changed tablet mode state (`Event::TabletModeChanged`),
/// once per change.
pub(crate) fn report_tablet_mode() {
    let state = snapshot::tablet_mode_state();
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return;
    };
    if mgr.reported_tablet.replace(Some(state)) == Some(state) {
        return;
    }
    drop(mgr);
    forward(Event::TabletModeChanged(state));
}

/// A key binding fired: `Event::BindTriggered` with the bind's key string as
/// configured, its dispatcher and its argument. The keybind manager's
/// `keybinds.triggered` comes here; other bind sources may call it.
pub fn forward_bind_triggered(keys: &str, dispatcher: &str, argument: &str) {
    forward(Event::BindTriggered {
        keys: keys.to_string(),
        dispatcher: dispatcher.to_string(),
        argument: argument.to_string(),
    });
}

/// The text inputs changed (for the input units that change the focused
/// text field outside the text input's own events).
pub fn text_input_changed() {
    text_input::changed();
}
