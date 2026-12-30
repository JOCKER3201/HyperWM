// Tests of the hyperwm-embed contract from outside the crate, as the shell and
// the compositor use it: every type the other side builds is constructible
// here (constructors, Default and field assignment on #[non_exhaustive]
// structs), the default trait bodies answer as documented, and the version
// rule holds. Expected values come from the crate documentation and the
// protocol XMLs the enums mirror (wl_output.transform, text-input-v3).

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use hyperwm_embed::effects::{EffectDecision, WindowEffect, WindowEffectKind};
use hyperwm_embed::geometry::{Rect, Transform};
use hyperwm_embed::input::{InputDisposition, InputEvent, KeyState};
use hyperwm_embed::render::{FrameContext, RenderOutcome};
use hyperwm_embed::scene::{Element, InputRegion, SceneCommit, SceneLayer};
use hyperwm_embed::text_input::{ContentHints, Preedit};
use hyperwm_embed::{
    CONTRACT_VERSION, ContractVersion, DispatchOutcome, EffectId, ElementId, Event, Host,
    HostError, HostInfo, OutputId, Registration, RestartPolicy, Shell, ShellFactory, Snapshot,
    WindowId,
};

/// A host that implements nothing: every default body.
struct EmptyHost;
impl Host for EmptyHost {}

/// A host with a dispatcher table, as a test host of the shell would be.
#[derive(Default)]
struct TableHost {
    names: RefCell<Vec<String>>,
}

impl Host for TableHost {
    fn info(&self) -> HostInfo {
        let mut info = HostInfo::default();
        info.version = "0.0.1".into();
        info
    }

    fn dispatch(&self, dispatcher: &str, argument: &str) -> hyperwm_embed::DispatchResult {
        if self.names.borrow().iter().any(|n| n == dispatcher) {
            let mut outcome = DispatchOutcome::new();
            outcome.pass_event = argument == "pass";
            Ok(outcome)
        } else {
            Err(format!("Invalid dispatcher {dispatcher}"))
        }
    }

    fn register_dispatcher(
        &self,
        name: &str,
        _handler: hyperwm_embed::DispatcherFn,
    ) -> Result<(), HostError> {
        if self.names.borrow().iter().any(|n| n == name) {
            return Err(HostError::DispatcherExists(name.into()));
        }
        self.names.borrow_mut().push(name.into());
        Ok(())
    }
}

/// A shell that records what it receives.
#[derive(Default)]
struct RecordingShell {
    events: Rc<RefCell<Vec<Event>>>,
    host: Option<Rc<dyn Host>>,
}

impl Shell for RecordingShell {
    fn registration(&self) -> Registration {
        let mut r = Registration::new("test-shell");
        r.features.scene = true;
        r
    }

    fn registered(&mut self, host: Rc<dyn Host>, snapshot: Snapshot) {
        assert_eq!(snapshot.restarts, 0);
        self.host = Some(host);
    }

    fn event(&mut self, event: &Event) {
        self.events.borrow_mut().push(event.clone());
    }

    fn input(&mut self, event: &InputEvent) -> InputDisposition {
        match event {
            InputEvent::Key {
                state: KeyState::Pressed,
                ..
            } => InputDisposition::Consume,
            _ => InputDisposition::Pass,
        }
    }

    fn render(&mut self, frame: &FrameContext) -> RenderOutcome {
        let mut element = Element::new(
            ElementId(1),
            SceneLayer::Panel,
            Rect {
                x: 0.0,
                y: 0.0,
                width: 100.0,
                height: 30.0,
            },
        );
        element.opacity = 0.5;
        element.input = InputRegion::None;
        let mut outcome = RenderOutcome::default();
        outcome.commit = Some(SceneCommit::new(frame.output, vec![element]));
        outcome
    }
}

/// A shell that only implements the two required methods.
struct MinimalShell;
impl Shell for MinimalShell {
    fn registration(&self) -> Registration {
        Registration::new("minimal")
    }
    fn registered(&mut self, _host: Rc<dyn Host>, _snapshot: Snapshot) {}
}

