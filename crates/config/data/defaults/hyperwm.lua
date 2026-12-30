-- SPDX-License-Identifier: BSD-3-Clause
-- Copyright notices: see NOTICE and LICENSES/.
--
-- HyperWM's packaged defaults, installed as <datadir>/HyperDE/defaults/hyperwm.lua
-- (docs/CONFIG.md). Every file of the user ranks above this one: your
-- ~/.config/HyperDE/hyperwm.lua and its modules in hyperwm.lua.d/ override any
-- value set here, and an entry of yours with the same identity replaces an
-- entry of this file (a bind with the same keys, a curve, rule or exec entry
-- with the same name). To drop an entry, call hyperwm.remove in your file,
-- for example hyperwm.remove("binds", { keys = "SUPER + Q" }); to drop a
-- whole list, hyperwm.reset_list("binds").
--
-- Only options whose value differs from the built-in default are set here.

hyperwm.config{
  general = {
    border_size = 2,
    col = {
      active_border = "rgba(33ccffee) rgba(00ff99ee) 45deg",
      inactive_border = "rgba(595959aa)",
    },
  },
  decoration = {
    rounding = 10,
    blur = { size = 3 },
  },
  dwindle = { preserve_split = true },
  master = { new_status = "master" },
}

-- Every output at its preferred mode, placed automatically.
hyperwm.monitor{ output = "", mode = "preferred", position = "auto", scale = "auto" }

hyperwm.env{ name = "XCURSOR_SIZE", value = "24" }

-- Animation curves.
hyperwm.curve{ name = "easeOutQuint", type = "bezier", points = { { 0.23, 1.0 }, { 0.32, 1.0 } } }
hyperwm.curve{ name = "easeInOutCubic", type = "bezier", points = { { 0.65, 0.05 }, { 0.36, 1.0 } } }
hyperwm.curve{ name = "linear", type = "bezier", points = { { 0.0, 0.0 }, { 1.0, 1.0 } } }
hyperwm.curve{ name = "almostLinear", type = "bezier", points = { { 0.5, 0.5 }, { 0.75, 1.0 } } }
hyperwm.curve{ name = "quick", type = "bezier", points = { { 0.15, 0.0 }, { 0.1, 1.0 } } }
hyperwm.curve{ name = "easy", type = "spring", stiffness = 238.1191, damping = 24.21279333, mass = 1.0 }

-- Animations of the animation tree, applied in order.
hyperwm.animation{ leaf = "global", enabled = true, speed = 10.0, bezier = "default" }
hyperwm.animation{ leaf = "border", enabled = true, speed = 5.39, bezier = "easeOutQuint" }
hyperwm.animation{ leaf = "windows", enabled = true, speed = 4.79, spring = "easy" }
hyperwm.animation{ leaf = "windowsIn", enabled = true, speed = 4.1, spring = "easy", style = "popin 87%" }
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
hyperwm.animation{ leaf = "zoomFactor", enabled = true, speed = 7.0, bezier = "quick" }

-- In safe mode (hyperwm --safe-mode or HYPERDE_SAFE_MODE=1) the launcher bind
-- starts the minimal hyperwm-run.
local launcher = hyperwm.safe_mode and "hyperwm-run" or "hyperwm-launcher"

-- Key bindings.
hyperwm.bind{ keys = "SUPER + Q", dispatcher = "exec", arg = "kitty" }
hyperwm.bind{ keys = "SUPER + C", dispatcher = "killactive" }
hyperwm.bind{ keys = "SUPER + M", dispatcher = "exec", arg = "command -v hyperwm-shutdown >/dev/null 2>&1 && hyperwm-shutdown || hyperctl dispatch exit" }
hyperwm.bind{ keys = "SUPER + E", dispatcher = "exec", arg = "dolphin" }
hyperwm.bind{ keys = "SUPER + V", dispatcher = "togglefloating" }
hyperwm.bind{ keys = "SUPER + R", dispatcher = "exec", arg = launcher }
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
hyperwm.bind{ keys = "XF86AudioRaiseVolume", dispatcher = "exec", arg = "wpctl set-volume -l 1 @DEFAULT_AUDIO_SINK@ 5%+", repeating = true, locked = true }
hyperwm.bind{ keys = "XF86AudioLowerVolume", dispatcher = "exec", arg = "wpctl set-volume @DEFAULT_AUDIO_SINK@ 5%-", repeating = true, locked = true }
hyperwm.bind{ keys = "XF86AudioMute", dispatcher = "exec", arg = "wpctl set-mute @DEFAULT_AUDIO_SINK@ toggle", repeating = true, locked = true }
hyperwm.bind{ keys = "XF86AudioMicMute", dispatcher = "exec", arg = "wpctl set-mute @DEFAULT_AUDIO_SOURCE@ toggle", repeating = true, locked = true }
hyperwm.bind{ keys = "XF86MonBrightnessUp", dispatcher = "exec", arg = "brightnessctl -e4 -n2 set 5%+", repeating = true, locked = true }
hyperwm.bind{ keys = "XF86MonBrightnessDown", dispatcher = "exec", arg = "brightnessctl -e4 -n2 set 5%-", repeating = true, locked = true }
hyperwm.bind{ keys = "XF86AudioNext", dispatcher = "exec", arg = "playerctl next", locked = true }
hyperwm.bind{ keys = "XF86AudioPause", dispatcher = "exec", arg = "playerctl play-pause", locked = true }
hyperwm.bind{ keys = "XF86AudioPlay", dispatcher = "exec", arg = "playerctl play-pause", locked = true }
hyperwm.bind{ keys = "XF86AudioPrev", dispatcher = "exec", arg = "playerctl previous", locked = true }

-- Three-finger horizontal swipes switch workspaces.
hyperwm.gesture{ fingers = 3, direction = "horizontal", action = "workspace" }

-- Window rules.
hyperwm.window_rule{ name = "suppress-maximize-events", suppress_event = "maximize", match = { class = ".*" } }
hyperwm.window_rule{ name = "fix-xwayland-drags", no_focus = true, match = { class = "^$", title = "^$", xwayland = true, float = true, fullscreen = false, pin = false } }
hyperwm.window_rule{ name = "move-hyperwm-run", move = "20 monitor_h-120", float = true, match = { class = "hyperwm-run" } }
