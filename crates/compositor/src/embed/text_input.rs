// HyperWM (fleet Desktop, docs/DESKTOP.md section
// 4.12): the focused text field for the embedded shell's on-screen keyboard
// (hyperwm-embed's text input), from text-input-unstable-v3 and
// text-input-unstable-v1. The shell writes into the field in process as an
// input method would: preedit, commit and surrounding deletion go to the
// text input as the text input handling sends what an input-method-v2
// client committed (v3 followed by `done`, v1 with the serial of its last
// `commit_state`).
//
// Owner (fleet Desktop): unit embed-desktop; docs/DESKTOP.md.
//
// The focused text field is an enabled text-input-v3 object of the client
// that has the keyboard focus (a v3 text input enters the keyboard focus's
// surface, which follows the surface `input.keyboard.focus` names), or an
// active text-input-v1 object activated on the surface that has the keyboard
// focus. Text inputs are
// followed from their creation (when the protocols create a text input) while a shell
// is embedded; their enable, disable, commit, reset and destruction and
// keyboard focus changes report `Event::TextInputChanged`.
//
// A v1 text input's content type is the one the v1 object stored (its pending
// content type), read with text-input-v3's numbering as the input method
// receives it; the purpose is derived from the hint.

use hyperwm_embed::Event;
use hyperwm_embed::geometry::Rect;
use hyperwm_embed::text_input::{
    ContentHints, ContentPurpose, Preedit, SurroundingText, TextInputState,
};
use hyperwm_protocols::text_input_unstable_v1::ZwpTextInputV1PreeditStyle;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Mut, Sp, Wp, make_shared};
use hyperwm_utils::signal::ListenerHandle;

use crate::desktop::state::focus_state::focus_state;
use crate::desktop::view::window::window::Window;
use crate::desktop::view::wl_surface::WlSurface;
use crate::embed::events;
use crate::embed::model::{output_id, window_id};
use crate::embed::registration::G_EMBED_MANAGER;
use crate::event::event_bus::bus;
use crate::managers::seat_manager::G_SEAT_MANAGER;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::text_input_v1::{PROTO_TEXT_INPUT_V1, TextInputV1};
use crate::protocols::text_input_v3::{PROTO_TEXT_INPUT_V3, TextInputV3};
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker as _;

/// The surface a v1 text input's last `activate` named.
#[derive(Default)]
struct Activated {
    surface: Mut<Wp<WlSurfaceResource>>,
}

impl hyperwm_utils::memory::Object for Activated {}
hyperwm_utils::impl_castable!(Activated);

/// A followed text input of either protocol.
#[derive(Clone)]
enum Input {
    V3(Wp<TextInputV3>),
    V1(Wp<TextInputV1>, Sp<Activated>),
}

impl Input {
    fn valid(&self) -> bool {
        match self {
            Input::V3(ti) => ti.valid(),
            Input::V1(ti, _) => ti.valid(),
        }
    }
}

/// A followed text input and its listeners.
struct Followed {
    input: Input,
    _listeners: Vec<ListenerHandle>,
}

/// The text inputs followed for the shell.
#[derive(Default)]
pub struct ShellTextInputs {
    /// The new-text-input signals of both protocols and the keyboard focus.
    listeners: Mut<Vec<ListenerHandle>>,
    /// Each text input.
    inputs: Mut<Vec<Followed>>,
    /// The state last reported.
    reported: Mut<Option<Option<TextInputState>>>,
    /// The surface the keyboard focus went to last (`input.keyboard.focus`,
    /// as the input method relay follows it).
    focus: Mut<Wp<WlSurfaceResource>>,
}

