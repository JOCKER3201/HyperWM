# Lua in HyperWM

HyperWM's settings are Lua files: `hyperwm.lua`, its modules in `hyperwm.lua.d/`, and the packaged defaults
(docs/CONFIG.md). A file is a script, so it holds more than values: rules and binds written as code, binds whose
action is a Lua function, conditional settings, event handlers and timers. The same engine runs code on demand
through `hyperctl eval` and `hyperctl repl`. The language is Lua 5.5 (mlua 0.12.3, vendored); the API keeps the shape
of the reference Lua configuration this compositor follows, with the global table named `hyperwm`.

Sections 1 to 5 cover the engine and the configuration side; section 6 the objects of the compositor in Lua
(windows, workspaces, monitors, layers, groups), events, queries, notifications, timers and layouts. Settings that
code makes after the load go through the runtime layer that `hyperctl keyword` also uses (docs/KEYWORD.md).

## 1. Where Lua code comes from

The planned files of one generation (docs/CONFIG.md sections 1 and 2): the packaged `hyperwm.lua` (in a HyperDE
session HyperDE's packaged `hyperde/hyperwm.lua` in its place); the modules of `hyperwm.lua.d/`; the main file
`hyperwm.lua`. `--config FILE` (or
`$HYPERWM_CONFIG`) names another main file, whose modules are in `FILE.d/`. Shared code goes into
`hyperwm.lua.d/lib/` and is loaded with `require` (section 2). Safe mode loads only the packaged files, and
`hyperwm.safe_mode` tells the code so.

```lua
-- ~/.config/HyperDE/hyperwm.lua.d/20-rules.lua
hyperwm.window_rule{ name = "pip", match = { class = "^(mpv)$" }, float = true, size = "640 360" }
```

There is no key that lists scripts: every planned file is an entry point. A script outside the settings directory is loaded
with a `require("/absolute/path")` line in one of those files.

## 2. When the code runs

- The files run, weakest first, in every generation: at startup and at every reload. Every generation gets a fresh
  Lua state, and the old state stays live until the new one is committed. A file runs in an environment of its own
  (no global reaches another file); `hyperwm.get_config` reads what the lower ranks set so far.
- The watcher reloads when a planned file, a required helper, the target of a symlink among them, or the module
  directory changes (docs/CONFIG.md section 8). `misc:disable_autoreload` turns it off; `hyperctl reload` always works.
- A syntax error, a Lua error, a time-out or a file check that fails makes the file a failed file
  (`file:line: message` in `hyperctl configerrors`, the error overlay and a notification): it is skipped at startup
  and keeps its last good plain settings on a reload, while every other file runs (docs/CONFIG.md section 7). An error
  in the arguments of an API function is a configuration error with the position of the call, and the file goes on.
- A file runs for at most 1.5 s (a watchdog checks every 10,000 VM instructions) and a generation for at most 3 s.
- `require(name)` loads `lib/name.lua` of the layer's `.d` directory; `hyperwm.lua` may also name relative, `~/` and
  absolute paths. It never loads a planned file (docs/CONFIG.md section 5). A helper runs once per requiring file.
- `dispatch`, `exec_cmd` and notifications that a file calls while it is evaluated are queued and run after the
  commit; `hyperwm.dispatch("reloadconfig")` (or `hyperwm.dsp.reload_config()`) in a file is a configuration error
  (`cannot reload the configuration while it loads`) and reloads nothing. From `eval` or a callback the dispatcher reloads as usual,
  after the Lua code that asked for it has returned.
- Handlers and timers registered by the files belong to the generation's state and go with it at the next generation.

## 3. What code sets, and how long it stays

A file's `hyperwm.config{...}`, list functions and removals are the file's writes: they are recorded with their file
and line and layered by rank (docs/CONFIG.md). Code that runs after the load (a bind's or gesture's function, an
event handler, a timer) and `hyperctl eval` set values in the configuration manager's runtime layer
(crate::config::runtime), never in a file:

| set by | runtime source | stays |
|---|---|---|
| a bind's or a gesture's Lua function, an event handler, a timer | `Callback` | until an explicit reload, or until the files change the same key |
| `hyperctl eval`, `hyperctl repl` | `Eval` | the same |
| `hyperctl keyword` | `Keyword` | the same |

The effective value of an option is the keyword value, else the eval value, else the callback value, else the
files'. The entries of a list are the files', then the callback ones, the eval ones and the keyword ones, each in the
order they were made. A runtime entry that uses a Lua function is dropped at every reload and listed in
`configerrors` (docs/CONFIG.md section 4).

The Lua state: one state on the compositor's thread. At every reload the engine builds a fresh one, and the old one
is dropped after the commit.

## 4. The `hyperwm` table (configuration side)

Values cross between Lua and the compositor as booleans, integers, floats, strings and tables; a table that is a
sequence is a list, any other table has named fields.

### Options

```lua
hyperwm.config({
  general = { border_size = 2, gaps_in = 5, col = { active_border = { colors = { "rgba(33ccffee)", "rgba(00ff99ee)" }, angle = 45 } } },
  decoration = { rounding = 8, blur = { passes = 2 } },
})
local size = hyperwm.get_config("general.border_size")   -- or "general:border_size"; nil and a message when unknown
```

Nested tables name the option (`general = { border_size = 2 }` is `general:border_size`); a table that is the value of
an option is taken as the value. Values take the classic forms of `hyperctl keyword`: numbers, booleans, strings,
colours (`"rgba(RRGGBBAA)"`, `0xAARRGGBB`), gradients as a list (`{ "rgba(..)", "rgba(..)", "45deg" }`) or as
`{ colors = {...}, angle = 45 }`, vectors as `{ 1, 2 }` or `{ x = 1, y = 2 }`, gaps as `{ 5, 10, 5, 10 }` or
`{ top = 5, right = 10, bottom = 5, left = 10 }`. An unknown key or a bad value is a configuration error.

### Lists

Each function adds one entry with the fields of the list of the same name (the field tables of the "Lists" part of
the key reference in docs/CONFIG.md; the layouts are in crates/config/src/schema/lists.rs):

| function | list |
|---|---|
| `hyperwm.bind` | `binds` |
| `hyperwm.window_rule` | `window_rules` |
| `hyperwm.layer_rule` | `layer_rules` |
| `hyperwm.workspace_rule` | `workspace_rules` |
| `hyperwm.monitor` | `monitors` |
| `hyperwm.device` | `devices` |
| `hyperwm.gesture` | `gestures` |
| `hyperwm.animation` | `animations` |
| `hyperwm.curve`, `hyperwm.bezier` | `curves` |
| `hyperwm.env` (`name, value [, dbus]` or a table) | `env` |
| `hyperwm.exec` | `exec` |
| `hyperwm.permission` | `permissions` |
| `hyperwm.add(list, table)` | any list by its name |

They return `true`, or `false` and the error (which is also a configuration error).

```lua
hyperwm.window_rule({ name = "pip", match = { class = "^(mpv)$" }, float = true, size = "640 360" })
hyperwm.workspace_rule({ workspace = "1", monitor = "DP-1", default = true })
hyperwm.curve({ name = "smooth", type = "bezier", points = { 0.25, 0.1, 0.25, 1.0 } })
hyperwm.animation({ leaf = "windows", enabled = true, speed = 4, bezier = "smooth" })
```

### Binds

```lua
hyperwm.bind("SUPER + Q", "exec kitty")                                   -- classic dispatcher syntax
hyperwm.bind("SUPER + C", hyperwm.dsp.window.close())                     -- a dispatcher helper
hyperwm.bind("SUPER + J", function() hyperwm.dispatch("movefocus", "d") end, { repeating = true, description = "down" })
hyperwm.bind({ keys = "SUPER + M", dispatcher = "exit" })                 -- the list entry's fields
hyperwm.define_submap("resize", "reset", function()
  hyperwm.bind("escape", hyperwm.dsp.submap("reset"))
end)
```

The third argument takes the fields of a bind entry (`repeating`, `locked`, `release`, `long_press`, `mouse`,
`description` or `desc`, `submap`, ...). A bind whose action is a Lua function runs the dispatcher `lua` with the
function's id as its argument (it shows so in `hyperctl binds`); a gesture's `action` may be a function the same way.
A function runs with a budget of 100 ms; an error fails the bind and is logged.

`hyperwm.unbind("SUPER + Q")` (or the classic `"SUPER, Q"`) is `hyperwm.remove("binds", { keys = "SUPER + Q" })`: it
removes the binds of that key string made before it, from the lower layers (the packaged defaults included) and from
the same file. Called after the load, by `eval` or a callback, it is a runtime operation that lasts until an explicit
reload. `unbind("all")` is not supported: list the key strings, or use `hyperwm.reset_list("binds")`.

### Removing and resetting

```lua
hyperwm.remove("window_rules", { name = "pip" })       -- the identity fields of the list (docs/CONFIG.md)
hyperwm.remove("monitors", { output = "DP-1" })
hyperwm.reset_list("animations")                       -- drops every entry of lower ranks and earlier ones here
```

Both return `true`, or `false` and the error (an unknown list or identity field removes nothing).
`hyperwm.safe_mode` is a read-only boolean.

### Dispatchers

```lua
hyperwm.dispatch("workspace", "3")        -- true, or false and the error
hyperwm.dispatch(hyperwm.dsp.focus({ direction = "left" }))
hyperwm.exec_cmd("foot")
```

`hyperwm.dsp` holds helpers that return dispatcher functions (crates/lua/src/dsp.lua): `exec_cmd(cmd [, rules])`,
`exec_raw`, `exit`, `reload_config`, `submap`, `pass`, `send_shortcut`, `send_key_state`, `layout`, `dpms`, `event`,
`global`, `force_renderer_reload`, `force_idle`, `release_input_capture`, `no_op`, `focus{direction | monitor |
workspace [, on_current_monitor] | window | urgent_or_last | last}`, `overview`, `home`; `cursor.move_to_corner`,
`cursor.move`; `group.toggle`, `next`, `prev`, `active`, `move_window`, `lock`, `lock_active`; `window.close`, `kill`,
`signal`, `float`, `fullscreen`, `fullscreen_state`, `pseudo`, `move{workspace [, follow] | direction | monitor | x, y
| into_group | out_of_group}`, `swap`, `center`, `cycle_next`, `tag`, `clear_tags`, `toggle_swallow`, `pin`,
`bring_to_top`, `alter_zorder`, `set_prop`, `deny_from_group`, `drag`, `resize`; `workspace(ws)` itself and
`workspace.rename`, `change_id`, `move`, `swap_monitors`, `toggle_special`. Every other classic dispatcher is
`hyperwm.dsp.<name>(argument)` or `hyperwm.dsp.raw(name, argument)`.

### Other

`hyperwm.version()`; `print(...)` writes to the compositor's log (and into the reply of `eval` and `repl`).

## 5. `hyperctl eval` and `hyperctl repl`

`hyperctl eval <code>` runs the code in the engine's state (globals stay between requests). An expression is evaluated
as `return <code>`. The reply is what the code printed and returned (values tab-separated), `ok` when there is
neither, and `error: <message>` for an error (hyperctl's exit status 7); configuration errors made by the code are
`error:` lines of the reply. Eval has a budget of 250 ms.

`hyperctl repl` is hyperctl's interactive mode: every line is a `repl <code>` request; a syntax error is
`error: 3 <message>`, and when the message ends in `<eof>` the line is incomplete and hyperctl reads the next one into
the same chunk. `hyperctl repl <code>` runs one line.

## 6. Events, queries, objects, notifications, timers, layouts

This part of the API reads and drives the compositor's state: `hyperwm.on`, the `hyperwm.get_*` queries, the window,
workspace, monitor, layer surface and group objects, `hyperwm.notification`, `hyperwm.timer` and `hyperwm.layout`.

The code lives in `crates/lua/src/{events,query,objects,notify,timer,layout}.rs`.
The compositor compiles these files (they use its state directly) as
`hyperwm_compositor::lua::bindings::*`, behind the cargo feature `lua-api`;
each file's `register(lua, api)` adds its part to the `hyperwm` table of every
new Lua state, and `events::reset`, `timer::reset` and `layout::reset` are the
engine's reset hooks (see section 6.7).

All callbacks run on the compositor's thread, inside the engine's protection:
a callback that runs longer than its budget is stopped, and an error never
stops the compositor.

### 6.1 Objects

Windows, workspaces, monitors, layer surfaces and groups are Lua userdata
that hold a weak reference to the compositor's object. Every field read
reads the live state; when the object is gone every field reads `nil` and
`tostring` prints `hyperwm.Window(expired)`. Two values of the same object
compare equal (`==`), whichever query or event produced them. Objects are
read only: assigning a field raises `attempt to modify read-only hyperwm
object`. Methods are called with `:`.

The fields carry the data of the `j/` IPC replies under snake_case names
(the IPC reply's key in parentheses where it differs).

#### Window

| field | value |
|---|---|
| `address` | `"0x..."`, as the clients reply prints it |
| `mapped`, `hidden`, `visible`, `accepts_input` (`acceptsInput`) | booleans |
| `at`, `size` | `{ x, y }`, integers, the goal position and size |
| `workspace`, `monitor` | objects |
| `floating`, `pinned`, `pin_fullscreened`, `allowed_over_fullscreen`, `xwayland` | booleans |
| `class`, `title`, `initial_class`, `initial_title` | strings |
| `pid` | integer |
| `fullscreen`, `fullscreen_client` | the internal and the client fullscreen mode (0 none, 1 maximized, 2 fullscreen, 3 both) |
| `fullscreen_handler` | the name of the window's fullscreen handler |
| `group` | the window's group object, or nil |
| `tags` | the window's tags (dynamic tags end in `*`) |
| `swallowing` | the window it swallows, or nil |
| `focus_history_id` (`focusHistoryID`) | 0 for the most recently focused, -1 when not in the history |
| `inhibiting_idle` (`inhibitingIdle`) | boolean |
| `xdg_tag`, `xdg_description` | the toplevel's tag and description, or nil |
| `content_type` | `none`, `photo`, `video` or `game` |
| `stable_id` | hexadecimal string |
| `active` | whether it is the focused window |
| `tearing_hint` | boolean |
| `layout` | for a tiled window: `{ name }` (the tiled layout's name), plus `is_master`, `perc_master`, `perc_size` in the master layout and `column = { index, width, windows }`, `index_in_column` in the scrolling layout; nil for a floating window |

#### Workspace

| field | value |
|---|---|
| `name`, `addressable_name` (`address`) | strings |
| `id` | the numbered id, nil for a named workspace |
| `monitor` | object |
| `windows` | the number of windows |
| `visible`, `special`, `active`, `has_urgent` | booleans (`active`: shown on its monitor, as its regular or its special workspace) |
| `fullscreen_mode`, `has_fullscreen` (`hasfullscreen`) | the fullscreen mode on it, and whether it has a fullscreen window |
| `is_persistent` (`ispersistent`), `is_empty` | booleans |
| `tiled_layout` (`tiledLayout`) | the tiled layout's name |
| `last_window` (`lastwindow`), `fullscreen_window` | objects or nil |
| `groups` | the number of groups |

Methods: `ws:get_windows()` (every window on it, mapped or not),
`ws:get_groups()` (the groups with a member on it, each once).

#### Monitor

| field | value |
|---|---|
| `id`, `name`, `description`, `make`, `model`, `serial` | as in the monitors reply |
| `width`, `height`, `physical_width`, `physical_height`, `x`, `y` | integers |
| `refresh_rate`, `scale` | numbers |
| `position` | `{ x, y }`; `size` and `mode` are `{ width, height }`, `mode` with `refresh_rate` |
| `active_workspace`, `active_special_workspace` | objects or nil |
| `transform` | the output transform (0 to 7) |
| `dpms_status`, `enabled`, `vrr_active`, `is_mirror`, `focused` | booleans |
| `mirrors` | the monitors that mirror it |
| `available_modes` | `{ width, height, refresh_rate, preferred }` for each mode |
| `cm` | the color management preset |
| `reserved` | `{ top, right, bottom, left }` |
| `hardware_details` | `{ backend, hdr, chroma, bt2020, vrr_capable }` |

Methods: `mon:set_workspace(selector_or_workspace)` shows a regular workspace
on the monitor (created when it does not exist; a special workspace selector
does nothing); `mon:set_special_workspace(name_or_workspace)` shows a special
workspace (a bare name is `special:<name>`), and `nil` hides the shown one.

#### Layer surface

`address`, `x`, `y`, `w`, `h`, `namespace`, `pid`, `monitor`, `mapped`,
`layer` (0 background, 1 bottom, 2 top, 3 overlay), `keyboard_interactivity`,
`above_fullscreen`, `alpha`.

#### Group

Fields: `locked`, `denied`, `size`, `current_index` (1-based), `current`,
`members`. Methods: `group:add(window [, index])` (index 1 to size + 1; an
error when the group is denied or the window cannot join it),
`group:remove(window_or_index)`.

### 6.2 Queries

| function | result |
|---|---|
| `hyperwm.get_windows([filters])` | the mapped windows in the clients reply's order; `filters` is `{ monitor, workspace, floating, mapped, class, title, tag }` (`mapped = false` lists unmapped ones; `class` and `title` match exactly; `tag` matches a tag exactly, `negative:<tag>` the windows without it) |
| `hyperwm.get_window(selector)` | a window selector (`class:...`, `title:...`, `address:0x...`, `pid:...`, `activewindow`, ...) or a window |
| `hyperwm.get_active_window()`, `get_urgent_window()`, `get_last_window()` | the focused window, the first urgent one, the most recently focused mapped one other than the focused |
| `hyperwm.get_workspaces()` | every workspace |
| `hyperwm.get_workspace(selector)` | an existing workspace (`3`, `name:web`, `special:scratch`, `+1`, ...) |
| `hyperwm.get_active_workspace([monitor])`, `get_active_special_workspace([monitor])` | of the focused monitor, or of the given one |
| `hyperwm.get_last_workspace([monitor])` | the workspace before the active one (in that monitor's history) |
| `hyperwm.get_workspace_windows(selector)` | the mapped windows of a workspace |
| `hyperwm.get_monitors([{ all = true }])` | the monitors (`all`: with the disabled ones) |
| `hyperwm.get_monitor(selector)` | a monitor by name, id, description or direction, relative to the focused one |
| `hyperwm.get_active_monitor()`, `get_monitor_at(x, y)` (or `{ x, y }`), `get_monitor_at_cursor()` | |
| `hyperwm.get_layers([{ monitor, namespace }])` | the layer surfaces by monitor and level |
| `hyperwm.get_cursor_pos()` | `{ x, y }` in the layout, nil without a pointer |
| `hyperwm.get_current_submap()` | the submap's name, empty for the default one |
| `hyperwm.get_devices()` | the input devices as plain tables: `address`, `type` (`pointer`, `keyboard`, `tablet`, `touch`), `name`; keyboards also `main` and `active_keymap`, pointers `scroll_factor` |

An object works wherever a selector does. A selector that names nothing
gives nil; an argument of the wrong type is an error.

### 6.3 Events

`hyperwm.on(event, function)` subscribes `function` and returns a
subscription with `sub:remove()` and `sub:is_active()`. An unknown event name
is an error that lists the known ones. Handlers of an event run in the order
they subscribed, each with a budget of 50 ms. An error in a handler is a
configuration error, reported once per message and subscription; the other
handlers still run. Like every configuration error, it is listed by
`hyperctl configerrors` when it happens while the configuration loads (the
files run, then `config.reloaded` fires); after the load it pops a
"Runtime error in config" notification instead and the list is unchanged.
The same holds for the errors of timers and of layouts written in Lua. A
handler that is running is not called again from inside itself; a change
it makes to its window (a `window.update_state` handler that floats or tiles
the window) arrives as the next event, after the handler returned.

| event | arguments |
|---|---|
| `window.open` | window (mapped, its rules applied) |
| `window.open_early` | window (before its rules) |
| `window.close` | window (unmapped) |
| `window.destroy` | window (usually expired already) |
| `window.kill` | window (asked to close) |
| `window.active` | window or nil, the focus reason (a number) |
| `window.urgent`, `window.title`, `window.class`, `window.pin`, `window.fullscreen`, `window.update_rules`, `window.bell` | window |
| `window.update_state` | window, `{ float = bool?, pin = bool? }` (only what changed) |
| `window.move_to_workspace` | window, workspace |
| `window.minimize` | window, minimized (boolean) |
| `layer.opened`, `layer.closed` | layer surface |
| `monitor.added`, `monitor.removed`, `monitor.focused` | monitor |
| `monitor.layout_changed` | none |
| `workspace.active` | workspace |
| `workspace.special_active` | workspace or nil, monitor |
| `workspace.created`, `workspace.created_early`, `workspace.removed` | workspace |
| `workspace.move_to_monitor` | workspace, monitor |
| `config.reloaded` | none |
| `config.unload` | none (before a reload, and when the compositor exits) |
| `config.props_refreshed` | whether the refresh ran as scheduled (boolean) |
| `keybinds.submap` | the submap's name |
| `screenshare.state` | active (boolean), type (number), name |
| `hyperwm.start`, `hyperwm.shutdown` | none |
| `input.keyboard.key` | xkb keycode, time (ms), state (0 released, 1 pressed) |

The custom events the compositor's event bus offers can be subscribed to by
their names too; their arguments are the event's values.

### 6.4 Notifications

`hyperwm.notification.create{ text, duration, icon?, color?, font_size? }`
shows a notification on the compositor's notification overlay (the one
`hyperctl notify` uses) and returns a notification object. `duration` (or
`timeout`, `time`) is in milliseconds; `icon` is a name (`warning`/`warn`,
`info`, `hint`, `error`/`err`, `confused`/`question`, `ok`, `none`) or a
number 0 to 6; `color` is a number `0xAARRGGBB` or color text
(`rgba(...)`, `rgb(...)`, `0x...`); `font_size` defaults to 13.
`hyperwm.notification.get()` lists the shown notifications, oldest first.

The object's methods: `pause()`, `resume()`, `set_paused(bool)`,
`is_paused()`, `set_text(text)`, `set_timeout(ms)` (restarts the countdown),
`set_color(color)`, `set_icon(icon)`, `set_font_size(size)`, `dismiss()`,
`get_text()`, `get_timeout()`, `get_color()`, `get_icon()`,
`get_font_size()`, `get_elapsed()`, `get_elapsed_since_creation()`,
`is_alive()`. The getters return nil once the notification is gone. An
object pauses at most once; when it is collected it resumes what it paused.

### 6.5 Timers

`hyperwm.timer(function, { timeout = ms, type = "oneshot" | "repeat" })`
arms a timer on the compositor's event loop and returns a timer object with
`set_enabled(bool)`, `is_enabled()` (nil once the timer is gone),
`set_timeout(ms)` (re-arms it from now) and `cancel()`. A repeating timer is
re-armed before its function runs, so `set_timeout` inside the function
keeps its value. A one-shot timer is dropped after it fired. An error in the
function is a configuration error, reported once per message; a repeating
timer keeps running.

### 6.6 Layouts written in Lua

`hyperwm.layout.register(name, provider)` adds the tiled layout
`lua:<name>`; a workspace uses it through `general:layout` or a workspace
rule's layout, and workspaces that already name it switch to it when it is
registered. The provider is a table with `recalculate(ctx)` and, optionally,
`layout_msg(ctx, message)`:

- `ctx.area` is the workspace's work area `{ x, y, w, h }`;
- `ctx.targets` are the tiled windows in the layout's order, each with
  `index`, `window`, `box` and `place(box)` (also `set_box`);
- `ctx:grid_cell(i, cols [, rows])`, `ctx:column(i, n)`, `ctx:row(i, n)` and
  `ctx:split(box, side, ratio)` (side `left`, `right`, `top`/`up`,
  `bottom`/`down`) compute boxes.

```lua
hyperwm.layout.register("columns", {
  recalculate = function(ctx)
    for i, t in ipairs(ctx.targets) do
      t:place(ctx:column(i, #ctx.targets))
    end
  end,
})
```

New windows go last; `swapwindow` swaps two, `movewindow` moves one a place
forward (left, up) or back (right, down); focus cycles through the order.
`layoutmsg` calls `layout_msg`: returning `false` or a string rejects the
message (the string is the error), then the layout is laid out again. When
`recalculate` fails, the windows are arranged in a grid (as many columns as
the square root of their number, rounded up) and the error is a
configuration error (once per message). The callbacks have a budget of
50 ms.

### 6.7 Reloads

Handlers, timers and layouts belong to the Lua state. Every generation (a startup, a watcher reload,
`hyperctl reload`) builds a fresh state, and when the new state is committed the engine's reset hooks of `events`,
`timer` and `layout` retire the old one: everything it registered goes, and the files register theirs again in the
new state. A layout a file registers while it is evaluated is staged in the new state and goes into the workspace
algorithm matcher when that state becomes live (the engine's live hook, after the old state's layouts were
unregistered), so a file registers the same layout name again at every reload. Handlers that run for an event do so
in ascending rank of their file, the main file's last.

## 7. Structure

- `hyperwm-lua` (crates/lua): the engine (`Engine`: the state, eval, callbacks, the watchdog, nesting limit 32), the
  layered loader (`loader.rs`: syntax check, evaluation in rank order, settle, commit, the deferred actions), the
  `Host` trait the compositor implements (its calls carry the origin: file, line, rank), `RecordingHost` for
  offline checks and tests, the values (`Value`), the configuration API (`api.rs`, `dsp.lua`). It does not depend on the
  compositor.
- `hyperwm-compositor` (crates/compositor/src/lua and src/config): the host (`host.rs`: options and list entries of
  runtime writes into the runtime layer, checked with hyperwm-config's classic conversion first), the configuration
  manager (`config/manager.rs`: plans, generations, the watcher, the runtime layer), the `lua` dispatcher, the
  `eval` and `repl` requests (src/ipc/s1/commands.rs).
- The API modules that use the compositor's state (crates/lua/src/{events,query,objects,notify,timer,layout}.rs,
  section 6) are compiled by the compositor in `hyperwm_compositor::lua::bindings` behind the cargo
  feature `lua-api`, which is on by default (the hyperwm binary and the embedded shell have them); each exports
  `register(lua, api)`, which `Engine::add_extension` runs on every new state. `bindings::register` also installs
  the reset hooks of `events`, `timer` and `layout` through `Engine::add_reset_hook`: when a state is replaced
  (`Reset::All`) the handlers, timers and layouts it registered are dropped (`hyperwm_lua::api::current_origin` says
  who registers now).
- Editor support: crates/lua/meta/hyperwm.lua holds LuaLS annotations of this API and
  crates/lua/meta/hyperwm-options.lua the generated option table (`cargo xtask luameta`).

## 8. Tests

- crates/lua/tests/engine.rs and loader.rs: the engine and the layered loader on a recording host.
- crates/compositor/tests/config_lua*.rs: the configuration manager on the layered files (ranks, isolation, failing
  files and their last good settings, the runtime layer across reloads, the watcher, the reports).
- crates/compositor/tests/lua_scripting.rs: modules in rank order, a failing module, options that survive a watcher
  reload, eval values and an explicit reload, a Lua window rule and Lua binds (a function bind fires), editing a
  planned file, eval and repl through the request socket, the watchdog, `hyperwm.unbind`, reloads started from Lua (a
  reload requested from eval waits for the code and loads once).
- crates/compositor/tests/lua_api.rs: the API modules of section 6 (run by a default `cargo test`, since the feature
  `lua-api` is on by default), including the reset hooks.
- crates/acceptance-suites-ipc/src/lua.rs (group `ipc`, suite `lua`): eval and repl through the `hyperctl` binary and
  a rule from the files end to end.
