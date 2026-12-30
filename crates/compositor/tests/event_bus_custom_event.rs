// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Test names are `event_bus_custom_event_<name>`; the captured locals are `Rc<RefCell<_>>`/`Rc<Cell<_>>`; the tests further down cover `EventBus::add_plugin_event` and `remove_plugin_event`.

// The tests use 3.14 as an arbitrary double, not as pi.
#![allow(clippy::approx_constant)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use hyperwm_compositor::event::event_bus::{
    CustomEvent, CustomEventType, ValidVariant, bus, reset_bus,
};
use hyperwm_utils::memory::make_shared;

#[test]
fn event_bus_custom_event_emit_with_correct_args_succeeds_and_delivers() {
    let e = CustomEvent::new(
        "test".to_string(),
        vec![CustomEventType::Int, CustomEventType::String],
    );

    let received_int = Rc::new(Cell::new(0));
    let received_str = Rc::new(RefCell::new(String::new()));

    let (ri, rs) = (received_int.clone(), received_str.clone());
    let _listener = e.event.listen(move |args| {
        let ValidVariant::Int(i) = &args[0] else {
            panic!("expected an integer value")
        };
        let ValidVariant::String(s) = &args[1] else {
            panic!("expected a string value")
        };
        ri.set(*i);
        *rs.borrow_mut() = s.clone();
    });

    assert!(
        e.emit(&[
            ValidVariant::Int(42),
            ValidVariant::String("hello".to_string())
        ])
        .is_ok()
    );
    assert_eq!(received_int.get(), 42);
    assert_eq!(*received_str.borrow(), "hello");
}

#[test]
fn event_bus_custom_event_emit_with_too_few_args_fails() {
    let e = CustomEvent::new(
        "test".to_string(),
        vec![CustomEventType::Int, CustomEventType::String],
    );

    let result = e.emit(&[ValidVariant::Int(42)]);
    assert!(result.is_err());
    assert!(result.unwrap_err().contains("Too few"));
}

#[test]
fn event_bus_custom_event_emit_with_too_many_args_fails() {
    let e = CustomEvent::new("test".to_string(), vec![CustomEventType::Int]);

    let result = e.emit(&[
        ValidVariant::Int(42),
        ValidVariant::String("extra".to_string()),
    ]);
    assert!(result.is_err());
    assert!(result.unwrap_err().contains("Too many"));
}

#[test]
fn event_bus_custom_event_emit_with_wrong_arg_type_fails() {
    let e = CustomEvent::new("test".to_string(), vec![CustomEventType::Bool]);

    let result = e.emit(&[ValidVariant::String("not a bool".to_string())]);
    assert!(result.is_err());
    assert!(result.unwrap_err().contains("Invalid type for arg 0"));
}

#[test]
fn event_bus_custom_event_listener_receives_correct_arg_types() {
    let e = CustomEvent::new(
        "typed".to_string(),
        vec![
            CustomEventType::Bool,
            CustomEventType::Int,
            CustomEventType::Double,
            CustomEventType::String,
        ],
    );

    let received: Rc<RefCell<Vec<ValidVariant>>> = Rc::new(RefCell::new(vec![
        ValidVariant::Bool(false),
        ValidVariant::Int(0),
        ValidVariant::Double(0.0),
        ValidVariant::String(String::new()),
    ]));

    let r = received.clone();
    let _listener = e.event.listen(move |args| {
        *r.borrow_mut() = args.clone();
    });

    let result = e.emit(&[
        ValidVariant::Bool(true),
        ValidVariant::Int(99),
        ValidVariant::Double(3.14),
        ValidVariant::String("hello".to_string()),
    ]);
    assert!(result.is_ok());

    let got = received.borrow();
    assert!(matches!(got[0], ValidVariant::Bool(true)));
    assert!(matches!(got[1], ValidVariant::Int(99)));
    // double equality
    match got[2] {
        ValidVariant::Double(d) => assert!((d - 3.14).abs() <= f64::EPSILON * 4.0),
        _ => panic!("expected a double value"),
    }
    match &got[3] {
        ValidVariant::String(s) => assert_eq!(s, "hello"),
        _ => panic!("expected a string value"),
    }
}

// The tests below cover EventBus::add_plugin_event / remove_plugin_event
// and the shape of the bus.

#[test]
fn event_bus_add_plugin_event_registers_and_announces() {
    reset_bus();

    let announced = Rc::new(RefCell::new(Vec::<String>::new()));
    let a = announced.clone();
    let _l = bus()
        .events
        .plugin_event_added
        .listen(move |e| a.borrow_mut().push(e.name.clone()));

    let ev = make_shared(CustomEvent::new(
        "custom".to_string(),
        vec![CustomEventType::Bool],
    ));
    assert!(bus().add_plugin_event(ev.clone()).is_ok());
    assert_eq!(*announced.borrow(), vec!["custom".to_string()]);
    assert!(bus().events.plugin.borrow().contains_key("custom"));

    // a second event of the same name is refused and not announced again
    let dup = make_shared(CustomEvent::new("custom".to_string(), vec![]));
    let err = bus().add_plugin_event(dup).unwrap_err();
    assert_eq!(
        err,
        "failed to register event custom: event already registered."
    );
    assert_eq!(announced.borrow().len(), 1);

    // the registered event is the first one
    let stored = bus().events.plugin.borrow().get("custom").cloned().unwrap();
    assert!(stored == ev);

    reset_bus();
}

