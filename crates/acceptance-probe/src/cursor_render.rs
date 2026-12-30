// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Cursor rendering probes, on an Xcursor theme fixture.
//
// The fixture is a theme the test installed in the private home directory
// (cursors/default with a 24 pixel red image and a 32 pixel green image, the
// nominal sizes 24 and 32). HyperWM picks the image once for all outputs: the
// theme is loaded for the cursor size times the ceiling of the highest output
// scale and the image is drawn at each output's own scale. So a fixture on
// outputs of scale 1 only draws the 24 pixel red image, and the 32 pixel
// green one as soon as an output of scale 1.25 exists.
//
//   start_cursor_fixture <theme>   switches to the theme, parks the pointer
//                                  at (5798, 100) and installs the "default"
//                                  shape
//   cursor_fixture_image <what>    default: installs the "default" shape;
//                                  reset: clears the cursor image; surface:
//                                  a null client cursor surface; refresh: an
//                                  animation tick and a theme refresh
//   arm_cursor_render <monitor> <pixels>
//                                  at the start of the monitor's next frame,
//                                  the cursor is rendered into a pass of its
//                                  own: pixels 0 means the cleared cursor
//                                  keeps no image and queues nothing; 24 or
//                                  32 means exactly one texture element is
//                                  queued and the installed image has that
//                                  native size, the scale of the highest
//                                  output scale's ceiling, and only the
//                                  fixture's colour (red for 24, green for
//                                  32), every pixel
//   check_cursor_render            the verdict ("Cursor render pending"
//                                  until the frame ran)
//   restore_cursor_fixture         theme, shape and pointer position back
//
// The element's box is private to the pass element, so the position of the
// cursor on the output is checked from what is drawn: when the render check
// of an image (24 or 32) has passed, `check_cursor_render` also draws the
// cursor into a private framebuffer of the monitor with the renderer's own
// software cursor path and reads the pixels back. Every pixel inside the box
// the pointer position, the image's hotspot and size and the output scale
// give must have the fixture's colour, and the pixels in a one pixel margin
// around that box must be transparent.

use std::cell::RefCell;

use hyperwm_compositor::desktop::desktop_types::{MonitorSp, MonitorWp};
use hyperwm_compositor::event::event_bus::{RenderStageEvent, bus};
use hyperwm_compositor::helpers::time::time::steady_now;
use hyperwm_compositor::pointer::cursor::cursor_manager::mgr as cursor_mgr;
use hyperwm_compositor::pointer::pointer_manager::mgr as pointer_mgr;
use hyperwm_compositor::render::pass::pass::RenderPass;
use hyperwm_compositor::render::renderer::{G_RENDERER, Renderer};
use hyperwm_compositor::shared_defs::RenderStage;
use hyperwm_compositor::state::monitor_state::monitor_state;
use hyperwm_compositor::state::monitor_state_tracker::IMonitorStateTracker;
use hyperwm_utils::math::{Region, Vector2D};
use hyperwm_utils::memory::{Sp, Up, make_unique};
use hyperwm_utils::signal::ListenerHandle;

use crate::offscreen::render_offscreen;
use crate::render::require_render;
use crate::{Args, Reply, ok};

/// Where the fixture parks the pointer: it straddles two neighbouring
/// outputs at x 5000 (800 wide) and x 5800.
const PARKED: Vector2D = Vector2D {
    x: 5798.0,
    y: 100.0,
};

/// What the fixture replaced.
struct Fixture {
    theme: String,
    name: String,
    size: i32,
    position: Vector2D,
}

/// An armed render probe.
struct Recording {
    complete: bool,
    result: Reply,
    monitor: MonitorWp,
    pixels: i32,
    /// The verdict of the position check, once it ran.
    position: Option<Reply>,
    _listener: ListenerHandle,
}

thread_local! {
    static FIXTURE: RefCell<Option<Fixture>> = const { RefCell::new(None) };
    static RECORDING: RefCell<Option<Recording>> = const { RefCell::new(None) };
}

fn restore() {
    RECORDING.with(|r| *r.borrow_mut() = None);
    let Some(old) = FIXTURE.with(|f| f.borrow_mut().take()) else {
        return;
    };
    let cursor = cursor_mgr().pin();
    cursor.change_theme(&old.theme, old.size);
    cursor.set_cursor_from_name(&old.name);
    pointer_mgr().pin().warp_to(old.position);
}

/// `start_cursor_fixture <theme>`.
pub fn start(args: &Args) -> Reply {
    require_render()?;
    let theme = args.str(0)?;
    if FIXTURE.with(|f| f.borrow().is_some()) {
        return Err("Cursor fixture already active".to_string());
    }
    let cursor = cursor_mgr().pin();
    let pointer = pointer_mgr().pin();
    let old = Fixture {
        theme: cursor.theme(),
        name: "default".to_string(),
        size: cursor.size(),
        position: pointer.untransformed_position(),
    };
    FIXTURE.with(|f| *f.borrow_mut() = Some(old));
    cursor.change_theme(theme, 24);
    // The theme must have loaded: the fixture's shape is not the fallback.
    let shape = cursor.xcursor().get_shape("default", 24, 1.0);
    if !shape.valid() || shape.images.is_empty() {
        restore();
        return Err("Failed to load the cursor fixture theme".to_string());
    }
    // Straddle both outputs without client input changing the named image.
    pointer.warp_to(PARKED);
    cursor.set_cursor_from_name("default");
    ok()
}