#[test]
fn contract_version_rule() {
    // 1.10: the shell's theme for the overview (crate documentation, CONTRACT_VERSION).
    assert_eq!(
        CONTRACT_VERSION,
        ContractVersion {
            major: 1,
            minor: 10
        }
    );
    // Shells built against 1.0 to 1.9 are still served.
    assert!(CONTRACT_VERSION.serves(ContractVersion { major: 1, minor: 0 }));
    assert!(CONTRACT_VERSION.serves(ContractVersion { major: 1, minor: 1 }));
    assert!(CONTRACT_VERSION.serves(ContractVersion { major: 1, minor: 2 }));
    assert!(CONTRACT_VERSION.serves(ContractVersion { major: 1, minor: 3 }));
    assert!(CONTRACT_VERSION.serves(ContractVersion { major: 1, minor: 4 }));
    assert!(CONTRACT_VERSION.serves(ContractVersion { major: 1, minor: 5 }));
    assert!(CONTRACT_VERSION.serves(ContractVersion { major: 1, minor: 6 }));
    assert!(CONTRACT_VERSION.serves(ContractVersion { major: 1, minor: 7 }));
    assert!(CONTRACT_VERSION.serves(ContractVersion { major: 1, minor: 8 }));
    assert!(CONTRACT_VERSION.serves(ContractVersion { major: 1, minor: 9 }));
    let newer = ContractVersion {
        major: 1,
        minor: 11,
    };
    assert!(newer.serves(CONTRACT_VERSION));
    assert!(!CONTRACT_VERSION.serves(newer));
    assert!(
        !ContractVersion {
            major: 2,
            minor: 10
        }
        .serves(CONTRACT_VERSION)
    );
    assert_eq!(ContractVersion::default(), CONTRACT_VERSION);
    assert_eq!(Registration::new("x").contract, CONTRACT_VERSION);
}

#[test]
fn empty_host_defaults() {
    let host = EmptyHost;
    assert!(host.dispatch("workspace", "1").is_err());
    assert_eq!(
        host.set_output_power(OutputId(1), false),
        Err(HostError::NotSupported("set_output_power"))
    );
    assert!(host.outputs().is_empty());
    assert!(host.windows().is_empty());
    assert!(host.vulkan_device().is_none());
    assert!(!host.lock_state().is_locked());
    assert!(!host.idle_state().inhibited);
    assert_eq!(host.snapshot(), Snapshot::default());
}

#[test]
fn dispatchers_through_a_host() {
    let host = TableHost::default();
    let handler: hyperwm_embed::DispatcherFn = Rc::new(|_| Ok(DispatchOutcome::new()));
    host.register_dispatcher("hypershell:toggle", handler.clone())
        .unwrap();
    assert_eq!(
        host.register_dispatcher("hypershell:toggle", handler),
        Err(HostError::DispatcherExists("hypershell:toggle".into()))
    );
    assert!(
        host.dispatch("hypershell:toggle", "pass")
            .unwrap()
            .pass_event
    );
    assert!(host.dispatch("nope", "").is_err());
}

#[test]
fn shell_through_a_factory() {
    let events = Rc::new(RefCell::new(Vec::new()));
    let shared = events.clone();
    let factory: ShellFactory = Rc::new(move || {
        Box::new(RecordingShell {
            events: shared.clone(),
            host: None,
        }) as Box<dyn Shell>
    });
    let mut shell = factory();
    assert!(shell.registration().features.scene);
    shell.registered(Rc::new(EmptyHost), Snapshot::default());
    shell.event(&Event::ConfigReloaded);
    shell.event(&Event::WindowFocused(Some(WindowId(0x1234))));
    assert_eq!(events.borrow().len(), 2);

    let key = InputEvent::Key {
        time_ms: 1,
        keycode: 30,
        state: KeyState::Pressed,
        device: None,
    };
    assert_eq!(shell.input(&key), InputDisposition::Consume);
    assert_eq!(
        shell.input(&InputEvent::PointerFrame),
        InputDisposition::Pass
    );

    let mut frame = FrameContext::default();
    frame.output = OutputId(7);
    let outcome = shell.render(&frame);
    let commit = outcome.commit.unwrap();
    assert_eq!(commit.output, OutputId(7));
    assert_eq!(commit.elements[0].opacity, 0.5);
    assert_eq!(commit.elements[0].layer, SceneLayer::Panel);
}