#[test]
fn event_bus_remove_plugin_event_unregisters_and_announces() {
    reset_bus();

    let removed = Rc::new(RefCell::new(Vec::<String>::new()));
    let r = removed.clone();
    let _l = bus()
        .events
        .plugin_event_removed
        .listen(move |n| r.borrow_mut().push(n.clone()));

    let err = bus().remove_plugin_event("nope").unwrap_err();
    assert_eq!(
        err,
        "failed to unregister event nope: event not registered."
    );
    assert!(removed.borrow().is_empty());

    let ev = make_shared(CustomEvent::new("gone".to_string(), vec![]));
    bus().add_plugin_event(ev).unwrap();
    assert!(bus().remove_plugin_event("gone").is_ok());
    assert_eq!(*removed.borrow(), vec!["gone".to_string()]);
    assert!(bus().events.plugin.borrow().is_empty());

    // removing twice fails the second time
    assert!(bus().remove_plugin_event("gone").is_err());

    reset_bus();
}

#[test]
fn event_bus_cancellable_events_let_listeners_cancel() {
    use hyperwm_compositor::event::event_bus::CallbackInfo;
    use hyperwm_utils::math::Vector2D;

    reset_bus();

    let _l = bus()
        .events
        .input
        .mouse
        .move_
        .listen_mut(|(_, info): &mut (Vector2D, CallbackInfo)| info.cancelled = true);

    let mut args = (Vector2D::new(1.0, 2.0), CallbackInfo::default());
    bus().events.input.mouse.move_.emit_ref(&mut args);
    assert!(args.1.cancelled);

    reset_bus();
}

#[test]
fn event_bus_declares_every_event() {
    reset_bus();
    let b = bus();
    let e = &b.events;

    // every event of the bus, by its name
    let counts = [
        e.ready.listener_count(),
        e.tick.listener_count(),
        e.start.listener_count(),
        e.exit.listener_count(),
        // window
        e.window.create.listener_count(),
        e.window.open.listener_count(),
        e.window.open_early.listener_count(),
        e.window.open_late.listener_count(),
        e.window.destroy.listener_count(),
        e.window.close.listener_count(),
        e.window.kill.listener_count(),
        e.window.active.listener_count(),
        e.window.urgent.listener_count(),
        e.window.title.listener_count(),
        e.window.class_.listener_count(),
        e.window.pin.listener_count(),
        e.window.fullscreen.listener_count(),
        e.window.minimize.listener_count(),
        e.window.floating.listener_count(),
        e.window.update_state.listener_count(),
        e.window.update_rules.listener_count(),
        e.window.move_to_workspace.listener_count(),
        e.window.bell.listener_count(),
        // layer
        e.layer.opened.listener_count(),
        e.layer.closed.listener_count(),
        e.layer.update_rules.listener_count(),
        // view
        e.view.create.listener_count(),
        e.view.destroy.listener_count(),
        // input
        e.input.mouse.move_.listener_count(),
        e.input.mouse.button.listener_count(),
        e.input.mouse.axis.listener_count(),
        e.input.keyboard.key.listener_count(),
        e.input.keyboard.layout.listener_count(),
        e.input.keyboard.focus.listener_count(),
        e.input.tablet.axis.listener_count(),
        e.input.tablet.button.listener_count(),
        e.input.tablet.proximity.listener_count(),
        e.input.tablet.tip.listener_count(),
        e.input.touch.cancel.listener_count(),
        e.input.touch.down.listener_count(),
        e.input.touch.up.listener_count(),
        e.input.touch.motion.listener_count(),
        // render
        e.render.pre_checks.listener_count(),
        e.render.pre.listener_count(),
        e.render.stage.listener_count(),
        // screenshare
        e.screenshare.state.listener_count(),
        // gesture
        e.gesture.swipe.begin.listener_count(),
        e.gesture.swipe.end.listener_count(),
        e.gesture.swipe.update.listener_count(),
        e.gesture.pinch.begin.listener_count(),
        e.gesture.pinch.end.listener_count(),
        e.gesture.pinch.update.listener_count(),
        // monitor
        e.monitor.new_mon.listener_count(),
        e.monitor.destroy_mon.listener_count(),
        e.monitor.pre_added.listener_count(),
        e.monitor.added.listener_count(),
        e.monitor.pre_removed.listener_count(),
        e.monitor.removed.listener_count(),
        e.monitor.pre_commit.listener_count(),
        e.monitor.focused.listener_count(),
        e.monitor.layout_changed.listener_count(),
        // workspace
        e.workspace.move_to_monitor.listener_count(),
        e.workspace.active.listener_count(),
        e.workspace.special_active.listener_count(),
        e.workspace.created_early.listener_count(),
        e.workspace.created_late.listener_count(),
        e.workspace.removed.listener_count(),
        e.workspace.renamed.listener_count(),
        // config
        e.config.pre_reload.listener_count(),
        e.config.reloaded.listener_count(),
        e.config.props_refreshed.listener_count(),
        // keybinds
        e.keybinds.submap.listener_count(),
        // plugin events
        e.plugin_event_added.listener_count(),
        e.plugin_event_removed.listener_count(),
    ];
    assert_eq!(
        counts.len(),
        4 + 19 + 3 + 2 + 14 + 3 + 1 + 6 + 9 + 7 + 3 + 1 + 2
    );
    assert!(counts.iter().all(|&c| c == 0));
    assert!(e.plugin.borrow().is_empty());

    // reset_bus gives a fresh bus: listeners of the old one are gone with it
    drop(b);
    let _l = bus().events.tick.listen(|_| {});
    assert_eq!(bus().events.tick.listener_count(), 1);
    reset_bus();
    assert_eq!(bus().events.tick.listener_count(), 0);
}
