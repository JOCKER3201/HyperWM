-- SPDX-License-Identifier: BSD-3-Clause
-- Copyright notices: see NOTICE and LICENSES/.
--
-- The base configuration of every acceptance instance (the user's main
-- hyperwm.lua of the instance's private configuration directory; the
-- packaged defaults of the private environment are empty).
--
-- Seven 1920x1080 headless monitor rules placed to the right of each other
-- and a rule disabling every other output; animations off; the test
-- devices test-mouse-1 and test-keyboard-1 (tag test-tag); the binds,
-- submaps, window rules, workspace rules and gestures the suites rely on.
-- The terminal of the binds and gestures is the test window
-- (hyperwm-test-window --class kitty); flag files go to the instance's
-- scratch directory ($HYPERWM_ACCEPTANCE_SCRATCH). Gestures that ran a
-- script function are dispatcher gestures. Xwayland is disabled.
-- The log also goes to stdout, which is flushed after every line (the log
-- file is buffered), so the harness can wait for log lines as they happen;
-- every line carries the time of day.

hyperwm.config{
  ["animations.enabled"] = false,
  ["debug.colored_stdout_logs"] = false,
  ["debug.disable_logs"] = false,
  ["debug.disable_time"] = false,
  ["debug.enable_stdout_logs"] = true,
  ["decoration.active_opacity"] = 1.0,
  ["decoration.blur.enabled"] = true,
  ["decoration.blur.passes"] = 1,
  ["decoration.blur.size"] = 3,
  ["decoration.blur.vibrancy"] = 0.1696,
  ["decoration.inactive_opacity"] = 1.0,
  ["decoration.rounding"] = 10,
  ["decoration.rounding_power"] = 2.0,
  ["decoration.shadow.color"] = "rgba(1a1a1aee)",
  ["decoration.shadow.enabled"] = true,
  ["decoration.shadow.range"] = 4,
  ["decoration.shadow.render_power"] = 3,
  ["dwindle.preserve_split"] = true,
  ["dwindle.split_bias"] = "current",
  ["general.allow_tearing"] = false,
  ["general.border_size"] = 2,
  ["general.col.active_border"] = "rgba(33ccffee) rgba(00ff99ee) 45deg",
  ["general.col.inactive_border"] = "rgba(595959aa)",
  ["general.gaps_in"] = { 5, 5, 5, 5 },
  ["general.gaps_out"] = { 20, 20, 20, 20 },
  ["general.layout"] = "dwindle",
  ["general.resize_on_border"] = false,
  ["general.snap.border_overlap"] = false,
  ["general.snap.enabled"] = true,
  ["general.snap.monitor_gap"] = 10,
  ["general.snap.respect_gaps"] = false,
  ["general.snap.window_gap"] = 8,
  ["input.follow_mouse"] = "follow",
  ["input.kb_layout"] = "us",
  ["input.kb_model"] = "",
  ["input.kb_options"] = "",
  ["input.kb_rules"] = "",
  ["input.kb_variant"] = "",
  ["input.sensitivity"] = 0.0,
  ["input.touchpad.natural_scroll"] = false,
  ["master.new_status"] = "master",
  ["misc.disable_default_wallpaper"] = false,
  ["misc.force_default_wallpaper"] = -1,
  ["scrolling.column_width"] = 0.5,
  ["scrolling.explicit_column_widths"] = "0.25, 0.333, 0.5, 0.667, 0.75, 1.0",
  ["scrolling.focus_fit_method"] = "fit",
  ["scrolling.follow_focus"] = 1,
  ["scrolling.follow_min_visible"] = 1.0,
  ["scrolling.fullscreen_on_one_column"] = true,
  ["scrolling.wrap_focus"] = true,
  ["scrolling.wrap_swapcol"] = true,
  ["xwayland.enabled"] = false,
}

-- curves
hyperwm.curve{ name = "easeOutQuint", type = "bezier", points = { { 0.23, 1.0 }, { 0.32, 1.0 } } }
hyperwm.curve{ name = "easeInOutCubic", type = "bezier", points = { { 0.65, 0.05 }, { 0.36, 1.0 } } }
hyperwm.curve{ name = "linear", type = "bezier", points = { { 0.0, 0.0 }, { 1.0, 1.0 } } }
hyperwm.curve{ name = "almostLinear", type = "bezier", points = { { 0.5, 0.5 }, { 0.75, 1.0 } } }
hyperwm.curve{ name = "quick", type = "bezier", points = { { 0.15, 0.0 }, { 0.1, 1.0 } } }