/// `restore_cursor_fixture`.
pub fn restore_command(_args: &Args) -> Reply {
    require_render()?;
    restore();
    ok()
}

/// `cursor_fixture_image <default|reset|surface|refresh>`.
pub fn image(args: &Args) -> Reply {
    require_render()?;
    if FIXTURE.with(|f| f.borrow().is_none()) {
        return Err("Cursor fixture is not active".to_string());
    }
    let cursor = cursor_mgr().pin();
    let pointer = pointer_mgr().pin();
    match args.str(0)? {
        "default" => cursor.set_cursor_from_name("default"),
        "reset" => pointer.reset_cursor_image(true),
        "surface" => pointer.set_cursor_surface(Sp::null(), Vector2D::default()),
        "refresh" => {
            cursor.tick_animated_cursor();
            cursor.update_theme();
            cursor.tick_animated_cursor();
        }
        _ => return Err("Unknown cursor fixture action".to_string()),
    }
    ok()
}

/// The ARGB colour every pixel of the fixture image of `pixels` has.
fn fixture_colour(pixels: i32) -> u32 {
    if pixels == 24 {
        0xFFFF_0000
    } else {
        0xFF00_FF00
    }
}

/// The cursor is rendered for `monitor` into a pass of its own and checked
/// against `pixels` (see the header).
fn probe(monitor: &MonitorSp, pixels: i32) -> Reply {
    let renderer = G_RENDERER
        .try_pin()
        .ok_or_else(|| "The renderer does not exist".to_string())?;
    let ctx = &renderer.context;
    let pass: Up<RenderPass> = make_unique(RenderPass::default());
    let pointer = pointer_mgr().pin();
    {
        let _redirect = Renderer::redirect_pass(ctx, pass.downgrade());
        let size = monitor.transformed_size.get();
        let mut damage =
            Region::from_box(&hyperwm_utils::math::CBox::new(0.0, 0.0, size.x, size.y));
        // The forced screencopy path queues the same texture whatever the
        // hardware support, and leaves the normal software-rendered
        // bookkeeping untouched.
        pointer.render_software_cursors_for(
            monitor.clone(),
            &steady_now(),
            &mut damage,
            None,
            true,
            true,
        );
    }
    let image = pointer.current_cursor_image();
    if pixels == 0 {
        if !pass.empty()
            || image.p_buffer.valid()
            || pointer.current_cursor_surface().valid()
            || !pointer.cursor_images().is_empty()
            || image.buffer_tex.valid()
        {
            return Err("Cleared cursor retained an image or queued a texture".to_string());
        }
        return ok();
    }
    if !pass.single() {
        return Err("Expected exactly one cursor texture pass element".to_string());
    }
    pass.remove_all_of_type("TexPassElement");
    if !pass.empty() {
        return Err("Expected the cursor element to be a texture element".to_string());
    }

    // The image is chosen for the highest output scale (its ceiling).
    let highest = monitor_state()
        .monitors()
        .iter()
        .map(|m| m.scale.get())
        .fold(1.0f32, f32::max);
    let size = Vector2D::new(f64::from(pixels), f64::from(pixels));
    if image.size != size || image.scale != highest.ceil() {
        return Err(format!(
            "{}: expected a {pixels}px image at scale {}, got image {}x{} at scale {}",
            monitor.name.get(),
            highest.ceil(),
            image.size.x,
            image.size.y,
            image.scale
        ));
    }
    if !image.p_buffer.valid() {
        return Err("Cursor image has no buffer".to_string());
    }
    // Every pixel: matching dimensions alone cannot disguise the wrong theme
    // or a resample. ARGB32, native endian.
    let (data, _format, stride) = image.p_buffer.begin_data_ptr(0);
    let length = pixels as usize * stride;
    if data.is_null() || stride != pixels as usize * 4 {
        image.p_buffer.end_data_ptr();
        return Err("Cursor image has no complete CPU data copy".to_string());
    }
    // SAFETY: the buffer owns `stride * height` bytes and stays alive through
    // `image` while the slice is read.
    let bytes = unsafe { std::slice::from_raw_parts(data, length) };
    let expected = fixture_colour(pixels);
    for chunk in bytes.as_chunks::<4>().0 {
        let pixel = u32::from_ne_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        if pixel != expected {
            image.p_buffer.end_data_ptr();
            return Err(format!(
                "{}: unexpected cursor pixel {pixel:#x}, expected {expected:#x}",
                monitor.name.get()
            ));
        }
    }
    image.p_buffer.end_data_ptr();
    ok()
}