/// Starts following text inputs (at the shell's first registration).
pub(crate) fn install() {
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return;
    };
    // The keyboard focus as it is now: the seat's, or without a seat
    // keyboard the focus state's surface (the raw surface focus records it
    // either way).
    let seat_focus = G_SEAT_MANAGER
        .try_pin()
        .map(|seat| seat.state.borrow().keyboard_focus.lock())
        .unwrap_or_default();
    let current = if seat_focus.valid() {
        seat_focus
    } else {
        focus_state().surface()
    };
    mgr.text_inputs.focus.set(current.downgrade());
    let mut listeners =
        vec![
            bus()
                .events
                .input
                .keyboard
                .focus
                .listen(|surface: &Sp<WlSurfaceResource>| {
                    if let Some(mgr) = G_EMBED_MANAGER.try_pin() {
                        mgr.text_inputs.focus.set(surface.downgrade());
                    }
                    changed();
                }),
        ];
    if let Some(proto) = PROTO_TEXT_INPUT_V3.try_pin() {
        listeners.push(
            proto
                .events
                .new_text_input
                .listen(|ti: &Wp<TextInputV3>| follow_v3(ti.clone())),
        );
    }
    if let Some(proto) = PROTO_TEXT_INPUT_V1.try_pin() {
        listeners.push(
            proto
                .events
                .new_text_input
                .listen(|ti: &Wp<TextInputV1>| follow_v1(ti.clone())),
        );
    }
    let old = mgr.text_inputs.listeners.replace(listeners);
    drop(mgr);
    drop(old);
    // A client that has the keyboard focus already gets its text inputs'
    // `enter` now: without an input method the relay sent none, and clients
    // enable a text input only after its `enter`.
    if let Some(im) = crate::managers::input::input_manager::G_INPUT_MANAGER.try_pin() {
        im.relay.on_keyboard_focus(current);
    }
}

/// Whether a shell is embedded. The shell takes text input as an input
/// method would (its on-screen keyboard), so the text inputs follow the
/// keyboard focus (`enter` and `leave`) also without an input-method-v2
/// client while a shell is embedded.
pub(crate) fn shell_follows_text_input() -> bool {
    G_EMBED_MANAGER.try_pin().is_some()
}

/// Stops following them (the embedding shuts down).
pub(crate) fn remove() {
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return;
    };
    let listeners = mgr.text_inputs.listeners.take();
    let inputs = mgr.text_inputs.inputs.take();
    drop(mgr);
    drop(listeners);
    drop(inputs);
}

/// Files a followed text input.
fn push(input: Input, listeners: Vec<ListenerHandle>) {
    if let Some(mgr) = G_EMBED_MANAGER.try_pin() {
        mgr.text_inputs
            .inputs
            .borrow_mut()
            .retain(|f| f.input.valid());
        mgr.text_inputs.inputs.push(Followed {
            input,
            _listeners: listeners,
        });
    }
}

/// Follows a new text-input-v3 object.
fn follow_v3(input: Wp<TextInputV3>) {
    let Some(ti) = input.try_pin() else {
        return;
    };
    let listeners = vec![
        ti.events.enable.listen(|_| changed()),
        ti.events.disable.listen(|_| changed()),
        ti.events.on_commit.listen(|_| changed()),
        ti.events.reset.listen(|_| changed()),
        ti.events.destroy.listen(|_| changed()),
    ];
    drop(ti);
    push(Input::V3(input), listeners);
}

/// Follows a new text-input-v1 object.
fn follow_v1(input: Wp<TextInputV1>) {
    let Some(ti) = input.try_pin() else {
        return;
    };
    let activated = make_shared(Activated::default());
    let on_enable = activated.downgrade();
    let on_disable = activated.downgrade();
    let listeners = vec![
        ti.events
            .enable
            .listen(move |surface: &Sp<WlSurfaceResource>| {
                if let Some(a) = on_enable.try_pin() {
                    a.surface.set(surface.downgrade());
                }
                changed();
            }),
        ti.events.disable.listen(move |_| {
            if let Some(a) = on_disable.try_pin() {
                a.surface.set(Wp::default());
            }
            changed();
        }),
        ti.events.on_commit.listen(|_| changed()),
        ti.events.reset.listen(|_| changed()),
        ti.events.destroy.listen(|_| changed()),
    ];
    drop(ti);
    push(Input::V1(input, activated), listeners);
}

/// The surface that has the keyboard focus, as the last
/// `input.keyboard.focus` named it; none while a shell element has the
/// keyboard focus (the shell's own text field then).
fn keyboard_focus() -> Sp<WlSurfaceResource> {
    if crate::embed::input::shell_keyboard_focus().is_some() {
        return Sp::null();
    }
    G_EMBED_MANAGER
        .try_pin()
        .map(|mgr| mgr.text_inputs.focus.borrow().lock())
        .unwrap_or_default()
}