-- animations
hyperwm.animation{ leaf = "global", enabled = true, speed = 10.0, bezier = "default" }
hyperwm.animation{ leaf = "border", enabled = true, speed = 5.39, bezier = "easeOutQuint" }
hyperwm.animation{ leaf = "windows", enabled = true, speed = 4.79, bezier = "easeOutQuint" }
hyperwm.animation{ leaf = "windowsIn", enabled = true, speed = 4.1, bezier = "easeOutQuint", style = "popin 87%" }
hyperwm.animation{ leaf = "windowsOut", enabled = true, speed = 1.49, bezier = "linear", style = "popin 87%" }
hyperwm.animation{ leaf = "fadeIn", enabled = true, speed = 1.73, bezier = "almostLinear" }
hyperwm.animation{ leaf = "fadeOut", enabled = true, speed = 1.46, bezier = "almostLinear" }
hyperwm.animation{ leaf = "fade", enabled = true, speed = 3.03, bezier = "quick" }
hyperwm.animation{ leaf = "layers", enabled = true, speed = 3.81, bezier = "easeOutQuint" }
hyperwm.animation{ leaf = "layersIn", enabled = true, speed = 4.0, bezier = "easeOutQuint", style = "fade" }
hyperwm.animation{ leaf = "layersOut", enabled = true, speed = 1.5, bezier = "linear", style = "fade" }
hyperwm.animation{ leaf = "fadeLayersIn", enabled = true, speed = 1.79, bezier = "almostLinear" }
hyperwm.animation{ leaf = "fadeLayersOut", enabled = true, speed = 1.39, bezier = "almostLinear" }
hyperwm.animation{ leaf = "workspaces", enabled = true, speed = 1.94, bezier = "almostLinear", style = "fade" }
hyperwm.animation{ leaf = "workspacesIn", enabled = true, speed = 1.21, bezier = "almostLinear", style = "fade" }
hyperwm.animation{ leaf = "workspacesOut", enabled = true, speed = 1.94, bezier = "almostLinear", style = "fade" }

-- devices
hyperwm.device{ name = "test-mouse-1", enabled = true }
hyperwm.device{ name = "test-keyboard-1", enabled = true, tags = "test-tag" }
hyperwm.device{ name = "epic-mouse-v1", sensitivity = -0.5 }

-- env
hyperwm.env{ name = "XCURSOR_SIZE", value = "24" }

-- monitors
hyperwm.monitor{ output = "HEADLESS-1", mode = "1920x1080@60", position = "auto-right", scale = "1" }
hyperwm.monitor{ output = "HEADLESS-2", mode = "1920x1080@60", position = "auto-right", scale = "1" }
hyperwm.monitor{ output = "HEADLESS-3", mode = "1920x1080@60", position = "auto-right", scale = "1" }
hyperwm.monitor{ output = "HEADLESS-4", mode = "1920x1080@60", position = "auto-right", scale = "1" }
hyperwm.monitor{ output = "HEADLESS-5", mode = "1920x1080@60", position = "auto-right", scale = "1" }
hyperwm.monitor{ output = "HEADLESS-6", mode = "1920x1080@60", position = "auto-right", scale = "1" }
hyperwm.monitor{ output = "HEADLESS-PERSISTENT-TEST", mode = "1920x1080@60", position = "auto-right", scale = "1" }
hyperwm.monitor{ output = "", disabled = true }

-- window-rules
hyperwm.window_rule{ name = "fix-xwayland-drags", match = { class = "^$", title = "^$", xwayland = true, float = true, fullscreen = false, pin = false }, no_focus = true }
hyperwm.window_rule{ name = "smart-gaps-1", match = { float = false, workspace = "n[s:window] w[tv1]" }, border_size = 0, rounding = 0 }
hyperwm.window_rule{ name = "smart-gaps-2", match = { float = false, workspace = "n[s:window] f[1]" }, border_size = 0, rounding = 0 }
hyperwm.window_rule{ name = "wr-kitty-stuff", match = { class = "wr_kitty" }, float = true, size = "200 200", pin = false }
hyperwm.window_rule{ name = "tagged-kitty-floats", match = { tag = "tag_kitty" }, float = true }
hyperwm.window_rule{ name = "static-kitty-tag", match = { class = "tag_kitty" }, tag = "+tag_kitty" }

-- workspace-rules
hyperwm.workspace_rule{ workspace = "n[s:window] w[tv1]", gaps_out = { 0, 0, 0, 0 }, gaps_in = { 0, 0, 0, 0 } }
hyperwm.workspace_rule{ workspace = "n[s:window] f[1]", gaps_out = { 0, 0, 0, 0 }, gaps_in = { 0, 0, 0, 0 } }

