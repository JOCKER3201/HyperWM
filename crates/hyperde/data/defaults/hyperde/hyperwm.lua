-- SPDX-License-Identifier: BSD-3-Clause
-- Copyright notices: see NOTICE and LICENSES/.
--
-- HyperDE's packaged defaults for hyperwm.lua, installed as
-- <datadir>/HyperDE/defaults/hyperde/hyperwm.lua (docs/CONFIG.md). They apply
-- only in a HyperDE session (HYPERDE_MODE=hyperde), and there they replace
-- HyperWM's standalone packaged defaults (defaults/hyperwm.lua): a HyperDE
-- session gets the built-in values, this file and your files, nothing of the
-- standalone defaults. Every file of yours ranks above this one, so your
-- ~/.config/HyperDE/hyperwm.lua and its modules in hyperwm.lua.d/ override
-- any value set here, and an entry of yours with the same identity replaces
-- an entry of this file. To drop an entry, call hyperwm.remove in your file,
-- for example hyperwm.remove("binds", { keys = "SUPER + O" }).
--
-- Only options whose value differs from the built-in default are set here.
--
-- What a HyperDE session gets on top of the built-in values:
-- - automatic rotation in tablet mode and ten workspaces per monitor;
-- - desk switching outside the overview runs vertically, as the overview's
--   desks do: the workspace animation slides vertically, and three-finger
--   touchpad swipes switch workspaces vertically;
-- - window management binds, workspace binds relative to the monitor
--   (r~1 ... r~10), the volume keys and the brightness keys (through the
--   shell, which changes the backlight and shows its indicator);
-- - hyper-shell's keys: Super alone and Super+Space for all apps, Super+Tab
--   for the overview, Super+N for the notifications, Super+L to lock,
--   Super+O for the screensaver. The shell runs embedded in HyperWM and
--   registers one dispatcher, `hyper-shell`, whose argument is a call of the
--   shell's IPC (a target, a function and its arguments); the binds run that
--   dispatcher, no program;
-- - a restarted shell takes the session lock back, and HyperWM draws no
--   wallpaper of its own (the shell draws it);
-- - touch: the bottom-edge swipe and the long press for a right click; the
--   swipe starts only at the edge itself (a finger that goes down within
--   gestures.bottom_swipe_touch_zone of the bottom edge), never with a quick
--   upward pull that starts further up on the screen (no fast zone);
-- - no colours of window borders or of the active window's shadow: the shell
--   sets them from its colour theme (Settings, Appearance) whenever the theme
--   changes, so that HyperWM wears the same colours as the shell;
-- - the damage tracking workaround (whole monitor) for a glitch of the work
--   buffer pool on a still screen; it stays until the renderer is known to be
--   free of it;
-- - HDR: SDR content is decoded with gamma 2.2, the work buffer is FP16 with a
--   linear transfer function, a fullscreen HDR program does not switch its
--   monitor to HDR by itself (HDR is a setting of the monitor), and fullscreen
--   windows pass through without tone mapping, see the window rule below.

hyperwm.config{
  debug = {
    damage_tracking = "monitor",
  },
  decoration = {
    blur = {
      noise = 0.0,
      popups = true,
      vibrancy = 1.0,
    },
    shadow = {
      color_inactive = "rgba(1a1a1a99)",
      range = 12,
      render_power = 2,
    },
  },
  desktop = {
    auto_rotate = "tablet",
    workspaces_per_monitor = 10,
  },
  dwindle = {
    preserve_split = true,
  },
  gestures = {
    bottom_swipe_touch = true,
  },
  input = {
    touchdevice = {
      long_press_right_click = true,
    },
  },
  misc = {
    allow_session_lock_restore = true,
    disable_default_wallpaper = true,
    force_default_wallpaper = 0,
    initial_workspace_tracking = 0,
  },
  render = {
    cm_auto_hdr = "disable",
    cm_sdr_eotf = "gamma22",
    fp16_sdr_tf = "linear",
    use_fp16 = "enable",
  },
}

