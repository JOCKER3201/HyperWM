// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner: runtime. The workspaces it animates are fleet Desktop's (src/workspace);
// the windows, layer surfaces, the fullscreen controller and the monitor it
// touches are fleet Desktop's contracts.
//
// The namespace of the workspace animations is this module; the default arguments of `start_animation` (`left = true`, `instant = false`, no style) and `override_fullscreen_fade_amount` (no excluded window) are written at the call sites.
// Workspaces are compared as `Sp != Wp` (identity of the control block); an animated variable is set with `.assign(x)`.
// Parsing an integer is `hyperwm_utils::string::stoi`, whose error takes the failure branch; the workspace gap is a thread-local `ConfigValue`.

use std::rc::Rc;

use hyperwm_protocols::wlr_layer_shell_unstable_v1::ZwlrLayerShellV1Layer;
use hyperwm_utils::animation::IBaseAnimatedVariable;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::string::{VarList, stoi};

use crate::config::config_value::ConfigValue;
use crate::config::shared::animation::animation_tree::animation_tree;
use crate::desktop::desktop_types::{WindowSp, WorkspaceSp};
use crate::desktop::state::window_state::window_state;
use crate::desktop::view::layer_surface::{LayerAlpha, LayerFlags};
use crate::desktop::view::types::alpha_modifiable::IAlphaModifiable;
use crate::desktop::view::window::window::{WindowAlpha, WindowState, valid_mapped};
use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen_controller;
use crate::managers::fullscreen::fullscreen_types::FullscreenMode;
use crate::workspace::abstract_workspace::WorkspaceType;

/// The kinds of workspace animation.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AnimationType {
    #[default]
    In = 0,
    Out,
}

