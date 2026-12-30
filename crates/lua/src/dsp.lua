-- SPDX-License-Identifier: BSD-3-Clause
-- Copyright notices: see NOTICE and LICENSES/.
--
-- hyperwm.dsp: helpers that return dispatcher functions, for binds
-- (hyperwm.bind("SUPER + Q", hyperwm.dsp.window.close())), gestures and
-- hyperwm.dispatch(f). Each helper checks its table and builds the
-- dispatcher call in HyperWM's classic syntax; the function it returns
-- runs hyperwm.dispatch(name, argument) and returns its results.
-- Any classic dispatcher is also reachable by name:
-- hyperwm.dsp.raw("movetoworkspace", "3") or hyperwm.dsp.movetoworkspace("3").

local dispatch = hyperwm.dispatch

local function call(name, arg)
  arg = arg or ""
  return function()
    return dispatch(name, arg)
  end
end

local function opts(t, fname)
  if t == nil then
    return {}
  end
  if type(t) ~= "table" then
    error(fname .. ": expected a table", 3)
  end
  return t
end

local function str(v)
  if v == nil then
    return nil
  end
  if type(v) == "boolean" then
    return v and "1" or "0"
  end
  return tostring(v)
end

-- "arg" plus ",window" when a window selector is given.
local function with_window(arg, window)
  window = str(window)
  if window == nil or window == "" then
    return arg
  end
  if arg == "" then
    return window
  end
  return arg .. "," .. window
end

local function action_word(a)
  if a == nil then
    return ""
  end
  if a == true then
    return "enable"
  end
  if a == false then
    return "disable"
  end
  return tostring(a)
end

local dsp = {}

function dsp.raw(name, arg)
  if type(name) ~= "string" then
    error("hyperwm.dsp.raw: expected a dispatcher name", 2)
  end
  return call(name, str(arg))
end