/// The focused text field's text input.
enum Focused {
    V3(Sp<TextInputV3>),
    V1(Sp<TextInputV1>),
}

/// The focused text field: a v3 text input enabled by the client that has
/// the keyboard focus, else a v1 text input active on the focused surface.
fn focused() -> Option<Focused> {
    let focus = keyboard_focus();
    let focus_client = focus.try_deref().and_then(|s| s.client())?;
    let inputs: Vec<Input> = G_EMBED_MANAGER
        .try_pin()
        .map(|mgr| {
            mgr.text_inputs
                .inputs
                .borrow()
                .iter()
                .map(|f| f.input.clone())
                .collect()
        })
        .unwrap_or_default();
    let mut v1 = None;
    for input in inputs {
        match input {
            Input::V3(ti) => {
                let ti = ti.lock();
                if ti.try_deref().is_some_and(|t| {
                    t.current.borrow().enabled.value
                        && t.client().is_some_and(|c| c == focus_client)
                }) {
                    return Some(Focused::V3(ti));
                }
            }
            Input::V1(ti, activated) => {
                let ti = ti.lock();
                if v1.is_none()
                    && ti.try_deref().is_some_and(|t| {
                        t.active.get() && activated.surface.borrow().lock() == focus
                    })
                {
                    v1 = Some(Focused::V1(ti));
                }
            }
        }
    }
    v1
}

/// The focused text field's state, `None` while no text field has the
/// focus.
pub fn text_input_state() -> Option<TextInputState> {
    let focused = focused()?;
    let focus = keyboard_focus();

    let mut state = TextInputState::default();
    let wl_surface = WlSurface::from_resource(focus.clone());
    let view = wl_surface.try_deref().map(|s| s.view()).unwrap_or_default();
    let window = Window::from_view(&view);
    state.window = window.valid().then(|| window_id(&window));

    // The cursor rectangle in surface-local coordinates, when the text
    // input has one (v1 always, v3 once
    // it set one).
    let cursor: Option<CBox> = match &focused {
        Focused::V3(t) => {
            let current = t.current.borrow();
            state.purpose = purpose(current.content_type.purpose.0);
            state.hints = ContentHints(current.content_type.hint.0);
            if current.surrounding.updated || !current.surrounding.text.is_empty() {
                let mut surrounding = SurroundingText::default();
                surrounding.text = current.surrounding.text.clone();
                surrounding.cursor = current.surrounding.cursor;
                surrounding.anchor = current.surrounding.anchor;
                state.surrounding = Some(surrounding);
            }
            let b = current.box_.cursor_box;
            (current.box_.updated || b.w > 0.0 || b.h > 0.0).then_some(b)
        }
        Focused::V1(t) => {
            let content = t.pending_content_type.borrow();
            if content.is_pending {
                state.purpose = purpose(content.purpose);
                state.hints = ContentHints(content.hint);
            }
            let surrounding_text = t.pending_surrounding.borrow();
            if surrounding_text.is_pending {
                let mut surrounding = SurroundingText::default();
                surrounding.text = surrounding_text.text.clone();
                surrounding.cursor = surrounding_text.cursor;
                surrounding.anchor = surrounding_text.anchor;
                state.surrounding = Some(surrounding);
            }
            Some(t.cursor_rectangle.get())
        }
    };

    let surface_box = wl_surface
        .try_deref()
        .and_then(|s| s.get_surface_box_global());
    if let Some(surface_box) = surface_box {
        if let Some(cursor) = cursor {
            state.cursor_rect = Some(Rect {
                x: surface_box.x + cursor.x,
                y: surface_box.y + cursor.y,
                width: cursor.w,
                height: cursor.h,
            });
        }
        let at = state
            .cursor_rect
            .map_or(surface_box.middle(), |r| Vector2D::new(r.x, r.y));
        let monitor = monitor_state().query().vec(at).run();
        state.output = monitor.valid().then(|| output_id(&monitor));
    }
    if state.output.is_none()
        && let Some(w) = window.try_deref()
    {
        let monitor = w.monitor.get().lock();
        state.output = monitor.valid().then(|| output_id(&monitor));
    }
    Some(state)
}