-- Desk switching slides vertically (the curve is the global one). The
-- children workspacesIn and workspacesOut, which the switch itself uses,
-- follow the workspaces animation.
hyperwm.animation{ leaf = "workspaces", enabled = true, speed = 8.0, bezier = "default", style = "slidevert" }

-- Key bindings.
hyperwm.bind{ keys = "SUPER + V", dispatcher = "togglefloating" }
hyperwm.bind{ keys = "SUPER + P", dispatcher = "pseudo" }
hyperwm.bind{ keys = "SUPER + J", dispatcher = "layoutmsg", arg = "togglesplit" }
hyperwm.bind{ keys = "SUPER + left", dispatcher = "movefocus", arg = "left" }
hyperwm.bind{ keys = "SUPER + right", dispatcher = "movefocus", arg = "right" }
hyperwm.bind{ keys = "SUPER + up", dispatcher = "movefocus", arg = "up" }
hyperwm.bind{ keys = "SUPER + down", dispatcher = "movefocus", arg = "down" }
hyperwm.bind{ keys = "CTRL + ALT + left", dispatcher = "layoutmsg", arg = "move +200", repeating = true }
hyperwm.bind{ keys = "CTRL + ALT + right", dispatcher = "layoutmsg", arg = "move -200", repeating = true }
hyperwm.bind{ keys = "ALT + Tab", dispatcher = "cyclenext", arg = "tiled" }
hyperwm.bind{ keys = "SUPER + 1", dispatcher = "workspace", arg = "r~1" }
hyperwm.bind{ keys = "SUPER + SHIFT + 1", dispatcher = "movetoworkspace", arg = "r~1" }
hyperwm.bind{ keys = "SUPER + 2", dispatcher = "workspace", arg = "r~2" }
hyperwm.bind{ keys = "SUPER + SHIFT + 2", dispatcher = "movetoworkspace", arg = "r~2" }
hyperwm.bind{ keys = "SUPER + 3", dispatcher = "workspace", arg = "r~3" }
hyperwm.bind{ keys = "SUPER + SHIFT + 3", dispatcher = "movetoworkspace", arg = "r~3" }
hyperwm.bind{ keys = "SUPER + 4", dispatcher = "workspace", arg = "r~4" }
hyperwm.bind{ keys = "SUPER + SHIFT + 4", dispatcher = "movetoworkspace", arg = "r~4" }
hyperwm.bind{ keys = "SUPER + 5", dispatcher = "workspace", arg = "r~5" }
hyperwm.bind{ keys = "SUPER + SHIFT + 5", dispatcher = "movetoworkspace", arg = "r~5" }
hyperwm.bind{ keys = "SUPER + 6", dispatcher = "workspace", arg = "r~6" }
hyperwm.bind{ keys = "SUPER + SHIFT + 6", dispatcher = "movetoworkspace", arg = "r~6" }
hyperwm.bind{ keys = "SUPER + 7", dispatcher = "workspace", arg = "r~7" }
hyperwm.bind{ keys = "SUPER + SHIFT + 7", dispatcher = "movetoworkspace", arg = "r~7" }
hyperwm.bind{ keys = "SUPER + 8", dispatcher = "workspace", arg = "r~8" }
hyperwm.bind{ keys = "SUPER + SHIFT + 8", dispatcher = "movetoworkspace", arg = "r~8" }
hyperwm.bind{ keys = "SUPER + 9", dispatcher = "workspace", arg = "r~9" }
hyperwm.bind{ keys = "SUPER + SHIFT + 9", dispatcher = "movetoworkspace", arg = "r~9" }
hyperwm.bind{ keys = "SUPER + 0", dispatcher = "workspace", arg = "r~10" }
hyperwm.bind{ keys = "SUPER + SHIFT + 0", dispatcher = "movetoworkspace", arg = "r~10" }
hyperwm.bind{ keys = "SUPER + S", dispatcher = "togglespecialworkspace", arg = "magic" }
hyperwm.bind{ keys = "SUPER + SHIFT + S", dispatcher = "movetoworkspace", arg = "special:magic" }
hyperwm.bind{ keys = "SUPER + mouse_down", dispatcher = "workspace", arg = "e+1" }
hyperwm.bind{ keys = "SUPER + mouse_up", dispatcher = "workspace", arg = "e-1" }
hyperwm.bind{ keys = "SUPER + mouse:272", dispatcher = "mouse", arg = "movewindow", mouse = true }
hyperwm.bind{ keys = "SUPER + mouse:273", dispatcher = "mouse", arg = "resizewindow", mouse = true }
hyperwm.bind{ keys = "XF86AudioRaiseVolume", dispatcher = "exec", arg = "wpctl set-volume -l 1 @DEFAULT_AUDIO_SINK@ 5%+", repeating = true, locked = true }
hyperwm.bind{ keys = "XF86AudioLowerVolume", dispatcher = "exec", arg = "wpctl set-volume @DEFAULT_AUDIO_SINK@ 5%-", repeating = true, locked = true }
hyperwm.bind{ keys = "XF86AudioMute", dispatcher = "exec", arg = "wpctl set-mute @DEFAULT_AUDIO_SINK@ toggle", locked = true }
hyperwm.bind{ keys = "XF86AudioMicMute", dispatcher = "exec", arg = "wpctl set-mute @DEFAULT_AUDIO_SOURCE@ toggle", locked = true }
hyperwm.bind{ keys = "XF86MonBrightnessUp", dispatcher = "hyper-shell", arg = "osd brightnessUp", repeating = true, locked = true }
hyperwm.bind{ keys = "XF86MonBrightnessDown", dispatcher = "hyper-shell", arg = "osd brightnessDown", repeating = true, locked = true }