// TODO: do something about this it sucks
/// Starts the animation of a workspace switch.
pub fn start_animation(
    ws: &WorkspaceSp,
    type_: AnimationType,
    mut left: bool,
    instant: bool,
    style: Option<String>,
) {
    thread_local! {
        static PWORKSPACEGAP: ConfigValue<i64> = ConfigValue::new("general:gaps_workspaces");
    }

    if !ws.valid() {
        return;
    }

    let is_in = type_ == AnimationType::In;

    if !instant {
        let animname = format!(
            "{}{}",
            if ws.type_() == WorkspaceType::Special {
                "specialWorkspace"
            } else {
                "workspaces"
            },
            if is_in { "In" } else { "Out" }
        );

        ws.alpha.pin().set_config(
            animation_tree()
                .pin()
                .get_animation_property_config(&animname),
        );
        ws.render_offset.pin().set_config(
            animation_tree()
                .pin()
                .get_animation_property_config(&animname),
        );
    }

    let pmonitor = ws.monitor.lock();
    let animstyle = style.unwrap_or(ws.alpha.pin().get_style());

    if !pmonitor.valid() {
        return;
    }

    let mut move_perc: f32 = 100.0;
    let mut vert = animstyle.starts_with("slidevert") || animstyle.starts_with("slidefadevert");

    let weak = ws.downgrade();
    ws.render_offset
        .pin()
        .set_update_callback(Rc::new(move |_| {
            if !weak.valid() {
                return;
            }

            for w in window_state().windows() {
                if !valid_mapped(&w) || w.workspace.get() != weak {
                    continue;
                }

                w.presentation().on_workspace_anim_update();
            }
        }));

    let args = VarList::new(&animstyle, 0, 's', false);
    if args.size() > 1 {
        let arg2 = args.get(1);
        if arg2 == "top" {
            left = false;
            vert = true;
        } else if arg2 == "bottom" {
            left = true;
            vert = true;
        } else if arg2 == "left" {
            left = false;
            vert = false;
        } else if arg2 == "right" {
            left = true;
            vert = false;
        }
    }

    let percstr = args.get(args.size() - 1);
    if percstr.ends_with('%') {
        match stoi(&percstr[..percstr.len() - 1]) {
            Ok(v) => move_perc = v as f32,
            Err(_) => crate::log!(Err, "Error in startAnim: invalid percentage"),
        }
    }

    let monitor_size = pmonitor.size.get();
    let perc = f64::from(move_perc / 100.0f32);

    if animstyle.starts_with("slidefade") {
        ws.alpha.pin().set_value_and_warp(1.0);
        ws.render_offset
            .pin()
            .set_value_and_warp(Vector2D::new(0.0, 0.0));

        if vert {
            if is_in {
                ws.alpha.pin().set_value_and_warp(0.0);
                ws.render_offset.pin().set_value_and_warp(Vector2D::new(
                    0.0,
                    (if left {
                        monitor_size.y
                    } else {
                        -monitor_size.y
                    }) * perc,
                ));
                ws.alpha.pin().assign(1.0);
                ws.render_offset.pin().assign(Vector2D::new(0.0, 0.0));
            } else {
                ws.alpha.pin().set_value_and_warp(1.0);
                ws.alpha.pin().assign(0.0);
                ws.render_offset.pin().assign(Vector2D::new(
                    0.0,
                    (if left {
                        -monitor_size.y
                    } else {
                        monitor_size.y
                    }) * perc,
                ));
            }
        } else if is_in {
            ws.alpha.pin().set_value_and_warp(0.0);
            ws.render_offset.pin().set_value_and_warp(Vector2D::new(
                (if left {
                    monitor_size.x
                } else {
                    -monitor_size.x
                }) * perc,
                0.0,
            ));
            ws.alpha.pin().assign(1.0);
            ws.render_offset.pin().assign(Vector2D::new(0.0, 0.0));
        } else {
            ws.alpha.pin().set_value_and_warp(1.0);
            ws.alpha.pin().assign(0.0);
            ws.render_offset.pin().assign(Vector2D::new(
                (if left {
                    -monitor_size.x
                } else {
                    monitor_size.x
                }) * perc,
                0.0,
            ));
        }
    } else if animstyle == "fade" {
        ws.render_offset
            .pin()
            .set_value_and_warp(Vector2D::new(0.0, 0.0));

        if is_in {
            ws.alpha.pin().set_value_and_warp(0.0);
            ws.alpha.pin().assign(1.0);
        } else {
            ws.alpha.pin().set_value_and_warp(1.0);
            ws.alpha.pin().assign(0.0);
        }
    } else if vert {
        let ydistance = (monitor_size.y + PWORKSPACEGAP.with(|p| p.get()) as f64) * perc;
        ws.alpha.pin().set_value_and_warp(1.0);

        if is_in {
            ws.render_offset.pin().set_value_and_warp(Vector2D::new(
                0.0,
                if left { ydistance } else { -ydistance },
            ));
            ws.render_offset.pin().assign(Vector2D::new(0.0, 0.0));
        } else {
            ws.render_offset.pin().assign(Vector2D::new(
                0.0,
                if left { -ydistance } else { ydistance },
            ));
        }
    } else {
        let xdistance = (monitor_size.x + PWORKSPACEGAP.with(|p| p.get()) as f64) * perc;
        ws.alpha.pin().set_value_and_warp(1.0);

        if is_in {
            ws.render_offset.pin().set_value_and_warp(Vector2D::new(
                if left { xdistance } else { -xdistance },
                0.0,
            ));
            ws.render_offset.pin().assign(Vector2D::new(0.0, 0.0));
        } else {
            ws.render_offset.pin().assign(Vector2D::new(
                if left { -xdistance } else { xdistance },
                0.0,
            ));
        }
    }

    if ws.type_() == WorkspaceType::Special {
        if is_in {
            ws.alpha.pin().set_value_and_warp(0.0);
            ws.alpha.pin().assign(1.0);
        } else {
            ws.alpha.pin().set_value_and_warp(1.0);
            ws.alpha.pin().assign(0.0);
        }
    }

    if instant {
        // `warp()` with `end_callback = true` and `force_disconnect = true`
        ws.render_offset.pin().warp(true, true);
        ws.alpha.pin().warp(true, true);
    }
}