#[test]
fn minimal_shell_defaults() {
    let mut shell = MinimalShell;
    assert_eq!(
        shell.input(&InputEvent::TouchCancel),
        InputDisposition::Pass
    );
    assert_eq!(
        shell.render(&FrameContext::default()),
        RenderOutcome::default()
    );
    let effect = WindowEffect::new(EffectId(1), WindowEffectKind::Map, vec![WindowId(1)]);
    assert_eq!(shell.window_effect(&effect), EffectDecision::Default);
    shell.unregistering();
}

#[test]
fn scene_layers_are_ordered_back_to_front() {
    assert!(SceneLayer::Desktop < SceneLayer::Panel);
    assert!(SceneLayer::Panel < SceneLayer::Raised);
    assert!(SceneLayer::Raised < SceneLayer::Overlay);
    let e = Element::new(ElementId(3), SceneLayer::Desktop, Rect::default());
    assert!(e.visible && !e.lock_screen && e.image.is_none() && e.opacity == 1.0);
}

#[test]
fn protocol_values() {
    // wl_output.transform
    assert_eq!(Transform::from_wl(0), Some(Transform::Normal));
    assert_eq!(Transform::from_wl(5), Some(Transform::Flipped90));
    assert_eq!(Transform::from_wl(8), None);
    assert_eq!(Transform::Rotate270 as u32, 3);
    // zwp_text_input_v3.content_hint
    let hints = ContentHints(ContentHints::COMPLETION.0 | ContentHints::MULTILINE.0);
    assert!(hints.contains(ContentHints::MULTILINE));
    assert!(!hints.contains(ContentHints::HIDDEN_TEXT));
    assert_eq!(ContentHints::MULTILINE.0, 0x200);
    let p = Preedit::new("abc");
    assert_eq!((p.cursor_begin, p.cursor_end), (3, 3));
}

#[test]
fn restart_policy_default() {
    let p = RestartPolicy::default();
    assert_eq!(p.max_restarts, 5);
    assert_eq!(p.window, Duration::from_secs(60));
}

#[test]
fn registration_chooses_the_restart_policy() {
    // Without a choice the compositor's policy applies.
    let r = Registration::new("shell");
    assert_eq!(r.restart_policy, None);
    // The shell sets its own after construction, as every field of a
    // #[non_exhaustive] struct it fills.
    let mut r = Registration::new("shell");
    r.restart_policy = Some(RestartPolicy::new(2, Duration::from_secs(10)));
    assert_eq!(r.restart_policy.map(|p| p.max_restarts), Some(2));
    assert_eq!(
        r.restart_policy.map(|p| p.window),
        Some(Duration::from_secs(10))
    );
}

#[test]
fn contract_1_2_additions() {
    use hyperwm_embed::bell::BellSound;
    use hyperwm_embed::gesture::{
        GestureEvent, GestureKind, GesturePhase, GestureSource, NavigationInfo, NavigationPhase,
    };

    // GestureEvent::new fills the 1.2 fields with their empty values.
    let e = GestureEvent::new(
        5,
        GestureSource::Touchscreen,
        GestureKind::EdgeSwipe {
            edge: hyperwm_embed::gesture::ScreenEdge::Bottom,
            fingers: 1,
        },
        GesturePhase::Begin,
    );
    assert_eq!(e.id, 0);
    assert_eq!(e.origin, hyperwm_embed::geometry::Point::default());
    assert_eq!(e.offset, hyperwm_embed::geometry::Point::default());
    assert_eq!(e.direction, None);
    assert_eq!(e.navigation, None);

    // The navigation state starts short, without samples.
    let nav = NavigationInfo::default();
    assert_eq!(nav.phase, NavigationPhase::Short);
    assert_eq!(nav.samples, 0);
    assert!(!nav.shows_overview && !nav.overview_shown);

    // The bell sound event carries what to play.
    let ev = Event::BellSound(BellSound::File("/sound.ogg".into()));
    assert!(
        matches!(ev, Event::BellSound(BellSound::File(ref p)) if p.as_os_str() == "/sound.ogg")
    );
    assert_ne!(BellSound::Default, BellSound::File("x".into()));
}

