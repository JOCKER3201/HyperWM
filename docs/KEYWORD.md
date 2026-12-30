<!--
SPDX-License-Identifier: BSD-3-Clause
Copyright notices: see NOTICE and LICENSES/.
-->

# Run-time settings: `hyperctl keyword`

Scope: how `hyperctl keyword` changes the configuration while HyperWM runs, how
those values relate to the Lua files, how to drop them, and the syntax of the
common cases. The request is `keyword_request` in
`crates/compositor/src/ipc/s1/commands.rs`; the layer is
`crates/compositor/src/config/runtime.rs` and the section "Runtime layer" of
`crates/compositor/src/config/manager.rs`; the conversion of the classic text
is `hyperwm_config::schema::classic`. The files and their priority are in
docs/CONFIG.md. The command line reference is the man page `hyperctl(1)`.

## 1. The runtime layer

The configuration is in `hyperwm.lua` and its modules. A value set with
`hyperctl keyword` goes into a runtime layer on top of the files instead:

- It takes effect at once. The reads show the effective values: `getoption`,
  `binds`, `workspacerules`, `monitors` (and their `j/` forms) and the
  embedded shell's reads of the settings.
- It is never written to a file. `hyperctl configsources` lists it apart from
  the files' values, with its kind.
- Names and values take the classic text forms and go through the same
  conversion as a value written in a Lua file from that text
  (`hyperwm_config::schema::classic`). `keyword` and the files accept exactly
  the same values.

Three sources write the layer:

| Source | Written by | Lifetime |
|---|---|---|
| keyword | `hyperctl keyword` | until it is reset, until `hyperctl reload`, or until a change of the files drops it (section 3) |
| eval | `hyperctl eval` and `repl` | the same |
| callback | Lua code that bind callbacks, event handlers and timers run after the load | the same |

## 2. Precedence

- Options: the keyword value, else the eval value, else the callback value,
  else the files' value, else the option's default. A runtime value that no
  longer applies when a reload reads it (for example a value out of the
  option's range) is reported in `configerrors`, and the files' value applies.
- Lists: the files' assembled entries, then the callback entries, then the eval
  entries, then the keyword entries, each in the order they were made. An
  `unbind` removes the binds of its keys that come before it, the files'
  included.

## 3. Newest write wins per key

- A change of the files that changes the value of a key (or the file that
  wins it) drops the runtime value of that key; for a list, the runtime
  entries of that list are dropped when the list assembled from the files
  changed. The change starts an automatic reload, and the runtime values of
  every other key survive it.
- A runtime entry that uses a Lua function (a bind or gesture made by `eval`
  or by a callback) does not survive any reload, because the Lua state that
  held the function is replaced. Each is listed in `configerrors` as
  `dropped at reload: ...`. Plain `keyword` entries have no function.
- A keyword write after a change of the files wins until the next change of
  that key in the files.

## 4. Reload and restart

`hyperctl reload` (an explicit reload) and a restart drop every runtime value.
The automatic reloads that a change of the files starts keep them, as section
3 says.

## 5. Dropping one value: `keyword reset`

`hyperctl keyword reset <name> [<selector>]` drops runtime values without a
reload, and the configuration underneath takes effect again at once:

| Request | Drops |
|---|---|
| `keyword reset general:gaps_in` | the keyword value of an option |
| `keyword reset device:<name>:<option>` | a device option |
| `keyword reset device <name>` | every runtime option of a device |
| `keyword reset monitor DP-1` | the runtime monitor rules of an output |
| `keyword reset workspace 1` | the runtime rules of a workspace selector |
| `keyword reset bind SUPER, Return` | the runtime binds of a key |
| `keyword reset unbind SUPER, Q` | a runtime unbind (the bind of the files is back) |
| `keyword reset windowrule <name>`, `layerrule <name>`, `bezier <name>` | a named runtime rule or curve |
| `keyword reset animation <name>` | a runtime animation |
| `keyword reset gesture 3, horizontal` | a runtime gesture |
| `keyword reset monitor` (any list keyword without a selector) | every runtime entry of that list |
| `keyword reset all` | every runtime value |

Dropping something that has no runtime value replies `ok`, so a revert can run
twice.

## 6. What a change reaches

- An option schedules the refreshes of its option table entry, as a reload
  does for that option.
- A list change applies only that list again (curves with animations, window
  rules with layer rules), so `exec` entries do not run again and rules that
  did not come from the configuration lists stay. It also reaches what exists:
  the connected input devices are configured again after a device change; the
  existing workspaces take a workspace rule change at once (their layout, gaps,
  decorations, and the persistent workspaces are created); monitor rules are
  applied to the outputs.
- The emergency binds of a load that ended with errors and no binds stay until
  the next load, also when a runtime bind is added.

## 7. Replies and errors

Every request replies `ok` or an error text. A value that does not apply is not
kept; its error is also listed by `hyperctl configerrors` until the next
explicit reload. `hyperctl --batch` works with `keyword`; inside a batch an
argument that contains `;` is written as `\;`.

## 8. Accepted names

- Options with the classic names: `general:gaps_in`, `decoration:rounding`,
  `general:col.active_border` and the rest of the option table, and device
  options as `device:<name>:<option>`.
- List keywords: `bind` and its flag variants (`l r c g o e n m t i p u d`),
  `unbind`, `monitor`, `workspace`, `windowrule`, `layerrule`, `animation`,
  `bezier` and `gesture`.
- Not accepted (they answer `unknown keyword or option`): `env`, `exec`,
  `permission` and `source`. The bind flags `s` and `k` are rejected.

## 9. Common cases

Temporary binds of a screenshot tool while its selection is open (empty
modifiers), and their removal:

```
hyperctl --batch "keyword bind , Return, exec, <confirm-command> ; keyword bind , Escape, exec, <cancel-command>"
hyperctl --batch "keyword reset bind , Return ; keyword reset bind , Escape"
```

A dispatcher the embedded shell registers can stand in for `exec`.

A monitor mode preview and its revert to the stored rule:

```
hyperctl keyword monitor DP-1, 2560x1440@144, 0x0, 1
hyperctl keyword reset monitor DP-1
```

Extra key and value pairs work too (`, transform, 1`), as do `DP-1, disable`
and `DP-1, addreserved, top, bottom, left, right`.

A workspace rule for a small screen, and its removal:

```
hyperctl keyword workspace 1, monitor:eDP-1, default:true, gapsin:2, gapsout:4, bordersize:1, rounding:false
hyperctl keyword reset workspace 1
```

The other workspace rules are `persistent`, `floatgaps`, `border`, `shadow`,
`decorate`, `on-created-empty`, `defaultName`, `layout`, `animation` and
`layoutopt:<key>:<value>`.

## 10. API for the scripting engine

The configuration manager's section "Runtime layer" is the Rust API that
`hyperctl keyword` and the Lua engine share: `apply_keyword`,
`set_runtime_option`, `add_runtime_list_entry`, `add_runtime_unbind`,
`add_runtime_remove`, `add_runtime_reset`, `remove_runtime_entry`,
`drop_runtime_option`, `drop_runtime_entries`, `drop_runtime_value`,
`drop_runtime_values`, and the reads `effective_option`, `runtime_option`,
`runtime_list_ops`, `runtime_values` and `runtime_errors`. Each takes the
`RuntimeSource` (`Keyword`, `Eval` or `Callback`) of the write. The files are
evaluated by the layered loader of `hyperwm-lua` (docs/CONFIG.md); there is no
script runner inside a reload any more.
