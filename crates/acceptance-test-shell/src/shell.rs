// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The test shell: a [`Shell`] that journals what it sees and registers
//! dispatchers through which the suite drives it.
//!
//! It takes window effects (answering Default) and the scene, so that the
//! compositor calls it for effects and for every frame. It draws nothing, but
//! commits what a desktop shell commits on every output ([`crate::desktop`]):
//! an element that covers the output on the desktop layer and a panel strip
//! along its top edge, both with a full input region. It keeps pointer, touch
//! and tablet input only over those of its elements that lie on or above the
//! layer [`Host::input_layer_at`] names for the position, as the contract
//! asks a shell to do, and passes everything else on.
//!
//! Dispatchers (registered by every shell object in
//! [`Shell::registered`]; the suite calls them with the `dispatch` request):
//!
//! - `testshell:echo <text>`: journals the call and succeeds;
//! - `testshell:fail <text>`: fails with `<text>` as the error;
//! - `testshell:panic [text]`: panics (the compositor restarts the shell);
//! - `testshell:consume-key <evdev keycode>|clear`: the shell consumes that key
//!   from now on (`clear`: no key);
//! - `testshell:host <query>`: asks the host and journals the answer as JSON;
//!   queries `info`, `outputs`, `windows`, `workspaces`, `cursor`, and of
//!   contract 1.6 `option:<name>` ([`Host::option`]; `null` for no option)
//!   and `workspacerules` ([`Host::workspace_rules`]), and of contract 1.7
//!   `input-layer:<x>,<y>` ([`Host::input_layer_at`] at a global position,
//!   answered as `{"layer": "<layer name>"}`, `none` for no layer);
//! - `testshell:overrides <output id> <layout|-> <gaps in|-> <gaps out|->` or
//!   `testshell:overrides <output id> clear`: sets or clears the shell's
//!   output overrides ([`Host::set_output_overrides`], contract 1.6; a gap is
//!   one number for every side) and journals the result;
//! - `testshell:dispatch <dispatcher> [argument]`: runs a compositor
//!   dispatcher through [`Host::dispatch`] and journals the result;
//! - `testshell:animate <milliseconds>`: from now on, for that long, every
//!   render asks for another frame ([`RenderOutcome::needs_frame`]) and
//!   changes nothing else; the first frame is asked for with
//!   [`Host::schedule_frame`] on every enabled output. The renders that asked
//!   are counted per output (`animation_renders` of the `testshell` state).

use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use hyperwm_embed::effects::{EffectDecision, WindowEffect, WindowEffectKind};
use hyperwm_embed::geometry::Point;
use hyperwm_embed::input::{ButtonState, KeyState};
use hyperwm_embed::options::{Gaps, OptionValue, Rgba};
use hyperwm_embed::output::OutputOverrides;
use hyperwm_embed::render::{FrameContext, RenderOutcome};
use hyperwm_embed::scene::SceneCommit;
use hyperwm_embed::{
    DispatchOutcome, DispatchResult, DispatcherFn, Event, Host, InputDisposition, InputEvent,
    OutputId, Registration, RestartPolicy, Shell, ShellFactory, Snapshot, WindowId,
};
use serde_json::{Value, json};

use crate::desktop::{self, Committed};
use crate::journal;

/// The name the test shell registers under.
pub const SHELL_NAME: &str = "acceptance-test-shell";

/// Restarts the test shell allows within [`RESTART_WINDOW`]: one more panic
/// leaves it down.
pub const MAX_RESTARTS: u32 = 2;

/// The time window the restarts are counted in (longer than any suite).
pub const RESTART_WINDOW: Duration = Duration::from_secs(3600);

/// The dispatchers every shell object registers.
pub const DISPATCHERS: &[&str] = &[
    "testshell:echo",
    "testshell:fail",
    "testshell:panic",
    "testshell:consume-key",
    "testshell:host",
    "testshell:dispatch",
    "testshell:overrides",
    "testshell:animate",
];

/// A test shell object; `id` numbers the objects the factory created.
pub struct TestShell {
    id: u32,
    host: Option<Rc<dyn Host>>,
    /// The elements committed on each output (by output id). A restarted
    /// shell object starts over: the compositor drops the elements of the
    /// shell that panicked.
    committed: HashMap<i64, Committed>,
}