#[test]
fn contract_1_3_additions() {
    use hyperwm_embed::overview::{NavigationOutcome, OutputStyle, OverviewState};
    use hyperwm_embed::scene::ElementRole;

    // A new element is plain; the shell sets the role by assignment.
    let mut wallpaper = Element::new(
        ElementId(1),
        SceneLayer::Desktop,
        Rect {
            x: 0.0,
            y: 0.0,
            width: 1920.0,
            height: 1080.0,
        },
    );
    assert_eq!(wallpaper.role, ElementRole::Plain);
    assert_eq!(ElementRole::default(), ElementRole::Plain);
    wallpaper.role = ElementRole::Wallpaper;
    let mut background = wallpaper.clone();
    background.id = ElementId(2);
    background.role = ElementRole::OverviewBackground;
    let commit = SceneCommit::new(OutputId(1), vec![wallpaper, background]);
    assert_eq!(commit.elements[1].role, ElementRole::OverviewBackground);

    // HyperWM's own style without a shell.
    let style = OutputStyle::default();
    assert_eq!(
        (style.px_per_dp, style.frame_radius, style.touch_first),
        (1.0, 0.0, false)
    );
    let mut shell_style = OutputStyle::new(1.5, 24.0, true);
    shell_style.frame_radius = 20.0;
    assert_eq!(shell_style.frame_radius, 20.0);

    // The default bodies answer NotSupported.
    let host = EmptyHost;
    assert_eq!(
        host.set_output_style(OutputId(1), Some(shell_style)),
        Err(HostError::NotSupported("set_output_style"))
    );
    assert_eq!(
        host.set_output_style(OutputId(1), None),
        Err(HostError::NotSupported("set_output_style"))
    );
    assert_eq!(
        host.set_shell_overlay(OutputId(1), true),
        Err(HostError::NotSupported("set_shell_overlay"))
    );

    // The events the shell acts on.
    let opened = Event::Overview {
        output: OutputId(1),
        state: OverviewState::Opened,
    };
    assert!(matches!(
        opened,
        Event::Overview {
            state: OverviewState::Opened,
            ..
        }
    ));
    let closed = Event::Overview {
        output: OutputId(1),
        state: OverviewState::Closed { launched: true },
    };
    assert!(matches!(
        closed,
        Event::Overview {
            state: OverviewState::Closed { launched: true },
            ..
        }
    ));
    let home = Event::Navigation {
        output: OutputId(2),
        outcome: NavigationOutcome::Home,
    };
    assert!(matches!(
        home,
        Event::Navigation {
            output: OutputId(2),
            outcome: NavigationOutcome::Home
        }
    ));
    assert_ne!(NavigationOutcome::Previous, NavigationOutcome::Next);
    assert_ne!(NavigationOutcome::Overview, NavigationOutcome::Home);
}

#[test]
fn contract_1_4_additions() {
    use hyperwm_embed::home::HomeState;
    use hyperwm_embed::output::OutputInfo;

    // An output is home only when the host says so; a restarted shell reads
    // it from the outputs of its snapshot.
    assert!(!OutputInfo::default().home);
    let mut snapshot = Snapshot::default();
    let mut output = OutputInfo::default();
    output.home = true;
    snapshot.outputs.push(output);
    assert!(snapshot.outputs[0].home);

    // A trip under the desktop and back runs through the four states.
    let trip = [
        HomeState::Entering,
        HomeState::Entered,
        HomeState::Leaving,
        HomeState::Left,
    ];
    for state in trip {
        let event = Event::Home {
            output: OutputId(3),
            state,
        };
        assert!(matches!(
            event,
            Event::Home { output: OutputId(3), state: s } if s == state
        ));
    }

    // Home is reached through HyperWM's `home` dispatcher, not a host method
    // of its own: a host without dispatchers refuses it.
    let host = EmptyHost;
    assert!(host.dispatch("home", "toggle").is_err());
}