/// `arm_cursor_render <monitor> <pixels>`.
pub fn arm(args: &Args) -> Reply {
    require_render()?;
    let name = args.str(0)?;
    let pixels: i32 = args.num(1)?;
    RECORDING.with(|r| *r.borrow_mut() = None);
    let monitor = monitor_state().query().name(name).run();
    if FIXTURE.with(|f| f.borrow().is_none())
        || !monitor.valid()
        || !monitor.enabled.get()
        || !matches!(pixels, 0 | 24 | 32)
    {
        return Err("Invalid cursor probe fixture, monitor or size".to_string());
    }
    let target = monitor.downgrade();
    let listener = bus()
        .events
        .render
        .stage
        .listen(move |event: &RenderStageEvent| {
            if event.stage != RenderStage::Begin || !event.context {
                return;
            }
            let pending = RECORDING.with(|r| r.borrow().as_ref().is_some_and(|r| !r.complete));
            if !pending || target.expired() || event.monitor != target.lock() {
                return;
            }
            RECORDING.with(|r| {
                if let Some(r) = r.borrow_mut().as_mut() {
                    r.complete = true;
                }
            });
            let result = probe(&event.monitor, pixels);
            RECORDING.with(|r| {
                if let Some(r) = r.borrow_mut().as_mut() {
                    r.result = result;
                }
            });
        });
    RECORDING.with(|r| {
        *r.borrow_mut() = Some(Recording {
            complete: false,
            result: ok(),
            monitor: monitor.downgrade(),
            pixels,
            position: None,
            _listener: listener,
        })
    });
    let size = monitor.transformed_size.get();
    monitor.add_damage_box(&hyperwm_utils::math::CBox::new(0.0, 0.0, size.x, size.y));
    monitor.schedule_frame();
    ok()
}

/// `check_cursor_render`.
pub fn check(_args: &Args) -> Reply {
    require_render()?;
    let (result, monitor, pixels, position) = RECORDING.with(|r| match r.borrow().as_ref() {
        None => Err("Cursor render probe is not armed".to_string()),
        Some(r) if !r.complete => Err("Cursor render pending".to_string()),
        Some(r) => Ok((
            r.result.clone(),
            r.monitor.lock(),
            r.pixels,
            r.position.clone(),
        )),
    })?;
    result?;
    if pixels == 0 {
        return ok();
    }

    match position {
        Some(verdict) => verdict,
        None => {
            let verdict = if monitor.valid() {
                position_probe(&monitor, pixels)
            } else {
                Err("The probed monitor is gone".to_string())
            };
            RECORDING.with(|r| {
                if let Some(r) = r.borrow_mut().as_mut() {
                    r.position = Some(verdict.clone());
                }
            });
            verdict
        }
    }
}

/// Draws the cursor of `monitor` offscreen and checks where it landed (see
/// the header).
fn position_probe(monitor: &MonitorSp, pixels: i32) -> Reply {
    let pointer = pointer_mgr().pin();
    let image = pointer.current_cursor_image();
    // The box in output pixels, rounded the way the cursor element is.
    let local = pointer.position() - monitor.position.get();
    let mut logical = image.logical_box(&local);
    logical.scale(f64::from(monitor.scale.get()));
    logical.x = logical.x.round();
    logical.y = logical.y.round();
    let drawn = *logical.round();
    let frame = render_offscreen(monitor, "cursor position probe", |_| {
        let size = monitor.transformed_size.get();
        let mut damage =
            Region::from_box(&hyperwm_utils::math::CBox::new(0.0, 0.0, size.x, size.y));
        pointer.render_software_cursors_for(
            monitor.clone(),
            &steady_now(),
            &mut damage,
            None,
            true,
            true,
        );
    })?;
    let colour = fixture_colour(pixels);
    let name = monitor.name.get();
    let (left, top) = (drawn.x as i64, drawn.y as i64);
    let (right, bottom) = ((drawn.x + drawn.w) as i64, (drawn.y + drawn.h) as i64);
    for y in (top - 1)..(bottom + 1) {
        for x in (left - 1)..(right + 1) {
            let Some(pixel) = frame.argb(x, y) else {
                continue;
            };
            let inside = x >= left && x < right && y >= top && y < bottom;
            let edge = x == left || x == right - 1 || y == top || y == bottom - 1;
            if inside && !edge && pixel != colour {
                return Err(format!(
                    "{name}: cursor pixel ({x}, {y}) is {pixel:#x}, expected {colour:#x} inside \
                     the box ({left}, {top})-({right}, {bottom})"
                ));
            }
            if !inside && pixel >> 24 != 0 {
                return Err(format!(
                    "{name}: pixel ({x}, {y}) outside the cursor box ({left}, {top})-({right}, \
                     {bottom}) is {pixel:#x}"
                ));
            }
        }
    }
    Ok("ok".to_string())
}