-- binds
hyperwm.bind{ keys = "SUPER + Q", dispatcher = "exec", arg = "hyperwm-test-window --class kitty" }
hyperwm.bind{ keys = "SUPER + C", dispatcher = "killactive" }
hyperwm.bind{ keys = "SUPER + M", dispatcher = "exit" }
hyperwm.bind{ keys = "SUPER + E", dispatcher = "exec", arg = "dolphin" }
hyperwm.bind{ keys = "SUPER + V", dispatcher = "togglefloating" }
hyperwm.bind{ keys = "SUPER + R", dispatcher = "exec", arg = "wofi --show drun" }
hyperwm.bind{ keys = "SUPER + P", dispatcher = "pseudo" }
hyperwm.bind{ keys = "SUPER + J", dispatcher = "layoutmsg", arg = "togglesplit" }
hyperwm.bind{ keys = "SUPER + left", dispatcher = "movefocus", arg = "left" }
hyperwm.bind{ keys = "SUPER + right", dispatcher = "movefocus", arg = "right" }
hyperwm.bind{ keys = "SUPER + up", dispatcher = "movefocus", arg = "up" }
hyperwm.bind{ keys = "SUPER + down", dispatcher = "movefocus", arg = "down" }
hyperwm.bind{ keys = "SUPER + 1", dispatcher = "workspace", arg = "1" }
hyperwm.bind{ keys = "SUPER + SHIFT + 1", dispatcher = "movetoworkspace", arg = "1" }
hyperwm.bind{ keys = "SUPER + 2", dispatcher = "workspace", arg = "2" }
hyperwm.bind{ keys = "SUPER + SHIFT + 2", dispatcher = "movetoworkspace", arg = "2" }
hyperwm.bind{ keys = "SUPER + 3", dispatcher = "workspace", arg = "3" }
hyperwm.bind{ keys = "SUPER + SHIFT + 3", dispatcher = "movetoworkspace", arg = "3" }
hyperwm.bind{ keys = "SUPER + 4", dispatcher = "workspace", arg = "4" }
hyperwm.bind{ keys = "SUPER + SHIFT + 4", dispatcher = "movetoworkspace", arg = "4" }
hyperwm.bind{ keys = "SUPER + 5", dispatcher = "workspace", arg = "5" }
hyperwm.bind{ keys = "SUPER + SHIFT + 5", dispatcher = "movetoworkspace", arg = "5" }
hyperwm.bind{ keys = "SUPER + 6", dispatcher = "workspace", arg = "6" }
hyperwm.bind{ keys = "SUPER + SHIFT + 6", dispatcher = "movetoworkspace", arg = "6" }
hyperwm.bind{ keys = "SUPER + 7", dispatcher = "workspace", arg = "7" }
hyperwm.bind{ keys = "SUPER + SHIFT + 7", dispatcher = "movetoworkspace", arg = "7" }
hyperwm.bind{ keys = "SUPER + 8", dispatcher = "workspace", arg = "8" }
hyperwm.bind{ keys = "SUPER + SHIFT + 8", dispatcher = "movetoworkspace", arg = "8" }
hyperwm.bind{ keys = "SUPER + 9", dispatcher = "workspace", arg = "9" }
hyperwm.bind{ keys = "SUPER + SHIFT + 9", dispatcher = "movetoworkspace", arg = "9" }
hyperwm.bind{ keys = "SUPER + 0", dispatcher = "workspace", arg = "10" }
hyperwm.bind{ keys = "SUPER + SHIFT + 0", dispatcher = "movetoworkspace", arg = "10" }
hyperwm.bind{ keys = "SUPER + S", dispatcher = "togglespecialworkspace", arg = "magic" }
hyperwm.bind{ keys = "SUPER + SHIFT + S", dispatcher = "movetoworkspace", arg = "special:magic" }
hyperwm.bind{ keys = "SUPER + mouse_down", dispatcher = "workspace", arg = "e+1" }
hyperwm.bind{ keys = "SUPER + mouse_up", dispatcher = "workspace", arg = "e-1" }
hyperwm.bind{ keys = "SUPER + mouse:272", dispatcher = "mouse", arg = "movewindow", mouse = true }
hyperwm.bind{ keys = "SUPER + mouse:273", dispatcher = "mouse", arg = "resizewindow", mouse = true }
hyperwm.bind{ keys = "XF86AudioRaiseVolume", dispatcher = "exec", arg = "wpctl set-volume -l 1 @DEFAULT_AUDIO_SINK@ 5%+", locked = true, repeating = true }
hyperwm.bind{ keys = "XF86AudioLowerVolume", dispatcher = "exec", arg = "wpctl set-volume @DEFAULT_AUDIO_SINK@ 5%-", locked = true, repeating = true }
hyperwm.bind{ keys = "XF86AudioMute", dispatcher = "exec", arg = "wpctl set-mute @DEFAULT_AUDIO_SINK@ toggle", locked = true, repeating = true }
hyperwm.bind{ keys = "XF86AudioMicMute", dispatcher = "exec", arg = "wpctl set-mute @DEFAULT_AUDIO_SOURCE@ toggle", locked = true, repeating = true }
hyperwm.bind{ keys = "XF86MonBrightnessUp", dispatcher = "exec", arg = "brightnessctl s 10%+", locked = true, repeating = true }
hyperwm.bind{ keys = "XF86MonBrightnessDown", dispatcher = "exec", arg = "brightnessctl s 10%-", locked = true, repeating = true }
hyperwm.bind{ keys = "XF86AudioNext", dispatcher = "exec", arg = "playerctl next", locked = true }
hyperwm.bind{ keys = "XF86AudioPause", dispatcher = "exec", arg = "playerctl play-pause", locked = true }
hyperwm.bind{ keys = "XF86AudioPlay", dispatcher = "exec", arg = "playerctl play-pause", locked = true }
hyperwm.bind{ keys = "XF86AudioPrev", dispatcher = "exec", arg = "playerctl previous", locked = true }
hyperwm.bind{ keys = "SUPER + u", dispatcher = "submap", arg = "submap1" }
hyperwm.bind{ keys = "u", dispatcher = "submap", arg = "submap2", submap = "submap1" }
hyperwm.bind{ keys = "SUPER + u", dispatcher = "submap", arg = "submap3", submap = "submap1" }
hyperwm.bind{ keys = "i", dispatcher = "submap", arg = "submap3", submap = "submap1" }
hyperwm.bind{ keys = "o", dispatcher = "exec", arg = "hyperwm-test-window --class kitty", submap = "submap1" }
hyperwm.bind{ keys = "p", dispatcher = "submap", arg = "reset", submap = "submap1" }
hyperwm.bind{ keys = "mouse_down", dispatcher = "exec", arg = "touch \"$HYPERWM_ACCEPTANCE_SCRATCH/keybinds.txt\"", submap = "submap1" }
hyperwm.bind{ keys = "mouse:272", dispatcher = "exec", arg = "touch \"$HYPERWM_ACCEPTANCE_SCRATCH/keybinds.txt\"", submap = "submap1" }
hyperwm.bind{ keys = "o", dispatcher = "exec", arg = "hyperwm-test-window --class kitty", submap = "submap2", submap_reset = "submap1" }
hyperwm.bind{ keys = "o", dispatcher = "exec", arg = "hyperwm-test-window --class kitty", submap = "submap3", submap_reset = "reset" }