#[test]
fn contract_1_5_additions() {
    use std::cell::Cell;
    use std::os::fd::AsFd;
    use std::time::Duration;

    use hyperwm_embed::event_loop::{FdCallback, FdInterest, FdReadiness, TimerCallback};
    use hyperwm_embed::window::WindowInfo;
    use hyperwm_embed::{FdWatchId, TimerId};

    // A window is in the background only when the host says so; it is not
    // the minimized state (docs/BACKGROUND.md section 4).
    let info = WindowInfo::default();
    assert!(!info.background);
    assert!(!info.minimized);
    let mut info = info;
    info.background = true;
    assert!(info.background && !info.minimized);

    // The interest and readiness bits are wl_event_loop's.
    assert_eq!(FdInterest::READABLE.0, 1);
    assert_eq!(FdInterest::WRITABLE.0, 2);
    assert_eq!(FdReadiness::HANGUP.0, 4);
    assert_eq!(FdReadiness::ERROR.0, 8);
    let both = FdInterest::READABLE.union(FdInterest::WRITABLE);
    assert!(both.contains(FdInterest::READABLE) && both.contains(FdInterest::WRITABLE));
    assert!(!FdInterest::READABLE.contains(FdInterest::WRITABLE));
    assert!(FdReadiness(5).contains(FdReadiness::READABLE));
    assert!(!FdReadiness(5).contains(FdReadiness::WRITABLE));

    // A host that implements none of the event loop refuses every call, so a
    // 1.4 host keeps compiling and the shell can fall back.
    let host = EmptyHost;
    let (a, _b) = std::os::unix::net::UnixStream::pair().unwrap();
    let called = Rc::new(Cell::new(false));
    let fd_called = called.clone();
    let on_fd: FdCallback = Rc::new(move |_| fd_called.set(true));
    assert_eq!(
        host.watch_fd(a.as_fd(), FdInterest::READABLE, on_fd),
        Err(HostError::NotSupported("watch_fd"))
    );
    assert_eq!(
        host.update_fd_watch(FdWatchId(1), FdInterest::NONE),
        Err(HostError::NotSupported("update_fd_watch"))
    );
    assert_eq!(
        host.unwatch_fd(FdWatchId(1)),
        Err(HostError::NotSupported("unwatch_fd"))
    );
    let timer_called = called.clone();
    let on_timer: TimerCallback = Rc::new(move || timer_called.set(true));
    assert_eq!(
        host.add_timer(Duration::ZERO, on_timer),
        Err(HostError::NotSupported("add_timer"))
    );
    assert_eq!(
        host.remove_timer(TimerId(1)),
        Err(HostError::NotSupported("remove_timer"))
    );
    assert!(!called.get());

    // The screencast event's kind is eScreenshareType (1 to 4).
    let event = Event::Screencast {
        active: true,
        kind: 4,
        owner: "1".into(),
    };
    assert!(matches!(event, Event::Screencast { kind: 4, .. }));
}