/// The factory the shell compositor embeds: creates numbered test shells.
pub fn factory() -> ShellFactory {
    Rc::new(|| {
        let id = journal::with(|j| {
            let id = j.created;
            j.created += 1;
            id
        });
        journal::push(format!("created {id}"));
        Box::new(TestShell {
            id,
            host: None,
            committed: HashMap::new(),
        }) as Box<dyn Shell>
    })
}

/// `0x<hex>` of a window id, as `clients` prints window addresses.
fn window_address(id: WindowId) -> String {
    format!("0x{:x}", id.0)
}

/// A comma-separated list, `-` when empty (journal lines stay one token per
/// field).
fn list(items: impl IntoIterator<Item = String>) -> String {
    let joined = items.into_iter().collect::<Vec<_>>().join(",");
    if joined.is_empty() {
        "-".to_string()
    } else {
        joined
    }
}

/// A journal field value without spaces (spaces become `_`, empty `-`).
fn token(text: &str) -> String {
    if text.is_empty() {
        "-".to_string()
    } else {
        text.replace(char::is_whitespace, "_")
    }
}

/// The variant name of a value's `Debug` text (`WindowOpened(..)` gives
/// `WindowOpened`).
fn variant_name(debug: &str) -> String {
    debug
        .split(['(', ' ', '{'])
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The class of a window the shell knows (`?` when unknown).
fn known_class(id: WindowId) -> String {
    journal::with(|j| j.window_classes.get(&id.0).cloned()).unwrap_or_else(|| "?".to_string())
}

/// The journal line of an event of shell object `n`, or `None` for events
/// that are only counted (presented frames).
pub fn event_line(n: u32, event: &Event) -> Option<String> {
    let details = match event {
        Event::Presented(_) => {
            journal::with(|j| j.presented += 1);
            return None;
        }
        Event::OutputAdded(o) => format!("output-added id={} name={}", o.id.0, token(&o.name)),
        Event::OutputRemoved(id) => format!("output-removed id={}", id.0),
        Event::OutputChanged(o) => format!("output-changed id={} name={}", o.id.0, token(&o.name)),
        Event::OutputFocused(id) => format!("output-focused id={}", id.0),
        Event::WindowOpened(w) => {
            journal::with(|j| j.window_classes.insert(w.id.0, w.app_id.clone()));
            format!(
                "window-opened id={} class={} title={}",
                window_address(w.id),
                token(&w.app_id),
                token(&w.title)
            )
        }
        Event::WindowClosed(id) => format!(
            "window-closed id={} class={}",
            window_address(*id),
            token(&known_class(*id))
        ),
        Event::WindowChanged(w) => {
            journal::with(|j| j.window_classes.insert(w.id.0, w.app_id.clone()));
            format!(
                "window-changed id={} class={}",
                window_address(w.id),
                token(&w.app_id)
            )
        }
        Event::WindowFocused(id) => format!(
            "window-focused id={}",
            id.map(window_address).unwrap_or_else(|| "none".to_string())
        ),
        Event::WorkspaceCreated(w) => {
            format!("workspace-created id={} name={}", w.id.0, token(&w.name))
        }
        Event::WorkspaceRemoved(id) => format!("workspace-removed id={}", id.0),
        Event::WorkspaceChanged(w) => {
            format!("workspace-changed id={} name={}", w.id.0, token(&w.name))
        }
        Event::WorkspaceActivated { output, workspace } => {
            format!("workspace-activated output={} id={}", output.0, workspace.0)
        }
        Event::ConfigReloaded => "config-reloaded".to_string(),
        Event::Submap(name) => format!("submap name={}", token(name)),
        Event::BindTriggered {
            keys,
            dispatcher,
            argument,
        } => format!(
            "bind keys={} dispatcher={} argument={}",
            token(keys),
            token(dispatcher),
            token(argument)
        ),
        Event::Custom { name, args } => {
            format!("custom name={} args={}", token(name), args.len())
        }
        Event::Exit => "exit".to_string(),
        other => format!("other {}", variant_name(&format!("{other:?}"))),
    };
    Some(format!("event {n} {details}"))
}

/// The JSON answer of a host query.
pub fn host_query(host: &dyn Host, query: &str) -> Result<Value, String> {
    let value = match query {
        "info" => {
            let info = host.info();
            json!({
                "contract": format!("{}.{}", info.contract.major, info.contract.minor),
                "version": info.version,
                "signature": info.instance_signature,
                "socket": info.wayland_socket,
            })
        }
        "outputs" => Value::Array(
            host.outputs()
                .iter()
                .map(|o| {
                    let (width, height) = o.mode.map(|m| (m.width, m.height)).unwrap_or((0, 0));
                    json!({
                        "id": o.id.0,
                        "name": o.name,
                        "enabled": o.enabled,
                        "x": o.position.x,
                        "y": o.position.y,
                        "width": width,
                        "height": height,
                        "active_workspace": o.active_workspace.map(|w| w.0),
                    })
                })
                .collect(),
        ),
        "windows" => Value::Array(
            host.windows()
                .iter()
                .map(|w| {
                    json!({
                        "address": window_address(w.id),
                        "class": w.app_id,
                        "title": w.title,
                        "pid": w.pid,
                        "workspace": w.workspace.0,
                        "output": w.output.map(|o| o.0),
                        "x": w.geometry.x,
                        "y": w.geometry.y,
                        "width": w.geometry.width,
                        "height": w.geometry.height,
                        "floating": w.floating,
                    })
                })
                .collect(),
        ),
        "workspaces" => Value::Array(
            host.workspaces()
                .iter()
                .map(|w| {
                    json!({
                        "id": w.id.0,
                        "name": w.name,
                        "output": w.output.map(|o| o.0),
                        "special": w.special,
                        "windows": w.windows,
                    })
                })
                .collect(),
        ),
        "cursor" => {
            let p = host.cursor_position();
            json!({ "x": p.x, "y": p.y })
        }
        "workspacerules" => Value::Array(
            host.workspace_rules()
                .iter()
                .map(|r| {
                    json!({
                        "selector": r.selector,
                        "monitor": r.monitor,
                        "enabled": r.enabled,
                        "default": r.default,
                        "persistent": r.persistent,
                        "layout": r.layout,
                        "gaps_in": r.gaps_in.map(gaps_json),
                        "gaps_out": r.gaps_out.map(gaps_json),
                        "border_size": r.border_size,
                        "border": r.border,
                        "rounding": r.rounding,
                        "decorate": r.decorate,
                        "shadow": r.shadow,
                        "default_name": r.default_name,
                        "on_created_empty": r.on_created_empty,
                    })
                })
                .collect(),
        ),
        other => {
            if let Some(name) = other.strip_prefix("option:") {
                host.option(name).map_or(Value::Null, |v| option_json(&v))
            } else if let Some(position) = other.strip_prefix("input-layer:") {
                let position = parse_position(position)?;
                json!({ "layer": desktop::layer_name(host.input_layer_at(position)) })
            } else {
                return Err(format!("unknown host query: {other}"));
            }
        }
    };
    Ok(value)
}

/// A global position written as `<x>,<y>` (logical pixels).
fn parse_position(text: &str) -> Result<Point, String> {
    let (x, y) = text
        .split_once(',')
        .ok_or_else(|| format!("expected <x>,<y>: {text}"))?;
    let number = |part: &str| {
        part.trim()
            .parse::<f64>()
            .map_err(|_| format!("invalid coordinate: {part}"))
    };
    Ok(Point {
        x: number(x)?,
        y: number(y)?,
    })
}

/// Gaps as `[top, right, bottom, left]`.
fn gaps_json(g: Gaps) -> Value {
    json!([g.top, g.right, g.bottom, g.left])
}

/// A colour as `0xAARRGGBB`.
fn color_json(c: Rgba) -> Value {
    json!(format!("0x{:08x}", c.to_argb()))
}

/// An option value as `{"type": ..., "value": ...}`.
fn option_json(value: &OptionValue) -> Value {
    let (kind, value) = match value {
        OptionValue::Int(v) => ("int", json!(v)),
        OptionValue::Float(v) => ("float", json!(v)),
        OptionValue::Bool(v) => ("bool", json!(v)),
        OptionValue::String(v) => ("str", json!(v)),
        OptionValue::Vec2(x, y) => ("vec2", json!([x, y])),
        OptionValue::Color(c) => ("color", color_json(*c)),
        OptionValue::Gradient(g) => (
            "gradient",
            json!({
                "colors": g.colors.iter().map(|c| color_json(*c)).collect::<Vec<_>>(),
                "angle": g.angle,
            }),
        ),
        OptionValue::Gaps(g) => ("gaps", gaps_json(*g)),
        OptionValue::Text(v) => ("text", json!(v)),
        other => ("other", json!(format!("{other:?}"))),
    };
    json!({ "type": kind, "value": value })
}

/// The overrides of a `testshell:overrides` argument (after the output id):
/// `clear` gives `None`.
fn parse_overrides(args: &[&str]) -> Result<Option<OutputOverrides>, String> {
    if args == ["clear"] {
        return Ok(None);
    }
    let [layout, gaps_in, gaps_out] = args else {
        return Err("expected <layout|-> <gaps in|-> <gaps out|-> or clear".to_string());
    };
    let gap = |text: &str| -> Result<Option<Gaps>, String> {
        if text == "-" {
            return Ok(None);
        }
        let v: i64 = text.parse().map_err(|_| format!("invalid gap: {text}"))?;
        Ok(Some(Gaps::uniform(v)))
    };
    let mut overrides = OutputOverrides::new();
    overrides.layout = (*layout != "-").then(|| (*layout).to_string());
    overrides.gaps_in = gap(gaps_in)?;
    overrides.gaps_out = gap(gaps_out)?;
    Ok(Some(overrides))
}

/// A dispatcher handler from a closure.
fn handler(f: impl Fn(&str) -> DispatchResult + 'static) -> DispatcherFn {
    Rc::new(f)
}

/// Registers the test shell's dispatchers for shell object `n`.
fn register_dispatchers(n: u32, host: &Rc<dyn Host>) {
    let handlers: Vec<(&str, DispatcherFn)> = vec![
        (
            "testshell:echo",
            handler(move |arg: &str| {
                journal::push(format!("dispatch {n} testshell:echo {arg}"));
                Ok(DispatchOutcome::new())
            }),
        ),
        (
            "testshell:fail",
            handler(move |arg: &str| {
                journal::push(format!("dispatch {n} testshell:fail {arg}"));
                Err(arg.to_string())
            }),
        ),
        (
            "testshell:panic",
            handler(move |arg: &str| {
                journal::push(format!("dispatch {n} testshell:panic {arg}"));
                panic!("the test shell was asked to panic: {arg}");
            }),
        ),
        (
            "testshell:consume-key",
            handler(move |arg: &str| {
                journal::push(format!("dispatch {n} testshell:consume-key {arg}"));
                let arg = arg.trim();
                if arg == "clear" {
                    journal::with(|j| j.consume_keys.clear());
                    return Ok(DispatchOutcome::new());
                }
                let keycode: u32 = arg.parse().map_err(|_| format!("invalid keycode: {arg}"))?;
                journal::with(|j| j.consume_keys.insert(keycode));
                Ok(DispatchOutcome::new())
            }),
        ),
        ("testshell:host", {
            let host = host.clone();
            handler(move |arg: &str| {
                journal::push(format!("dispatch {n} testshell:host {arg}"));
                let query = arg.trim();
                let value = host_query(host.as_ref(), query)?;
                journal::push(format!("host {n} {query} {value}"));
                Ok(DispatchOutcome::new())
            })
        }),
        ("testshell:overrides", {
            let host = host.clone();
            handler(move |arg: &str| {
                journal::push(format!("dispatch {n} testshell:overrides {arg}"));
                let words: Vec<&str> = arg.split_whitespace().collect();
                let (output, rest) = words
                    .split_first()
                    .ok_or_else(|| "expected an output id".to_string())?;
                let output: i64 = output
                    .parse()
                    .map_err(|_| format!("invalid output id: {output}"))?;
                let overrides = parse_overrides(rest)?;
                let result = host.set_output_overrides(OutputId(output), overrides);
                let text = match &result {
                    Ok(()) => "ok".to_string(),
                    Err(e) => token(&e.to_string()),
                };
                journal::push(format!("host {n} overrides {output} -> {text}"));
                result
                    .map(|()| DispatchOutcome::new())
                    .map_err(|e| e.to_string())
            })
        }),
        ("testshell:animate", {
            let host = host.clone();
            handler(move |arg: &str| {
                journal::push(format!("dispatch {n} testshell:animate {arg}"));
                let millis: u64 = arg
                    .trim()
                    .parse()
                    .map_err(|_| format!("invalid duration in milliseconds: {}", arg.trim()))?;
                journal::with(|j| {
                    j.animation_renders.clear();
                    j.animate_until = Some(Instant::now() + Duration::from_millis(millis));
                });
                // The first frame: every render after it asks for the next.
                for output in host.outputs().iter().filter(|o| o.enabled) {
                    host.schedule_frame(output.id).map_err(|e| e.to_string())?;
                }
                Ok(DispatchOutcome::new())
            })
        }),
        ("testshell:dispatch", {
            let host = host.clone();
            handler(move |arg: &str| {
                journal::push(format!("dispatch {n} testshell:dispatch {arg}"));
                let (name, argument) = arg.trim().split_once(' ').unwrap_or((arg.trim(), ""));
                let result = host.dispatch(name, argument);
                let text = match &result {
                    Ok(_) => "ok".to_string(),
                    Err(e) => token(e),
                };
                journal::push(format!(
                    "host {n} dispatch {} {} -> {text}",
                    token(name),
                    token(argument)
                ));
                result.map(|_| DispatchOutcome::new())
            })
        }),
    ];
    for (name, handler) in handlers {
        if let Err(e) = host.register_dispatcher(name, handler) {
            journal::push(format!(
                "dispatcher-error {n} {name} {}",
                token(&e.to_string())
            ));
        }
    }
}

/// The answer for a decision.
fn disposition(consume: bool) -> InputDisposition {
    if consume {
        InputDisposition::Consume
    } else {
        InputDisposition::Pass
    }
}

impl TestShell {
    /// The cursor position in global logical coordinates.
    fn cursor(&self) -> Point {
        self.host
            .as_ref()
            .map(|host| host.cursor_position())
            .unwrap_or_default()
    }

    /// What the shell does with an event at `position` (global logical
    /// coordinates): see [`desktop::decide`].
    fn decide(&self, position: Point) -> desktop::Decision {
        match &self.host {
            Some(host) => desktop::decide(host.as_ref(), &self.committed, position),
            None => desktop::Decision {
                floor: None,
                element: None,
            },
        }
    }

    /// The commit of the shell's elements on `output` when the output's size
    /// differs from the one they were committed for (or they were never
    /// committed); `None` while they are up to date.
    fn commit_for(&mut self, output: OutputId) -> Option<SceneCommit> {
        let info = self.host.as_ref()?.output(output)?;
        let size = info.logical_size;
        if self
            .committed
            .get(&output.0)
            .is_some_and(|committed| committed.size == size)
        {
            return None;
        }
        let elements = desktop::elements(output, size);
        journal::with(|j| j.scenes += 1);
        journal::push(format!(
            "scene {} output={} width={} height={}",
            self.id, output.0, size.width, size.height
        ));
        self.committed.insert(
            output.0,
            Committed {
                size,
                elements: elements.clone(),
            },
        );
        Some(SceneCommit::new(output, elements))
    }
}

impl Shell for TestShell {
    fn registration(&self) -> Registration {
        let mut registration = Registration::new(SHELL_NAME);
        registration.features.window_effects = true;
        // The shell is called for every frame (it draws nothing), so that
        // presented frames are reported to it.
        registration.features.scene = true;
        registration.restart_policy = Some(RestartPolicy::new(MAX_RESTARTS, RESTART_WINDOW));
        registration
    }

    fn registered(&mut self, host: Rc<dyn Host>, snapshot: Snapshot) {
        let n = self.id;
        journal::with(|j| {
            j.registered += 1;
            for w in &snapshot.windows {
                j.window_classes.insert(w.id.0, w.app_id.clone());
            }
        });
        let contract = self.registration().contract;
        journal::push(format!(
            "registered {n} name={SHELL_NAME} contract={}.{} host_contract={}.{} restarts={} outputs={} windows={} workspaces={} signature={}",
            contract.major,
            contract.minor,
            snapshot.host.contract.major,
            snapshot.host.contract.minor,
            snapshot.restarts,
            list(snapshot.outputs.iter().map(|o| token(&o.name))),
            list(snapshot.windows.iter().map(|w| token(&w.app_id))),
            list(snapshot.workspaces.iter().map(|w| w.id.0.to_string())),
            token(&snapshot.host.instance_signature),
        ));
        register_dispatchers(n, &host);
        self.host = Some(host);
    }

    fn event(&mut self, event: &Event) {
        if let Some(line) = event_line(self.id, event) {
            journal::push(line);
        }
    }

    fn input(&mut self, event: &InputEvent) -> InputDisposition {
        let n = self.id;
        match event {
            InputEvent::Key { keycode, state, .. } => {
                let consume = journal::consumes(*keycode);
                let state = match state {
                    KeyState::Pressed => "pressed",
                    _ => "released",
                };
                let answer = if consume { "consumed" } else { "passed" };
                journal::push(format!("input {n} key {keycode} {state} {answer}"));
                if consume {
                    InputDisposition::Consume
                } else {
                    InputDisposition::Pass
                }
            }
            InputEvent::PointerButton { button, state, .. } => {
                let state = match state {
                    ButtonState::Pressed => "pressed",
                    _ => "released",
                };
                // A button has no position of its own: it is the cursor's.
                let decision = self.decide(self.cursor());
                let answer = if decision.consumes() {
                    "consumed"
                } else {
                    "passed"
                };
                let element = decision
                    .element
                    .map(|kind| format!(" element={}", kind.name()))
                    .unwrap_or_default();
                journal::push(format!(
                    "input {n} button {button} {state} {answer} floor={}{element}",
                    desktop::layer_name(decision.floor)
                ));
                disposition(decision.consumes())
            }
            InputEvent::PointerMotion { position, .. }
            | InputEvent::TouchDown { position, .. }
            | InputEvent::TouchMotion { position, .. }
            | InputEvent::TabletToolProximity { position, .. }
            | InputEvent::TabletToolAxis { position, .. } => {
                disposition(self.decide(*position).consumes())
            }
            InputEvent::PointerAxis { .. }
            | InputEvent::TabletToolTip { .. }
            | InputEvent::TabletToolButton { .. } => {
                disposition(self.decide(self.cursor()).consumes())
            }
            _ => InputDisposition::Pass,
        }
    }

    fn render(&mut self, frame: &FrameContext) -> RenderOutcome {
        let animating = journal::with(|j| {
            j.rendered += 1;
            j.last_frame = frame.sequence;
            match j.animate_until {
                Some(until) if Instant::now() < until => {
                    *j.animation_renders.entry(frame.output.0).or_default() += 1;
                    true
                }
                _ => false,
            }
        });
        let mut outcome = RenderOutcome::default();
        outcome.commit = self.commit_for(frame.output);
        outcome.needs_frame = animating;
        outcome
    }

    fn window_effect(&mut self, effect: &WindowEffect) -> EffectDecision {
        let kind = match effect.kind {
            WindowEffectKind::Map => "map".to_string(),
            WindowEffectKind::Unmap => "unmap".to_string(),
            WindowEffectKind::WorkspaceSwitch { from, to } => {
                format!("workspace-switch from={} to={}", from.0, to.0)
            }
            other => variant_name(&format!("{other:?}")).to_lowercase(),
        };
        journal::push(format!(
            "effect {} {kind} windows={}",
            self.id,
            list(effect.windows.iter().map(|w| window_address(*w)))
        ));
        EffectDecision::Default
    }

    fn unregistering(&mut self) {
        journal::push(format!("unregistering {}", self.id));
    }
}

impl Drop for TestShell {
    fn drop(&mut self) {
        journal::push(format!("dropped {}", self.id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_parse() {
        let p = parse_position("960,24").expect("a position");
        assert_eq!((p.x, p.y), (960.0, 24.0));
        let p = parse_position("-5.5, 10").expect("a position with a space");
        assert_eq!((p.x, p.y), (-5.5, 10.0));
    }

    #[test]
    fn bad_positions_are_refused() {
        assert!(parse_position("960").is_err());
        assert!(parse_position("a,b").is_err());
        assert!(parse_position("1,2,3").is_err());
    }
}