-- gestures
hyperwm.gesture{ fingers = 3, direction = "left", action = "dispatcher", dispatcher = "exec", arg = "hyperwm-test-window --class kitty" }
hyperwm.gesture{ fingers = 3, direction = "right", action = "float" }
hyperwm.gesture{ fingers = 3, direction = "up", action = "close" }
hyperwm.gesture{ fingers = 3, direction = "down", action = "fullscreen" }
hyperwm.gesture{ fingers = 3, direction = "down", action = "float", mods = "ALT" }
hyperwm.gesture{ fingers = 3, direction = "horizontal", action = "workspace", mods = "ALT" }
hyperwm.gesture{ fingers = 5, direction = "up", action = "dispatcher", dispatcher = "sendshortcut", arg = ",e,activewindow" }
hyperwm.gesture{ fingers = 5, direction = "down", action = "dispatcher", dispatcher = "sendshortcut", arg = ",x,activewindow" }
hyperwm.gesture{ fingers = 5, direction = "left", action = "dispatcher", dispatcher = "sendshortcut", arg = ",i,activewindow" }
hyperwm.gesture{ fingers = 5, direction = "right", action = "dispatcher", dispatcher = "sendshortcut", arg = ",t,activewindow" }
hyperwm.gesture{ fingers = 4, direction = "right", action = "dispatcher", dispatcher = "sendshortcut", arg = ",return,activewindow" }
hyperwm.gesture{ fingers = 4, direction = "left", action = "dispatcher", dispatcher = "movecursortocorner", arg = "1,activewindow" }
hyperwm.gesture{ fingers = 2, direction = "pinch", action = "cursor_zoom", zoom_level = "1", mode = "live" }
hyperwm.gesture{ fingers = 2, direction = "right", action = "float", disable_inhibit = true }