#[test]
fn contract_1_6_additions() {
    use hyperwm_embed::options::{Gaps, Gradient, OptionValue, Rgba};
    use hyperwm_embed::output::OutputOverrides;
    use hyperwm_embed::workspace::WorkspaceRuleInfo;

    // The shell builds overrides with the constructor and field assignment;
    // overrides with no field set override nothing.
    let mut overrides = OutputOverrides::new();
    assert!(overrides.is_empty());
    overrides.layout = Some("monocle".into());
    overrides.gaps_in = Some(Gaps::uniform(0));
    overrides.gaps_out = Some(Gaps::uniform(0));
    assert!(!overrides.is_empty());
    assert_eq!(
        overrides.gaps_out,
        Some(Gaps {
            top: 0,
            right: 0,
            bottom: 0,
            left: 0
        })
    );

    // Gaps keep the CSS order (top, right, bottom, left).
    let gaps = Gaps {
        top: 1,
        right: 2,
        bottom: 3,
        left: 4,
    };
    assert_eq!(gaps.min_side(), 1);
    assert_eq!(Gaps::uniform(7).min_side(), 7);

    // Colours come from and go to 0xAARRGGBB, as the colour options store them.
    let c = Rgba::from_argb(0x80ff0000);
    assert_eq!((c.r, c.g, c.b), (1.0, 0.0, 0.0));
    assert!((c.a - 128.0 / 255.0).abs() < 1e-12);
    assert_eq!(c.to_argb(), 0x80ff0000);
    assert_eq!(
        Rgba {
            r: 2.0,
            g: -1.0,
            b: 0.5,
            a: 1.0
        }
        .to_argb(),
        0xffff0080
    );

    // The host fills gradients and rule infos (Default plus fields).
    let mut gradient = Gradient::default();
    gradient.colors.push(c);
    gradient.angle = 0.5;
    let value = OptionValue::Gradient(gradient.clone());
    assert!(matches!(&value, OptionValue::Gradient(g) if g.colors.len() == 1));
    let mut rule = WorkspaceRuleInfo::default();
    rule.selector = "1".into();
    rule.layout = Some("monocle".into());
    assert!(rule.monitor.is_none() && !rule.enabled);

    // A host that implements none of 1.6 refuses or answers empty, so a 1.5
    // host keeps compiling and the shell can fall back.
    let host = EmptyHost;
    assert_eq!(
        host.set_output_overrides(OutputId(1), Some(overrides)),
        Err(HostError::NotSupported("set_output_overrides"))
    );
    assert_eq!(
        host.set_output_overrides(OutputId(1), None),
        Err(HostError::NotSupported("set_output_overrides"))
    );
    assert_eq!(host.option("general:gaps_out"), None);
    assert!(host.workspace_rules().is_empty());

    // The event that follows a reload is the old one.
    assert_eq!(Event::ConfigReloaded, Event::ConfigReloaded.clone());
}

#[test]
fn contract_1_7_additions() {
    use hyperwm_embed::geometry::Point;

    // A host that does not know its placement answers the documented
    // default: every layer of the shell takes input, as before 1.7.
    let host = EmptyHost;
    assert_eq!(
        host.input_layer_at(Point::default()),
        Some(SceneLayer::Desktop)
    );
    assert_eq!(
        host.input_layer_at(Point { x: 1e6, y: -1e6 }),
        Some(SceneLayer::Desktop)
    );
}

#[test]
fn contract_1_8_additions() {
    use std::cell::RefCell;

    use hyperwm_embed::input::KeyboardFocusMode;

    // The default focus mode is the exclusive one, the meaning of
    // `set_keyboard_focus`.
    assert_eq!(KeyboardFocusMode::default(), KeyboardFocusMode::Exclusive);

    // A host before 1.8 answers `set_keyboard_focus_mode` with its
    // `set_keyboard_focus`, whatever the mode.
    struct Recording(RefCell<Vec<Option<ElementId>>>);
    impl Host for Recording {
        fn set_keyboard_focus(
            &self,
            element: Option<ElementId>,
        ) -> Result<(), hyperwm_embed::HostError> {
            self.0.borrow_mut().push(element);
            Ok(())
        }
    }
    let host = Recording(RefCell::new(Vec::new()));
    assert_eq!(
        host.set_keyboard_focus_mode(Some(ElementId(4)), KeyboardFocusMode::OnDemand),
        Ok(())
    );
    assert_eq!(
        host.set_keyboard_focus_mode(None, KeyboardFocusMode::Exclusive),
        Ok(())
    );
    assert_eq!(*host.0.borrow(), vec![Some(ElementId(4)), None]);
    assert_eq!(
        EmptyHost.set_keyboard_focus_mode(Some(ElementId(4)), KeyboardFocusMode::OnDemand),
        Err(hyperwm_embed::HostError::NotSupported("set_keyboard_focus"))
    );

    // The event a shell gets when a client took the keyboard.
    let lost = Event::KeyboardFocusLost(ElementId(4));
    assert_eq!(lost.clone(), lost);
}