/// Sets the fullscreen fade animation of a workspace.
pub fn set_fullscreen_fade_animation(ws: &WorkspaceSp, type_: AnimationType) {
    if !ws.valid() {
        return;
    }

    let fullscreen = type_ == AnimationType::In;
    let topmost_covering_fs_window =
        fullscreen_controller().get_fullscreen_window_workspace(ws, true);
    for w in window_state().windows() {
        if w.workspace.get() != *ws {
            continue;
        }

        w.update_fullscreen_input_state();

        if (w.state.get() & WindowState::PINNED).any() {
            continue;
        }

        // If there are several covering FS windows layered ontop of each other, needed to ensure FS windows are not stuck being invisible below the topmost
        if topmost_covering_fs_window == w {
            w.presentation()
                .alpha(WindowAlpha::Fullscreen)
                .pin()
                .assign(1.0);
            continue;
        }

        if !fullscreen {
            w.presentation()
                .alpha(WindowAlpha::Fullscreen)
                .pin()
                .assign(1.0);
        } else if topmost_covering_fs_window != w {
            w.presentation()
                .alpha(WindowAlpha::Fullscreen)
                .pin()
                .assign(if w.is_allowed_over_fullscreen() {
                    1.0
                } else {
                    0.0
                });
        }
    }

    let pmonitor = ws.monitor.lock();
    if !pmonitor.valid() {
        return;
    }

    if *ws == pmonitor.active_workspace.get() || *ws == pmonitor.active_special_workspace.get() {
        let fswindow = fullscreen_controller().get_fullscreen_window_workspace(ws, true);
        let fs_mode_internal = if fswindow.valid() {
            fullscreen_controller()
                .get_fullscreen_modes(&fswindow)
                .internal
        } else {
            FullscreenMode::None
        };
        for ls in pmonitor.layer_surface_layers[ZwlrLayerShellV1Layer::TOP.0 as usize].snapshot() {
            let ls = ls.pin();
            // We have an FS window - if LAYER_FLAG_ABOVE_FULLSCREEN is set, the layer is allowed above fullscreen window (maximised too in any case)
            if !(ls.flags.get() & LayerFlags::ABOVE_FULLSCREEN).any() {
                IAlphaModifiable::alpha(&*ls)
                    .get(LayerAlpha::Fade as u8)
                    .pin()
                    .assign(
                        if fullscreen && fs_mode_internal != FullscreenMode::Maximized {
                            0.0
                        } else {
                            1.0
                        },
                    );
            } else {
                IAlphaModifiable::alpha(&*ls)
                    .get(LayerAlpha::Fade as u8)
                    .pin()
                    .assign(1.0);
            }
        }
    }
}

/// Sets the fade of a fullscreen floating window.
pub fn set_fullscreen_floating_fade(p_window: &WindowSp, fade: f32) {
    if !p_window.valid() || !p_window.is_floating() {
        return;
    }

    p_window
        .presentation()
        .alpha(WindowAlpha::Fullscreen)
        .pin()
        .assign(fade);
    p_window.update_fullscreen_input_state();
}

/// Overrides the fullscreen fade amount of a workspace, except for the excluded window.
pub fn override_fullscreen_fade_amount(ws: &WorkspaceSp, fade: f32, exclude: &WindowSp) {
    if !ws.valid() {
        return;
    }

    for w in window_state().windows() {
        if w == *exclude {
            continue;
        }

        if w.workspace.get() != *ws {
            continue;
        }

        if (w.state.get() & WindowState::PINNED).any() || fullscreen_controller().is_fullscreen(&w)
        {
            continue;
        }

        w.presentation()
            .alpha(WindowAlpha::Fullscreen)
            .pin()
            .assign(fade);
        w.update_fullscreen_input_state();
    }

    let pmonitor = ws.monitor.lock();
    if !pmonitor.valid() {
        return;
    }

    if *ws == pmonitor.active_workspace.get() || *ws == pmonitor.active_special_workspace.get() {
        for ls in pmonitor.layer_surface_layers[ZwlrLayerShellV1Layer::TOP.0 as usize].snapshot() {
            IAlphaModifiable::alpha(&*ls.pin())
                .get(LayerAlpha::Fade as u8)
                .pin()
                .assign(fade);
        }
    }
}