-- hyper-shell's keys (the shell's dispatcher `hyper-shell`, and HyperWM's own
-- overview, which the shell's recents call maps to).
hyperwm.bind{ keys = "Super_L", dispatcher = "hyper-shell", arg = "shell drawer", release = true, description = "All apps" }
hyperwm.bind{ keys = "SUPER + space", dispatcher = "hyper-shell", arg = "shell drawer", description = "All apps" }
hyperwm.bind{ keys = "SUPER + Tab", dispatcher = "overview", arg = "toggle", description = "Recent apps" }
hyperwm.bind{ keys = "SUPER + N", dispatcher = "hyper-shell", arg = "shell shade notifications", description = "Notifications" }
hyperwm.bind{ keys = "SUPER + L", dispatcher = "hyper-shell", arg = "shell lock", description = "Lock the session" }
hyperwm.bind{ keys = "SUPER + O", dispatcher = "hyper-shell", arg = "screensaver toggle", description = "Screensaver" }

-- Three-finger swipes switch workspaces vertically.
hyperwm.gesture{ fingers = 3, direction = "vertical", action = "workspace" }

-- Window rules.
hyperwm.window_rule{ name = "suppress-maximize-events", suppress_event = "maximize", match = { class = ".*" } }
-- Direct scanout is off by default (render.direct_scanout), so a fullscreen
-- HDR program is composited. A fullscreen HDR surface that declares no
-- luminance range counts as 10000-nit content, and the default tone mapping
-- would squeeze it into the monitor's range and dim all of it, its reference
-- white included. Fullscreen windows pass through untonemapped instead, as
-- they would with direct scanout, and the monitor maps what it cannot show.
hyperwm.window_rule{ name = "fullscreen-no-tonemap", tonemap = "off", match = { fullscreen = true } }
hyperwm.window_rule{ name = "fix-xwayland-drags", no_focus = true, match = { class = "^$", title = "^$", xwayland = true, float = true, fullscreen = false, pin = false } }