#[test]
fn contract_1_9_additions() {
    use hyperwm_embed::keyboard::HeldModifiers;

    // The modifiers combine as flags.
    let held = HeldModifiers::CONTROL | HeldModifiers::SHIFT;
    assert!(held.contains(HeldModifiers::CONTROL));
    assert!(held.contains(HeldModifiers::SHIFT));
    assert!(!held.contains(HeldModifiers::ALT));
    assert!(!held.contains(HeldModifiers::LOGO));
    assert!(held.contains(HeldModifiers::NONE));
    assert!(HeldModifiers::default().is_empty());
    assert_eq!(HeldModifiers::default(), HeldModifiers::NONE);
    let mut all = HeldModifiers::NONE;
    all |= HeldModifiers::ALT;
    all |= HeldModifiers::LOGO;
    assert!(all.contains(HeldModifiers::ALT | HeldModifiers::LOGO));

    // A host before 1.9 has no virtual keyboard.
    assert_eq!(
        EmptyHost.virtual_keyboard_type("text"),
        Err(hyperwm_embed::HostError::NotSupported(
            "virtual_keyboard_type"
        ))
    );
    assert_eq!(
        EmptyHost.virtual_keyboard_key("BackSpace", HeldModifiers::NONE),
        Err(hyperwm_embed::HostError::NotSupported(
            "virtual_keyboard_key"
        ))
    );
}

#[test]
fn contract_1_10_additions() {
    use hyperwm_embed::ShellTheme;

    assert_eq!(
        CONTRACT_VERSION,
        ContractVersion {
            major: 1,
            minor: 10
        }
    );
    // A 1.10 host serves shells built against 1.9 and 1.10, not newer ones.
    assert!(CONTRACT_VERSION.serves(ContractVersion { major: 1, minor: 9 }));
    assert!(CONTRACT_VERSION.serves(ContractVersion {
        major: 1,
        minor: 10
    }));
    assert!(!CONTRACT_VERSION.serves(ContractVersion {
        major: 1,
        minor: 11
    }));

    // The shell builds the theme with a struct expression (the struct is
    // exhaustive); the default is the settings' built-in values.
    let theme = ShellTheme {
        wallpaper: "/usr/share/backgrounds/example.png".to_owned(),
        draw_wallpaper: false,
        seed_color: "#1E88E5".to_owned(),
        dark_mode: false,
        color_scheme: "scheme-vibrant".to_owned(),
        theme_source: Some("accent".to_owned()),
        theme_wallpaper: String::new(),
        icon_theme: "Example".to_owned(),
    };
    assert_eq!(theme.clone(), theme);
    let defaults = ShellTheme::default();
    assert_eq!(defaults.wallpaper, "");
    assert!(defaults.draw_wallpaper);
    assert_eq!(defaults.seed_color, "#6750A4");
    assert!(defaults.dark_mode);
    assert_eq!(defaults.color_scheme, "scheme-tonal-spot");
    assert_eq!(defaults.theme_source.as_deref(), Some("wallpaper"));
    assert_eq!(defaults.theme_wallpaper, "");
    assert_eq!(defaults.icon_theme, "Adwaita");
    assert_eq!(
        ShellTheme {
            seed_color: "#E53935".to_owned(),
            ..ShellTheme::default()
        }
        .seed_color,
        "#E53935"
    );

    // A host before 1.10 takes no theme.
    assert_eq!(
        EmptyHost.set_shell_theme(theme.clone()),
        Err(HostError::NotSupported("set_shell_theme"))
    );

    // A host that takes it gets the values as the shell built them.
    struct Recording(RefCell<Vec<ShellTheme>>);
    impl Host for Recording {
        fn set_shell_theme(&self, theme: ShellTheme) -> Result<(), HostError> {
            self.0.borrow_mut().push(theme);
            Ok(())
        }
    }
    let host = Recording(RefCell::new(Vec::new()));
    assert_eq!(host.set_shell_theme(theme.clone()), Ok(()));
    assert_eq!(*host.0.borrow(), vec![theme]);
    // Through the trait object the shell holds.
    let shared: Rc<dyn Host> = Rc::new(EmptyHost);
    assert!(shared.set_shell_theme(ShellTheme::default()).is_err());
}
