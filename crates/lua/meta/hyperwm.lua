-- SPDX-License-Identifier: BSD-3-Clause
-- Copyright notices: see NOTICE and LICENSES/.
--
-- LuaLS annotations of the configuration side of HyperWM's Lua API
-- (docs/SCRIPTING.md, docs/CONFIG.md): the API of hyperwm.lua, its modules in
-- hyperwm.lua.d/ and the packaged defaults. Add this directory to the language
-- server's workspace.library; the file is never run.

---@meta

---The API table; it is read-only (adding a field is an error).
---@class hyperwm
---@field safe_mode boolean true when HyperWM runs in safe mode (only the packaged defaults load)
hyperwm = {}

---Sets options; nested tables name them (`general = { border_size = 2 }`).
---@param options table
function hyperwm.config(options) end

---The value of an option (`"general.border_size"` or `"general:border_size"`).
---While the files load: the value the files evaluated before set (the current
---file's latest write, else the strongest lower file), else the built-in.
---@param name string
---@return any value
---@return string? error
function hyperwm.get_config(name) end

---A dispatcher function (a `hyperwm.dsp` helper's result) or any function.
---@alias hyperwm.Action fun(): any

---Adds a bind: `(keys, action [, opts])` or one table with the fields of a
---bind entry.
---@param keys string|table
---@param action? hyperwm.Action|string
---@param opts? table
---@return boolean ok
---@return string? error
function hyperwm.bind(keys, action, opts) end

---Removes the binds of a key string (`"SUPER + Q"`): the same as
---`hyperwm.remove("binds", { keys = keys })`. `"all"` is not supported.
---@param keys string
---@return boolean ok
---@return string? error
function hyperwm.unbind(keys) end

---Removes the entries of a list that match an identity, from the lower
---layers (packaged defaults, higher-numbered modules) and from the same file
---before the call: `{ keys = "SUPER + Q", submap = "" }`, `{ name = "x" }`,
---`{ output = "DP-1" }`. An unknown list or identity field removes nothing.
---@param list string
---@param identity table
---@return boolean ok
---@return string? error
function hyperwm.remove(list, identity) end

---Drops every entry of a list from the lower layers and from the same file
---before the call.
---@param list string
---@return boolean ok
---@return string? error
function hyperwm.reset_list(list) end

---Makes the binds of `fn` belong to a submap.
---@param name string
---@param reset_or_fn string|fun()
---@param fn? fun()
function hyperwm.define_submap(name, reset_or_fn, fn) end

---Runs a dispatcher in the classic syntax, or a dispatcher function. While the
---files load, the dispatcher is queued and runs after the load.
---@param name_or_fn string|hyperwm.Action
---@param argument? any
---@return boolean ok
---@return string? error
function hyperwm.dispatch(name_or_fn, argument) end

---Runs a shell command (the `exec` dispatcher); queued while the files load.
---@param command string
---@return boolean ok
function hyperwm.exec_cmd(command) end

---The compositor's version.
---@return string
function hyperwm.version() end

---Adds an entry to a list by its name (`binds`, `window_rules`, ...; the old
---dashed names are accepted).
---@param list string
---@param entry table
---@return boolean ok
---@return string? error
function hyperwm.add(list, entry) end

---@param entry table fields of the list `monitors`
function hyperwm.monitor(entry) end
---@param entry table fields of the list `devices`
function hyperwm.device(entry) end
---@param entry table fields of the list `curves`
function hyperwm.curve(entry) end
---@param entry table fields of the list `curves`
function hyperwm.bezier(entry) end
---@param entry table fields of the list `animations`
function hyperwm.animation(entry) end
---@param entry table fields of the list `gestures`; `action` may be a function
function hyperwm.gesture(entry) end
---@param entry table fields of the list `window_rules`
function hyperwm.window_rule(entry) end
---@param entry table fields of the list `layer_rules`
function hyperwm.layer_rule(entry) end
---@param entry table fields of the list `workspace_rules`
function hyperwm.workspace_rule(entry) end
---@param entry table fields of the list `exec`; an optional `name` lets other files replace or remove it
function hyperwm.exec(entry) end
---@param entry table fields of the list `permissions`
function hyperwm.permission(entry) end

---@param name_or_entry string|table
---@param value? string
---@param dbus? boolean
function hyperwm.env(name_or_entry, value, dbus) end

---Helpers that return dispatcher functions; any other name is the classic
---dispatcher of that name (`hyperwm.dsp.movetoworkspace("3")`).
---@class hyperwm.dsp
---@field cursor table
---@field group table
---@field window table
---@field workspace table|fun(ws: any): hyperwm.Action
---@field [string] fun(argument?: any): hyperwm.Action
hyperwm.dsp = {}

---@param name string
---@param argument? any
---@return hyperwm.Action
function hyperwm.dsp.raw(name, argument) end

---@param command string
---@param rules? string|string[]
---@return hyperwm.Action
function hyperwm.dsp.exec_cmd(command, rules) end

---@param opts { direction?: string, monitor?: string, workspace?: any, on_current_monitor?: boolean, window?: string, urgent_or_last?: boolean, last?: boolean }
---@return hyperwm.Action
function hyperwm.dsp.focus(opts) end

---@param name? string
---@return hyperwm.Action
function hyperwm.dsp.submap(name) end

---@return hyperwm.Action
function hyperwm.dsp.exit() end

---@return hyperwm.Action
function hyperwm.dsp.reload_config() end

---@return hyperwm.Action
function hyperwm.dsp.no_op() end