function dsp.exec_cmd(command, rules)
  if type(command) ~= "string" then
    error("hyperwm.dsp.exec_cmd: expected a command string", 2)
  end
  if rules ~= nil then
    if type(rules) == "table" then
      local parts = {}
      for _, r in ipairs(rules) do
        parts[#parts + 1] = tostring(r)
      end
      rules = table.concat(parts, "; ")
    end
    return call("exec", "[" .. tostring(rules) .. "] " .. command)
  end
  return call("exec", command)
end

function dsp.exec_raw(command)
  return call("execr", str(command))
end

function dsp.exit()
  return call("exit")
end

function dsp.reload_config()
  return call("reloadconfig")
end

function dsp.submap(name)
  return call("submap", str(name) or "reset")
end

function dsp.pass(t)
  t = opts(t, "hyperwm.dsp.pass")
  return call("pass", str(t.window) or "")
end

function dsp.send_shortcut(t)
  t = opts(t, "hyperwm.dsp.send_shortcut")
  return call("sendshortcut", with_window((str(t.mods) or "") .. "," .. (str(t.key) or ""), t.window))
end

function dsp.send_key_state(t)
  t = opts(t, "hyperwm.dsp.send_key_state")
  local arg = (str(t.mods) or "") .. "," .. (str(t.key) or "") .. "," .. (str(t.state) or "down")
  return call("sendkeystate", with_window(arg, t.window))
end

function dsp.layout(message)
  return call("layoutmsg", str(message))
end

function dsp.dpms(t)
  if type(t) ~= "table" then
    return call("dpms", action_word(t))
  end
  local arg = action_word(t.action)
  if t.monitor ~= nil then
    arg = (arg == "" and "toggle" or arg) .. " " .. str(t.monitor)
  end
  return call("dpms", arg)
end

function dsp.event(data)
  return call("event", str(data))
end

function dsp.global(name)
  return call("global", str(name))
end

function dsp.force_renderer_reload()
  return call("forcerendererreload")
end

function dsp.force_idle(seconds)
  return call("forceidle", str(seconds))
end

function dsp.release_input_capture()
  return call("releaseinputcapture")
end

function dsp.no_op()
  return call("noop")
end

function dsp.overview(t)
  if type(t) ~= "table" then
    return call("overview", str(t))
  end
  return call("overview", ((str(t.action) or "toggle") .. " " .. (str(t.monitor) or "")):gsub("%s+$", ""))
end

function dsp.home(t)
  if type(t) ~= "table" then
    return call("home", str(t))
  end
  return call("home", ((str(t.action) or "toggle") .. " " .. (str(t.monitor) or "")):gsub("%s+$", ""))
end

function dsp.focus(t)
  t = opts(t, "hyperwm.dsp.focus")
  if t.direction ~= nil then
    return call("movefocus", str(t.direction))
  elseif t.monitor ~= nil then
    return call("focusmonitor", str(t.monitor))
  elseif t.workspace ~= nil then
    if t.on_current_monitor then
      return call("focusworkspaceoncurrentmonitor", str(t.workspace))
    end
    return call("workspace", str(t.workspace))
  elseif t.window ~= nil then
    return call("focuswindow", str(t.window))
  elseif t.urgent_or_last then
    return call("focusurgentorlast")
  elseif t.last then
    return call("focuscurrentorlast")
  end
  error("hyperwm.dsp.focus: expected one of direction, monitor, workspace, window, urgent_or_last, last", 2)
end

dsp.cursor = {}

function dsp.cursor.move_to_corner(t)
  t = opts(t, "hyperwm.dsp.cursor.move_to_corner")
  return call("movecursortocorner", with_window(str(t.corner) or "0", t.window))
end

function dsp.cursor.move(t)
  t = opts(t, "hyperwm.dsp.cursor.move")
  return call("movecursor", (str(t.x) or "0") .. " " .. (str(t.y) or "0"))
end

dsp.group = {}

function dsp.group.toggle(t)
  t = opts(t, "hyperwm.dsp.group.toggle")
  return call("togglegroup", str(t.window) or "")
end

function dsp.group.next(t)
  t = opts(t, "hyperwm.dsp.group.next")
  return call("changegroupactive", with_window("f", t.window))
end

function dsp.group.prev(t)
  t = opts(t, "hyperwm.dsp.group.prev")
  return call("changegroupactive", with_window("b", t.window))
end

function dsp.group.active(t)
  t = opts(t, "hyperwm.dsp.group.active")
  return call("changegroupactive", with_window(str(t.index) or "f", t.window))
end

function dsp.group.move_window(t)
  t = opts(t, "hyperwm.dsp.group.move_window")
  return call("movegroupwindow", (t.forward == false) and "b" or "f")
end

function dsp.group.lock(t)
  t = opts(t, "hyperwm.dsp.group.lock")
  return call("lockgroups", action_word(t.action))
end

function dsp.group.lock_active(t)
  t = opts(t, "hyperwm.dsp.group.lock_active")
  return call("lockactivegroup", with_window(action_word(t.action), t.window))
end

dsp.window = {}

function dsp.window.close(t)
  t = opts(t, "hyperwm.dsp.window.close")
  if t.window ~= nil then
    return call("closewindow", str(t.window))
  end
  return call("killactive")
end

function dsp.window.kill(t)
  t = opts(t, "hyperwm.dsp.window.kill")
  if t.window ~= nil then
    return call("killwindow", str(t.window))
  end
  return call("forcekillactive")
end

function dsp.window.signal(t)
  t = opts(t, "hyperwm.dsp.window.signal")
  if t.window ~= nil then
    return call("signalwindow", str(t.window) .. "," .. (str(t.signal) or ""))
  end
  return call("signal", str(t.signal))
end

function dsp.window.float(t)
  t = opts(t, "hyperwm.dsp.window.float")
  local a = action_word(t.action)
  local name = "togglefloating"
  if a == "enable" or a == "on" or a == "set" then
    name = "setfloating"
  elseif a == "disable" or a == "off" or a == "unset" then
    name = "settiled"
  end
  return call(name, str(t.window) or "")
end

function dsp.window.fullscreen(t)
  t = opts(t, "hyperwm.dsp.window.fullscreen")
  local arg = (str(t.mode) or "0") .. " " .. (str(t.action) or "toggle")
  if t.layout_aware ~= nil then
    arg = arg .. " layout_aware=" .. tostring(t.layout_aware == true)
  end
  return call("fullscreen", with_window(arg, t.window))
end

function dsp.window.fullscreen_state(t)
  t = opts(t, "hyperwm.dsp.window.fullscreen_state")
  local arg = (str(t.internal) or "-1") .. " " .. (str(t.client) or "-1") .. " " .. (str(t.action) or "toggle")
  return call("fullscreenstate", with_window(arg, t.window))
end

function dsp.window.pseudo(t)
  t = opts(t, "hyperwm.dsp.window.pseudo")
  return call("pseudo", with_window(action_word(t.action), t.window))
end

function dsp.window.move(t)
  t = opts(t, "hyperwm.dsp.window.move")
  if t.workspace ~= nil then
    local name = t.follow == false and "movetoworkspacesilent" or "movetoworkspace"
    return call(name, with_window(str(t.workspace), t.window))
  elseif t.direction ~= nil then
    return call("movewindow", with_window(str(t.direction), t.window))
  elseif t.monitor ~= nil then
    return call("movewindow", with_window("mon:" .. str(t.monitor), t.window))
  elseif t.x ~= nil or t.y ~= nil then
    local arg = (t.exact and "exact " or "") .. (str(t.x) or "0") .. " " .. (str(t.y) or "0")
    if t.window ~= nil then
      return call("movewindowpixel", arg .. "," .. str(t.window))
    end
    return call("moveactive", arg)
  elseif t.into_group ~= nil then
    return call("moveintogroup", with_window(str(t.into_group), t.window))
  elseif t.out_of_group ~= nil then
    return call("moveoutofgroup", with_window(t.out_of_group == true and "" or str(t.out_of_group), t.window))
  end
  error("hyperwm.dsp.window.move: expected one of workspace, direction, monitor, x/y, into_group, out_of_group", 2)
end

function dsp.window.swap(t)
  t = opts(t, "hyperwm.dsp.window.swap")
  if t.next then
    return call("swapnext", with_window("next", t.window))
  elseif t.prev then
    return call("swapnext", with_window("prev", t.window))
  end
  return call("swapwindow", with_window(str(t.direction or t.target) or "", t.window))
end

function dsp.window.center(t)
  t = opts(t, "hyperwm.dsp.window.center")
  return call("centerwindow", str(t.window) or "")
end

function dsp.window.cycle_next(t)
  t = opts(t, "hyperwm.dsp.window.cycle_next")
  local parts = {}
  if t.prev then
    parts[#parts + 1] = "prev"
  end
  if t.tiled then
    parts[#parts + 1] = "tiled"
  elseif t.floating then
    parts[#parts + 1] = "floating"
  end
  return call("cyclenext", with_window(table.concat(parts, " "), t.window))
end

function dsp.window.tag(t)
  t = opts(t, "hyperwm.dsp.window.tag")
  local arg = str(t.tag) or ""
  if t.window ~= nil then
    arg = arg .. " " .. str(t.window)
  end
  return call("tagwindow", arg)
end

function dsp.window.clear_tags(t)
  t = opts(t, "hyperwm.dsp.window.clear_tags")
  return call("cleartags", str(t.window) or "")
end

function dsp.window.toggle_swallow()
  return call("toggleswallow")
end

function dsp.window.pin(t)
  t = opts(t, "hyperwm.dsp.window.pin")
  return call("pin", with_window(action_word(t.action), t.window))
end

function dsp.window.bring_to_top()
  return call("bringactivetotop")
end

function dsp.window.alter_zorder(t)
  t = opts(t, "hyperwm.dsp.window.alter_zorder")
  return call("alterzorder", with_window(str(t.mode) or "top", t.window))
end

function dsp.window.set_prop(t)
  t = opts(t, "hyperwm.dsp.window.set_prop")
  return call("setprop", (str(t.window) or "active") .. " " .. (str(t.prop) or "") .. " " .. (str(t.value) or ""))
end

function dsp.window.deny_from_group(t)
  t = opts(t, "hyperwm.dsp.window.deny_from_group")
  return call("denywindowfromgroup", action_word(t.action))
end

function dsp.window.drag()
  return call("mouse", "movewindow")
end

function dsp.window.resize(t)
  if t == nil then
    return call("mouse", "resizewindow")
  end
  t = opts(t, "hyperwm.dsp.window.resize")
  local arg = (t.exact and "exact " or "") .. (str(t.x) or "0") .. " " .. (str(t.y) or "0")
  if t.window ~= nil then
    return call("resizewindowpixel", arg .. "," .. str(t.window))
  end
  return call("resizeactive", arg)
end

-- dsp.workspace is a table of helpers; called itself it switches to a
-- workspace (the classic `workspace` dispatcher).
dsp.workspace = setmetatable({}, {
  __call = function(_, ws)
    return call("workspace", str(ws))
  end,
})

function dsp.workspace.rename(t)
  t = opts(t, "hyperwm.dsp.workspace.rename")
  local arg = str(t.workspace) or ""
  if t.name ~= nil then
    arg = arg .. " " .. str(t.name)
  end
  return call("renameworkspace", arg)
end

function dsp.workspace.change_id(t)
  t = opts(t, "hyperwm.dsp.workspace.change_id")
  return call("changeworkspaceid", (str(t.workspace) or "") .. " " .. (str(t.id) or ""))
end

function dsp.workspace.move(t)
  t = opts(t, "hyperwm.dsp.workspace.move")
  if t.workspace ~= nil then
    return call("moveworkspacetomonitor", str(t.workspace) .. " " .. (str(t.monitor) or ""))
  end
  return call("movecurrentworkspacetomonitor", str(t.monitor) or "")
end

function dsp.workspace.swap_monitors(t)
  t = opts(t, "hyperwm.dsp.workspace.swap_monitors")
  return call("swapactiveworkspaces", (str(t.monitor1) or "") .. " " .. (str(t.monitor2) or ""))
end

function dsp.workspace.toggle_special(name)
  if type(name) == "table" then
    name = name.name
  end
  return call("togglespecialworkspace", str(name) or "")
end

-- Any other name: the classic dispatcher of that name, with its argument.
setmetatable(dsp, {
  __index = function(_, name)
    if type(name) ~= "string" then
      return nil
    end
    return function(arg)
      return call(name, str(arg))
    end
  end,
})

hyperwm.dsp = dsp