/// `zwp_text_input_v3.content_purpose` as the contract's purpose.
fn purpose(value: u32) -> ContentPurpose {
    match value {
        1 => ContentPurpose::Alpha,
        2 => ContentPurpose::Digits,
        3 => ContentPurpose::Number,
        4 => ContentPurpose::Phone,
        5 => ContentPurpose::Url,
        6 => ContentPurpose::Email,
        7 => ContentPurpose::Name,
        8 => ContentPurpose::Password,
        9 => ContentPurpose::Pin,
        10 => ContentPurpose::Date,
        11 => ContentPurpose::Time,
        12 => ContentPurpose::Datetime,
        13 => ContentPurpose::Terminal,
        _ => ContentPurpose::Normal,
    }
}

/// Something about the text inputs or the keyboard focus changed: a changed
/// state is reported.
pub(crate) fn changed() {
    let state = text_input_state();
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return;
    };
    if mgr.text_inputs.reported.borrow().as_ref() == Some(&state) {
        return;
    }
    mgr.text_inputs.reported.set(Some(state.clone()));
    drop(mgr);
    events::forward(Event::TextInputChanged(state));
}

/// A new shell gets the focused text field in its snapshot: changes from
/// it on are reported.
pub(crate) fn mark_reported() {
    let state = text_input_state();
    if let Some(mgr) = G_EMBED_MANAGER.try_pin() {
        mgr.text_inputs.reported.set(Some(state));
    }
}

/// Forgets what was reported (a new shell gets its snapshot instead).
pub(crate) fn reset_reported() {
    if let Some(mgr) = G_EMBED_MANAGER.try_pin() {
        mgr.text_inputs.reported.set(None);
    }
}

/// Commits `text` to the focused text field (as the committed string of an
/// input-method update); false while no text field has the focus.
pub(crate) fn commit(text: &str) -> bool {
    match focused() {
        Some(Focused::V3(t)) => {
            t.commit_string(text);
            t.send_done();
            true
        }
        Some(Focused::V1(t)) => {
            t.commit_string(t.serial.get(), text);
            true
        }
        None => false,
    }
}

/// Sets the focused text field's preedit (`None`: no preedit), as an
/// input-method update does for a committed or an absent preedit string.
pub(crate) fn preedit(preedit: Option<&Preedit>) -> bool {
    match focused() {
        Some(Focused::V3(t)) => {
            match preedit {
                Some(p) => t.preedit_string(&p.text, p.cursor_begin, p.cursor_end),
                // No preedit: an empty one with the cursor hidden.
                None => t.preedit_string("", -1, -1),
            }
            t.send_done();
            true
        }
        Some(Focused::V1(t)) => {
            let serial = t.serial.get();
            match preedit {
                Some(p) => {
                    t.preedit_cursor(p.cursor_begin);
                    t.preedit_styling(
                        0,
                        p.text.len() as u32,
                        ZwpTextInputV1PreeditStyle::HIGHLIGHT,
                    );
                    t.preedit_string(serial, &p.text, "");
                }
                None => {
                    t.preedit_cursor(0);
                    t.preedit_styling(0, 0, ZwpTextInputV1PreeditStyle::HIGHLIGHT);
                    t.preedit_string(serial, "", "");
                }
            }
            true
        }
        None => false,
    }
}

/// Deletes `before` bytes before and `after` bytes after the cursor of the
/// focused text field.
pub(crate) fn delete_surrounding(before: u32, after: u32) -> bool {
    match focused() {
        Some(Focused::V3(t)) => {
            t.delete_surrounding_text(before, after);
            t.send_done();
            true
        }
        Some(Focused::V1(t)) => {
            // index = preedit length - before (no preedit in this request,
            // wrapping as an unsigned size), length = after + before.
            t.delete_surrounding_text(
                0u64.wrapping_sub(u64::from(before)) as i32,
                after.wrapping_add(before),
            );
            // text-input v1 carries out delete_surrounding_text with the next
            // commit_string: an empty one deletes now, around the cursor the
            // request meant, not with the next character at a moved cursor.
            t.commit_string(t.serial.get(), "");
            true
        }
        None => false,
    }
}
