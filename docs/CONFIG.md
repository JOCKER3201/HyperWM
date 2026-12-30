<!--
SPDX-License-Identifier: BSD-3-Clause
Copyright notices: see NOTICE and LICENSES/.
-->

# The desktop's settings: Lua files

**Priority, highest first: the modules in the main file's `.d` directory,
where the earlier name wins (`00-x.lua` beats `10-y.lua` beats `99-z.lua`),
then the main file, then the packaged mode defaults, then the packaged
defaults, then the built-in values; in every packaged layer, too, the modules
rank above their main file. A lower number beats a higher one. This is the
opposite of `sysctl.d` and of systemd drop-ins, where the later name wins.**
The settings application writes only into the main file, so a module, which
only a person writes, always wins over what the application sets: the
application shows such a value as "Set in" that module and does not change it.
Make the first settings in the application and write the rest into modules.
(For `hyperwm.lua` a HyperDE session uses HyperDE's packaged defaults in place
of HyperWM's own, section 2.) Above the user's files of `hyperwm.lua` there is
one more layer, the runtime layer (section 4), which no file can reach.

All settings of HyperWM and HyperDE are in Lua files. Nothing is stored in
dconf, GSettings or a TOML file, and settings kept there are not read
(section 12).

Contents: 1 the files, 2 the layers and ranks, 3 evaluation and isolation, 4
the runtime layer, 5 `require`, 6 merging, 7 errors and the last good
settings, 8 reloading, 9 safe mode, 10 first start, 11 hyperde.lua, 12
no migration, 13 the reports of the request socket, 14 limits and file checks,
and the generated key reference.

## 1. The files

Three programs of the desktop have a file each, in one configuration
directory:

| File | Module directory | Read by |
|---|---|---|
| `hyperwm.lua` | `hyperwm.lua.d/` | HyperWM: the compositor process (in a HyperDE session that is the hyper-shell process, which embeds HyperWM) |
| `hyper-shell.lua` | `hyper-shell.lua.d/` | the desktop shell and its tools; standalone HyperWM reads only its theme keys (section 1.4) |
| `hyperde.lua` | `hyperde.lua.d/` | `hyperde` (the session manager), the settings application and the portal (its `portal` section only) |

This repository builds HyperWM and HyperDE. The shell is another project; its
file is listed here because the files share one directory and one rule set.

### 1.1 Directories

| Name | Value |
|---|---|
| `$CFG` | `$HYPERDE_CONFIG_DIR` when set (it must be absolute, otherwise the program reports an error; tests and rigs use it); else `$XDG_CONFIG_HOME/HyperDE` when `XDG_CONFIG_HOME` is set, not empty and absolute; else `$HOME/.config/HyperDE` |
| `$STATE` | `$HYPERDE_STATE_DIR` when set; else `${XDG_STATE_HOME:-$HOME/.local/state}/HyperDE` (same rule for empty or relative values). It holds the shell's state file and is created with mode 0700 |
| `$DEFAULTS` | `$HYPERDE_DEFAULTS_DIR` when set; else `<datadir>/HyperDE/defaults`, where the data directory is fixed at build time (the build variable `HYPERDE_DATADIR`, default `/usr/share`). There is no `XDG_DATA_DIRS` search and no `/etc` layer |
| lock | `$XDG_RUNTIME_DIR/HyperDE/settings.lock`; `$CFG/.settings.lock` when `XDG_RUNTIME_DIR` is unset |

A missing `$CFG`, main file or `.d` directory is fine: the defaults apply.
`HYPERDE_MODE=hyperde` (set by `hyperde` in a HyperDE session; any other value
or none is standalone mode) selects HyperDE's packaged defaults (section 2).

### 1.2 Overriding the main file

| Program | How | Modules |
|---|---|---|
| `hyperwm` | `--config FILE` (`-c FILE`), else `$HYPERWM_CONFIG` | `FILE.d/` |
| `hyperde` | `--config FILE` | `FILE.d/` |
| the shell and its tools | `$HYPER_SHELL_CONFIG` | `FILE.d/` |

An override replaces only the user layer: the built-in values and the packaged
defaults still apply. `FILE` may be missing; anything that exists must be a
regular file.

### 1.3 Modules

An entry of `<main>.d/` is a module when, after following symlinks, it is a
regular file, its name ends in `.lua`, does not start with `.` and does not
end in `~`. There is no recursion: sub-directories hold helpers, by
convention `lib/` (section 5). Modules sort bytewise by name, and the earlier
name wins. Every module ranks above the main file of its directory (section
2).

### 1.4 The shell's file and its state file

`hyper-shell.lua` holds the shell's settings and the settings the settings
application shows for GTK applications (the shell bridges them to dconf for
GTK applications, one way, in HyperDE sessions only). What the shell writes
itself (toggles such as do-not-disturb, the home layout, the theme wallpaper
it picked) goes to `$STATE/hyper-shell-state.lua`, which programs write and
nobody edits; it has no layers.

HyperWM reads two things of them. In a HyperDE session the shell hands the
overview's theme values over through the embedding contract
(`Host::set_shell_theme`, docs/ARCHITECTURE.md), and the compositor evaluates
no file of the shell. Standalone HyperWM reads the keys `wallpaper`,
`draw_wallpaper`, `seed_color`, `dark_mode`, `color_scheme`, `theme_source` and
`appearance.icon_theme` itself, leniently (docs/OVERVIEW.md section 6): it
ignores every other key, keeps its default for an invalid value and reports it
with file and line.

## 2. Layers and ranks

Every file is its own layer with a unique rank, computed when the plan is
made. Weakest first:

| Layer | Files |
|---|---|
| `builtin` | the catalogue's values (for HyperWM, the option table of `crates/config`) |
| `defaults` | `$DEFAULTS/<file>`, then `$DEFAULTS/<file>.d/` modules from `99-` down to `00-` |
| `mode_defaults` | in a HyperDE session only: the same under `$DEFAULTS/hyperde/`; for `hyperwm.lua` they replace the `defaults` layer (below) |
| `main` | `$CFG/<file>`, the only file the settings application writes |
| `module` | `$CFG/<file>.d/` modules, from `99-` down to `00-` |
| `runtime` | HyperWM only: `hyperctl keyword`, `hyperctl eval` and what callbacks and timers set after the load (section 4) |

For scalars the higher rank wins. In lists a higher rank replaces entries with
the same identity (section 6). In plain words: `00-`, then `10-`, then `99-`,
then the main file, then the mode defaults, then the defaults, then the
built-ins. For `hyperwm.lua` in a HyperDE session the mode defaults take the
place of the defaults (see the list below), so only one packaged file applies.

The packaged defaults are:

- `$DEFAULTS/hyperwm.lua` (from `crates/config/data/defaults/`): HyperWM's own
  standalone defaults, the lists (binds, animations, rules) and the options
  whose packaged value differs from the built-in one;
- `$DEFAULTS/hyperde.lua` (from `crates/hyperde/data/defaults/`): comments
  only, because HyperDE's built-in values are its defaults;
- `$DEFAULTS/hyperde/hyperwm.lua` (from `crates/hyperde/data/defaults/`):
  HyperDE's defaults for `hyperwm.lua`. In a HyperDE session they **replace**
  HyperWM's standalone defaults instead of ranking above them, so the session
  gets the built-in values, this file and the user's files: none of the standalone binds (a terminal, a file
  manager, the launcher, leaving the compositor), decoration or animations.
  The file holds window management binds, the shell's binds, relative
  workspace binds, the volume and brightness keys, ten workspaces per
  monitor, rotation in tablet mode, vertical desk switching (a vertical slide
  and a vertical three-finger swipe), the bottom-edge swipe from the edge
  itself and the HDR rendering defaults. It sets no colours of window borders,
  groups or the active window's shadow: the shell sets them from its colour
  theme (only those no user file sets). When the file is
  missing, a HyperDE session falls back to HyperWM's standalone defaults.
  Every program that evaluates `hyperwm.lua` (the compositor and the tools)
  builds its plan with `hyperwm_config::luaconf::hyperwm_plan`, which applies
  this rule.

The packaged files are checked by tests: every file evaluates without errors,
every option it sets exists and differs from its built-in value, every `exec`
entry and every window or layer rule has a `name` (so a user file can replace
or remove it), and no path is specific to one machine. The catalogue of every
option is generated into the key reference at the end of this file.

## 3. Evaluation and isolation

A generation evaluates every planned file in ascending rank, weakest first, in
a fresh Lua state, so that Lua's "last write wins" implements the rank rule.
User modules therefore run from `99-` down to `00-` and the main file runs
last. A generation has these steps:

1. **Plan:** resolve the paths, find the modules, compute the ranks, check the
   files (section 14).
2. **Syntax check:** compile every file in text mode without running it.
3. **Evaluate:** run the files in rank order. Each file writes into a record of
   its own (option writes, list entries, removals, required helpers, handlers
   and timers, queued actions).
4. **Settle:** a file that succeeded keeps its record; a failed file loses it
   (section 7).
5. **Assemble:** the effective values and lists, by rank.
6. **Commit:** the new state replaces the old one, the managers apply the
   values, the queued actions of the successful files run in order, the
   `exec` entries with `when = "reload"` start and `config.reloaded` is
   emitted.

**Per-file environment.** Every file runs in an `_ENV` of its own: a fresh
table over a read-only view of the shared base (the standard libraries plus
the program's API). Assigning a global writes only to the file's own table,
and `_G` inside a file names that table. Writing to the shared base raises
`shared globals are read-only; use a local or a helper module (lib/)`. The API
tables `hyperwm`, `hypershell` and `hyperde` are read-only too: adding a field
is an error. So no global crosses files, and the reversed order of the modules
cannot be observed: a global set in `10-x.lua` is `nil` in `20-y.lua` and in
the main file. One thing is shared on purpose in `hyperwm.lua`, which is
trusted code: the standard library tables themselves (`string`, `table`, `os`
and the others). A file that changes a field of one of them, for example
`table.insert`, changes it for the files evaluated after it in the same
generation, as in most Lua configurations; every load starts again from a
fresh Lua state. The data-only files (`hyper-shell.lua`, `hyperde.lua`) get
fresh copies of their tables.

**The cross-file channel.** `hyperwm.get_config(name)` returns the staged
effective value from the lower ranks evaluated so far, so the main file can
add 2 to a gap that comes from the defaults, and a module sees what the main
file and the higher-numbered modules set. Live queries of the compositor
(`hyperwm.get_windows` and the like) and the file system (`io`) are outside
the configuration model.

**Handlers.** Event handlers and timers of all files are kept. For one event
they run in ascending rank: the main file's before the modules', `00-`'s
last.

**Side effects.** `get_config` reads the staged values while the files are
evaluated. `dispatch`, `exec_cmd` and `notify` called during the evaluation are
queued in the file's record and run, in order, after the commit; a failing
file's queue is dropped. Calls from handlers, timers and `eval` after the load
run at once.

**Provenance.** Every write records the key (or list, identity and sequence),
the value as written, the layer, the rank, the file and the line. The line is
the first line of the call, so every option inside one multi-line
`hyperwm.config{...}` reports the same line. A write made inside a required
helper reports the helper's file, with the rank of the requiring file.

Environments by program:

| File | Environment |
|---|---|
| `hyperwm.lua` | trusted code: the standard libraries with `io`, `os` and `package`, no `debug`, no C modules, no `package.loadlib` |
| `hyper-shell.lua`, `hyperde.lua` | data only: `string`, `table`, `math`, `utf8` (fresh copies), an `os` subset (`getenv`, `time`, `date`, `clock`), the basic functions without `getmetatable`, `setmetatable`, `rawget`, `rawset`, `load`, `dofile`, `loadfile`; `print` goes to the log; no callbacks |
| the state file | an empty environment (a table constructor only) |

## 4. The runtime layer (HyperWM)

The runtime layer holds what is set while HyperWM runs and is never written to
a file:

| Source | Written by | Lifetime |
|---|---|---|
| `keyword` | `hyperctl keyword` | until it is reset or dropped (below) |
| `eval` | `hyperctl eval` and `repl` | the same |
| `callback` | Lua code that bind callbacks, event handlers and timers run after the load | the same |

Precedence for an option: the keyword value, else the eval value, else the
callback value, else the files' value. The entries of a list are the files'
assembled entries, then the callback, eval and keyword operations in the order
they were made; an `unbind` or `remove` drops the matching entries before it
and a `reset_list` every entry before it. `hyperctl getoption`, `binds`,
`monitors`, `workspacerules` and the embedded shell's reads show the effective
values. `docs/KEYWORD.md` describes the commands.

Every generation gets a fresh Lua state. On a reload that the watcher starts:

- A plain runtime value survives, except that the runtime value of a key is
  dropped when the key's value from the files (or the file that wins) changed
  in this generation, and the runtime operations on a list are dropped when the
  list assembled from the files changed. The newer write wins.
- A runtime entry that uses a Lua function (a bind or gesture made by `eval` or
  a callback) is dropped at every reload, because the state that held the
  function is replaced. Each one is listed in `configerrors` as
  `dropped at reload: ...`.
- `hyperctl reload` drops every runtime value. Exec entries with
  `when = "reload"` run after the commit.

A value that does not apply (a bad value, an entry the list loader rejects) is
not kept; its error is listed by `hyperctl configerrors` until the next
explicit reload.

## 5. `require`

The loader loads every planned file (main file, modules, defaults) itself, by
chunk, in text mode, with the chunk name `@<absolute path>`. It never uses
`require` or `package.loaded` for them. The reason is the rank order: `99-a`
runs before `00-b`; if `99-a` required `00-b`, the writes of `00-b` would take
rank 99, and its own turn would be skipped because of the require cache.

`require` therefore refuses a path that, after resolving symlinks, is a
top-level file of any `<file>.d/` directory or one of the main files, with
`modules of hyperwm.lua.d load automatically; shared code belongs in a
sub-directory such as hyperwm.lua.d/lib/`. What `require` does load:

- `require("name")` searches `<main>.d/lib/name.lua` and
  `<main>.d/lib/name/init.lua` of the layer of the requiring file; dots in the
  name are directory separators (`require("util.colors")`).
- `hyperwm.lua` (trusted) may also name paths: relative to the requiring file
  (`./x`, `../x`), `~/x` and absolute ones; `.lua` is added when missing.
  Data files may load only from their own `lib/`.
- No `./?.lua` search, no `LUA_PATH`, an empty `package.cpath`.
- There is no wildcard require: the `.d` directory replaces it.
- Each planned file has its own require cache, so a helper runs once per
  requiring file, in that file's layer and in a fresh environment. A cycle is
  an error. An uncaught error in a helper fails the requiring file. Every
  resolved path goes to the watcher.

## 6. Merging

**Scalars.** The highest rank wins; within one file the later write wins.
Every write is recorded, and the losing ones form the "overridden" chain that
`hyperctl configsources` shows. Array-valued options are scalars and replaced
as a whole. A key is written with its nesting
(`hyperwm.config{ general = { gaps_in = 4 } }`), as a dotted string key
(`["general.gaps_in"] = 4`) or in the classic form with a colon
(`["general:gaps_in"] = 4`).

**Lists.** Entries are made by calls (`hyperwm.bind{...}`,
`hyperwm.window_rule{...}`, `hyperde.service{...}`, or `hyperwm.add(list,
entry)`). Within one file, the list's own rule applies: binds and gestures
register in order (duplicates both fire), rules apply in order, a curve with
the same name replaces the earlier one, monitor, device and workspace entries
with the same identity merge field by field, `env` and `exec` stay in order
and for permissions the first match decides. Across files, a higher-rank entry
replaces every lower-rank entry with the same identity; for the lists that
merge, the higher rank overrides the fields it sets; entries without an
identity accumulate. Lists whose last entry wins put the lower ranks first;
permissions put the higher ranks first, so a module's rule decides before the
main file's. The
table of identities is generated into the key reference ("Lists").

Old dashed list names (`window-rules`, `layer-rules`, `workspace-rules`) are
accepted as aliases of the underscore names.

**Removing and resetting.** `hyperwm.remove(list, identity)` removes the
matching entries of lower ranks and the earlier matching entries of the same
file: a module can remove the main file's entries, and the main file cannot
remove a module's. The identity is a table of the list's identity fields, for example
`{ keys = "SUPER + Q", submap = "" }` for a bind (the keys are parsed into
modifiers, key and flags), `{ name = "x" }` or `{ output = "DP-1" }`.
`hyperwm.reset_list(list)` drops every lower-rank entry of a list and the
earlier entries of the same file. An unknown list or identity field is an error
with file and line, and nothing is removed. `hyperwm.unbind` is the older name
for `remove("binds", ...)`. HyperDE has `hyperde.remove("services", { name =
"x" })` and `hyperde.reset_list("services")`.

## 7. Errors and the last good settings

A bad value never aborts the load. An invalid value or unknown key skips only
that key or entry, and the rest applies, with the messages
`file:line: unknown config key 'a.b'`,
`file:line: error setting 'a.b': <reason>` and
`file:line: window rule: unknown field 'x'`.

A **failing file** (refused by a file check, a syntax error, an uncaught error,
a time-out or the memory limit) loses its whole record: Lua cannot undo what a
chunk wrote before it threw, so the writes of lines 1 to 39 of a file that
fails at line 40 never reach the generation. Then:

- At startup the file is skipped, and every other file applies.
- On a reload, if the previous generation has a record of the same path, its
  plain part is reused (status `reused_last_good`), so the file keeps its last
  good values while every other file applies. "Plain" means the writes and
  entries without a Lua function. A reused `hyperwm.lua` record loses its
  binds and gestures with function actions, its event handlers and its timers:
  the message says `<file> failed: last good settings kept, N Lua callbacks
  inactive until fixed`.
- Only an internal failure (the Lua state cannot be made, memory runs out
  outside a file, and on a reload locations that cannot be resolved) aborts the
  whole generation: the previous generation stays live and the error is listed.

Every error goes to the log, to `hyperctl configerrors` (strings
`file:line: message`; also the per-file failures, the `dropped at reload`
lines), to
`j/configfiles` (a status per file), to HyperWM's error overlay and, once per
failing file and generation, to a desktop notification. At most 100 errors per
file are listed. When a load that had errors registered no bind at all, HyperWM
adds the emergency binds: `SUPER + Q` runs the first
installed terminal, `SUPER + R` runs `hyperwm-run` and `SUPER + M` exits.

## 8. Reloading

Each program watches only its own files: the name of its main file in the
file's directory, its `<file>.d/` (and the creation or removal of that
directory), every helper it required, the targets of symlinks among them and
its own files in the defaults directory (package upgrades). Everything else in
`$CFG` is ignored, because the three main files share the directory. Editor
temporary names (`.#*`, `*~`, `*.swp`, `4913`) are ignored. A reload starts
after 150 ms without events, at the latest 1 s after the first one, and the
watch set is recomputed after every generation.

In HyperWM the option `misc:disable_autoreload` turns the watcher off for all
files; `hyperctl reload` always works, and `hyperctl reload config-only` leaves
the monitors alone. `hyperwm --verify-config` evaluates the files once, prints
the errors and exits (0: none, 1: errors); it writes no skeleton.

What applies live: in HyperWM every setting; in HyperDE the keys marked `live`
(section 11).

## 9. Safe mode

`hyperwm --safe-mode`, or `HYPERDE_SAFE_MODE=1` for every program. In safe mode
only the built-in values and the packaged defaults load: the user's files are
not read and no skeleton is written. Lua sees
`hyperwm.safe_mode == true`; the packaged `hyperwm.lua` uses it to bind the
launcher key to `hyperwm-run` instead of `hyperwm-launcher`. `start-hyperwm`
starts HyperWM in safe mode after a crash, and `hyperde` passes the variable
to its children.

## 10. First start

At startup a program writes its own comments-only skeleton main file when all
of these hold: neither its main file nor its `.d` exists; it is not in safe
mode; and `HYPERDE_CONFIG_DIR` is unset and there is no file override. It
creates `$CFG` if needed and the file with `O_EXCL`. The skeleton has no active
statement, because a full example in the main file would pin every default
forever. The settings application creates files when it writes.

If the packaged defaults are missing or broken (a packaging error), HyperWM
runs on the built-in values plus the emergency binds and reports the error.

## 11. `hyperde.lua`

```lua
hyperde.config{
  standalone_compositor = { "hyperwm" },
  stop_timeout = 10,
  autostart = true,
  dev = { enabled = false },
  background = { never_stop = { "org.example.Player" }, freeze = true, freeze_delay = 30 },
  portal = { screencopy = { max_fps = 60 } },
}
hyperde.service{ name = "example", command = { "example", "--flag" }, optional = true, restart_delay = 2 }
```

`hyperde` evaluates the file on its main thread with the data environment and
shares the result as an immutable snapshot. The keys are:

| Key | Default | Applies |
|---|---|---|
| `compositor` | `{ "start-hyperwm", "--path", "hyper-shell" }` | next login |
| `standalone_compositor` | `{ "start-hyperwm", "--path", "hyperwm" }` | next login |
| `session_bus` | `{ "dbus-daemon", "--session" }` | next login |
| `activation_env_command` | `{ "dinitctl", "setenv" }` | next login |
| `stop_timeout`, `env_timeout`, `end_grace` | 5, 10, 5 seconds | next login |
| `dialog_timeout` | 60 | next login |
| `autostart`, `portals`, `accessibility` | unset: on in a HyperDE session, off in standalone mode | next login |
| `dev.enabled`, `dev.phone`, `dev.shell_dev`, `dev.shell_debug`, `dev.touch_first`, `dev.verbose` | off | live |
| `dev.tablet_mode`, `dev.phone_diagonal`, `dev.phone_output` | `auto`; 6.5; empty | live |
| `apps.<name>` | the background apps' text settings of docs/BACKGROUND.md | live |
| `background.never_stop`, `background.freeze`, `background.freeze_delay` | empty; false; 10 | live |
| `portal.toplevel_dynamic_bind`, `portal.screencopy.{max_fps, allow_token_by_default, custom_picker_binary, force_shm, cursor_mode}` | false; 120, false, empty, false, 0 | live |

A command is a list of the program and its arguments; a single string is a
program without arguments. `hyperde.service{...}` adds a supervised service
with the fields `name` (plain, unique), `command`, `optional`, `restart_delay`
(2 s), `max_restarts` (5) and `restart_window` (60 s); a service of the same
name in a higher-ranked file replaces it, and a duplicate within one file is an
error. The keys `shell`, `tablet_mode`, `auto_rotate`, `rotate_output` and
`sensor` belong elsewhere (HyperWM's `desktop:` options and the embedded
shell); `hyperde.lua` accepts them, names them in the log and ignores them.

A wrong value is logged with its file and line and skipped; the session does not
stop for it (`hyperde dev` prints the problems after its report). While the
session runs, `hyperde` follows its files: the `live` keys apply on a reload
(`dev` when the shell or a service starts again, `apps` through the apps
manager, `background` through the shared snapshot, the services' restart
policy), and every other key, and added or removed services, is logged as
applying at the next login.

`hyperde` passes `HYPERDE_CONFIG_DIR`, `HYPERDE_STATE_DIR`,
`HYPERDE_DEFAULTS_DIR` and `HYPERDE_SAFE_MODE` to the compositor and to every
child, and sets `HYPERDE_MODE`. It does not set `DCONF_PROFILE`.

`xdg-desktop-portal-hyperwm` reads only the `portal` section (with the lenient
evaluator, ignoring the rest of the file) and follows changes live.

## 12. No migration

There is no migration of older settings. Settings kept in dconf
(`/org/hyperde/hyperwm/`, `/org/hyperde/session/`), in
`$XDG_CONFIG_HOME/hyperde/config.toml` or in
`$XDG_CONFIG_HOME/hyperwm/portal.conf` are not read, not detected and not
reported. Every program starts from the packaged defaults and the user's Lua
files, and a setting that was kept elsewhere before is written again in
`hyperwm.lua` or `hyperde.lua`.

dconf is not needed to run HyperWM or HyperDE: the compositor only writes the
GNOME keys `cursor-theme` and `cursor-size` (with `cursor:sync_gsettings_theme`
on, the default), through a dconf client of its own and only when the values
differ.

## 13. The reports of the request socket

| Request | Reply |
|---|---|
| `hyperctl configsources` (`j/configsources`) | where each option and list entry of the committed generation comes from: the value as written, the effective `getoption` text, file and line, layer, rank, the chain of the writes it overrides, and the runtime values with their kind (`keyword`, `eval`, `callback`) |
| `hyperctl configfiles` (`j/configfiles`) | the planned files with their status (`ok`, `reused_last_good`, `skipped`, `refused`), `config_dir`, `main_file`, `safe_mode`, `autoreload` (the opposite of `misc:disable_autoreload`) and the errors; the shared report format also has an `unmigrated` member, which HyperWM always leaves `null` because there is no migration |
| `hyperctl configerrors` (`j/configerrors`) | an array of strings `file:line: message` |
| event `configreloaded>>` | after every commit |

Option keys are the flattened option names (`general.gaps_in`); list names are
the Lua names (`monitors`, `devices`, `binds`, `curves`, `animations`,
`gestures`, `window_rules`, `layer_rules`, `workspace_rules`, `env`, `exec`,
`permissions`). Without a configuration manager the two reports reply with
`{"error": "..."}`. The settings application reads these reports instead of
evaluating `hyperwm.lua`, which is code with side effects, and writes
`hyperwm.lua` itself (with a lock and an atomic write); HyperWM never writes
user files except the skeleton.

## 14. Limits and file checks

| | `hyperwm.lua` | data files |
|---|---|---|
| time per file | 1.5 s | 250 ms |
| time per generation | 3 s | 500 ms |
| memory per Lua state | not limited | 32 MiB |

Files left over after the time is used up fail with a time-out. Before a file
is evaluated, it is refused (and counts as a failed file) when its owner is
neither the user nor root, when others can write it, or when it is in a
directory that others can write without the sticky bit. A group-writable file
gets a warning, except that it is accepted silently when the group is the
user's primary group and has no other members. The packaged defaults must be
owned by root or the user and must not be world-writable. New files are created
with mode 0644 under the umask; edits keep mode and owner.

## Key reference

The tables below are generated from hyperwm-config by `cargo xtask luameta`;
`cargo xtask luameta --check` fails when they are out of date. Do not edit
the part between the markers by hand.

<!-- BEGIN GENERATED KEY REFERENCE: written by `cargo xtask luameta`; do not edit by hand -->

### Options

418 options. The key is the path in `hyperwm.config{...}` (`general.border_size` is `hyperwm.config{ general = { border_size = 2 } }`); the default is the built-in one, which the packaged defaults may change.

| Key | Type | Default | Description |
|---|---|---|---|
| `general.border_size` | integer, 0 to 20 | `1` | size of the border around windows |
| `general.gaps_in` | gaps (one integer or `{ top, right, bottom, left }`) | `5` | gaps between windows |
| `general.gaps_out` | gaps (one integer or `{ top, right, bottom, left }`) | `20` | gaps between windows and monitor edges |
| `general.float_gaps` | gaps (one integer or `{ top, right, bottom, left }`) | `0` | gaps between windows and monitor edges for floating windows |
| `general.gaps_workspaces` | integer, 0 to 100 | `0` | gaps between workspaces. Stacks with gaps_out. |
| `general.col.inactive_border` | gradient | `"rgba(444444ff)"` | border color for inactive windows |
| `general.col.active_border` | gradient | `"rgba(ffffffff)"` | border color for the active window |
| `general.col.nogroup_border` | gradient | `"rgba(ffaaffff)"` | inactive border color for window that cannot be added to a group |
| `general.col.nogroup_border_active` | gradient | `"rgba(ff00ffff)"` | active border color for window that cannot be added to a group |
| `general.layout` | string | `"dwindle"` | which layout to use. [dwindle/master/scrolling/monocle] |
| `general.no_focus_fallback` | boolean | `false` | if true, will not fall back to the next available window when moving focus in a direction where no window was found |
| `general.resize_on_border` | boolean | `false` | enables resizing windows by clicking and dragging on borders and gaps |
| `general.extend_border_grab_area` | integer, 0 to 100 | `15` | extends the area around the border where you can click and drag on, only used when general:resize_on_border is on. |
| `general.hover_icon_on_border` | boolean | `true` | show a cursor icon when hovering over borders, only used when general:resize_on_border is on. |
| `general.allow_tearing` | boolean | `false` | master switch for allowing tearing to occur. |
| `general.resize_corner` | one of `"disable"` (0), `"top_left"` (1), `"top_right"` (2), `"bottom_right"` (3), `"bottom_left"` (4) (or the number) | `"disable"` | force floating windows to use a specific corner when being resized (1-4 going clockwise from top left, 0 to disable) |
| `general.snap.enabled` | boolean | `false` | enable snapping for floating windows |
| `general.snap.window_gap` | integer, 0 to 100 | `10` | minimum gap in pixels between windows before snapping |
| `general.snap.monitor_gap` | integer, 0 to 100 | `10` | minimum gap in pixels between window and monitor edges before snapping |
| `general.snap.border_overlap` | boolean | `false` | if true, windows snap such that only one border's worth of space is between them |
| `general.snap.respect_gaps` | boolean | `false` | if true, snapping will respect gaps between windows |
| `general.modal_parent_blocking` | boolean | `true` | if true, parent windows of modals will not be interactive. |
| `general.locale` | string | `""` | overrides the system locale |
| `decoration.rounding` | integer, 0 to 100 | `0` | rounded corners' radius (in layout px) |
| `decoration.rounding_power` | number, 1.0 to 10.0 | `2.0` | rounding power of corners (2 is a circle) |
| `decoration.active_opacity` | number, 0.0 to 1.0 | `1.0` | opacity of active windows. |
| `decoration.inactive_opacity` | number, 0.0 to 1.0 | `1.0` | opacity of inactive windows. |
| `decoration.fullscreen_opacity` | number, 0.0 to 1.0 | `1.0` | opacity of fullscreen windows. |
| `decoration.shadow.enabled` | boolean | `true` | enable drop shadows on windows |
| `decoration.shadow.range` | integer, 0 to 100 | `4` | Shadow range (size) in layout px |
| `decoration.shadow.render_power` | integer, 1 to 4 | `3` | in what power to render the falloff (more power, the faster the falloff) |
| `decoration.shadow.sharp` | boolean | `false` | whether the shadow should be sharp or not. |
| `decoration.shadow.color` | gradient | `"rgba(1a1a1aee)"` | shadow's color. Alpha dictates shadow's opacity. |
| `decoration.shadow.color_inactive` | gradient | `"rgba(ffffffff)"` | inactive shadow color. (if not set, will fall back to col.shadow) |
| `decoration.shadow.offset` | vector `{ x, y }` | `{ 0.0, 0.0 }` | shadow's rendering offset. |
| `decoration.shadow.scale` | number, 0.01 to 2.0 | `1.0` | shadow's scale. |
| `decoration.glow.enabled` | boolean | `false` | enable inner glow on windows |
| `decoration.glow.range` | integer, 0 to 100 | `10` | glow range (size) in layout px |
| `decoration.glow.render_power` | integer, 1 to 4 | `3` | in what power to render the falloff (more power, the faster the falloff) |
| `decoration.glow.color` | gradient | `"rgba(33ccffee)"` | glow's color. Alpha dictates glow's opacity. |
| `decoration.glow.color_inactive` | gradient | `"rgba(ffffffff)"` | inactive glow color. (if not set, will fall back to decoration:glow:color) |
| `decoration.dim_modal` | boolean | `true` | enables dimming of parents of modal windows |
| `decoration.dim_inactive` | boolean | `false` | enables dimming of inactive windows |
| `decoration.dim_strength` | number, 0.0 to 1.0 | `0.5` | how much inactive windows should be dimmed |
| `decoration.dim_special` | number, 0.0 to 1.0 | `0.2` | how much to dim the rest of the screen by when a special workspace is open. |
| `decoration.dim_around` | number, 0.0 to 1.0 | `0.4` | how much the dimaround window rule should dim by. |
| `decoration.screen_shader` | string | `""` | a path to a custom shader to be applied at the end of rendering. |
| `decoration.border_part_of_window` | boolean | `true` | whether the border should be treated as a part of the window. |
| `decoration.blur.enabled` | boolean | `true` | enable window background blur |
| `decoration.blur.variant` | one of `"kawase"` (0), `"frost"` (1), `"ripple"` (2), `"drops"` (3), `"water"` (4), `"fluid_jar"` (5), `"prism"` (6), `"heat_shimmer"` (7), `"acrylic"` (8), `"aurora"` (9), `"haze"` (10) (or the number) | `"kawase"` | set the blur variant. Blur variants enhance regular blur, but may increase GPU and CPU usage, significantly so if they are animated. |
| `decoration.blur.size` | integer, 0 to 100 | `8` | blur size (distance) |
| `decoration.blur.passes` | integer, 0 to 10 | `1` | the amount of passes to perform |
| `decoration.blur.ignore_opacity` | boolean | `true` | make the blur layer ignore the opacity of the window |
| `decoration.blur.new_optimizations` | boolean | `true` | whether to enable further optimizations to the blur. |
| `decoration.blur.xray` | boolean | `false` | if enabled, floating windows will ignore tiled windows in their blur. |
| `decoration.blur.proportional` | boolean | `false` | if enabled, blur strength will be proportional to pixel opacity |
| `decoration.blur.noise` | number, 0.0 to 1.0 | `0.0117` | how much noise to apply. |
| `decoration.blur.contrast` | number, 0.0 to 2.0 | `0.8916` | contrast modulation for blur. |
| `decoration.blur.brightness` | number, 0.0 to 2.0 | `1.0` | brightness modulation for blur. |
| `decoration.blur.vibrancy` | number, 0.0 to 1.0 | `0.1696` | Increase saturation of blurred colors. |
| `decoration.blur.vibrancy_darkness` | number, 0.0 to 1.0 | `0.0` | How strong the effect of vibrancy is on dark areas. |
| `decoration.blur.special` | boolean | `false` | whether to blur behind the special workspace (note: expensive) |
| `decoration.blur.popups` | boolean | `false` | whether to blur popups (e.g. right-click menus) |
| `decoration.blur.popups_ignorealpha` | number, 0.0 to 1.0 | `0.2` | works like ignorealpha in layer rules. If pixel opacity is below set value, will not blur. |
| `decoration.blur.input_methods` | boolean | `false` | whether to blur input methods (e.g. fcitx5) |
| `decoration.blur.input_methods_ignorealpha` | number, 0.0 to 1.0 | `0.2` | works like ignorealpha in layer rules. If pixel opacity is below set value, will not blur. |
| `decoration.blur.glass.refraction` | number, 0.0 to 20.0 | `20.0` | maximum refraction displacement for glass blur types in pixels |
| `decoration.blur.glass.size` | number, 4.0 to 512.0 | `40.0` | pattern size for glass blur types in pixels |
| `decoration.blur.glass.roughness` | number, 0.0 to 1.0 | `1.0` | strength of the glass relief shading |
| `decoration.blur.acrylic.refraction` | number, 0.0 to 48.0 | `24.0` | maximum acrylic lens displacement in pixels |
| `decoration.blur.acrylic.bulb` | number, 4.0 to 256.0 | `48.0` | width of the curved acrylic edge in pixels |
| `decoration.blur.acrylic.clarity` | number, 0.0 to 1.0 | `0.82` | amount of sharp backdrop transmitted through the acrylic surface |
| `decoration.blur.acrylic.aberration` | number, 0.0 to 0.25 | `0.025` | relative chromatic separation in the acrylic lens |
| `decoration.blur.acrylic.tint` | colour | `"rgba(eef5ff14)"` | acrylic tint color. Alpha controls optical absorption. |
| `decoration.blur.drops.speed` | number, 0.0 to 10.0 | `3.0` | animation speed for drops blur. 0 disables the animation. Enabling will significantly increase GPU usage. |
| `decoration.blur.heat_shimmer.speed` | number, 0.0 to 10.0 | `1.0` | animation speed for heat shimmer blur. 0 disables the animation. Enabling will increase GPU usage. |
| `decoration.blur.aurora.speed` | number, 0.0 to 10.0 | `1.0` | animation speed for aurora blur. 0 freezes the animation. Enabling will increase GPU usage. |
| `decoration.blur.aurora.intensity` | number, 0.0 to 1.0 | `0.35` | strength of the aurora color contribution |
| `decoration.blur.aurora.color1` | colour | `"rgba(f0a0ff29)"` | first aurora curtain color. Alpha controls its contribution. |
| `decoration.blur.aurora.color2` | colour | `"rgba(4dffff7a)"` | second aurora curtain color. Alpha controls its contribution. |
| `decoration.blur.haze.intensity` | number, 0.0 to 1.0 | `0.35` | strength of the haze pearlescent sheen |
| `decoration.blur.haze.iridescence` | number, 0.0 to 1.0 | `0.7` | strength of the haze pearlescent color shift |
| `decoration.blur.ripple.strength` | number, 0.0 to 32.0 | `30.0` | maximum refraction displacement of click ripples in pixels |
| `decoration.blur.ripple.radius` | number, 1.0 to 1000.0 | `400.0` | maximum radius of click ripples in pixels |
| `decoration.blur.ripple.width` | number, 1.0 to 200.0 | `32.0` | width of click ripple waves in pixels |
| `decoration.blur.ripple.duration` | number, 0.05 to 5.0 | `0.45` | duration of click ripples in seconds |
| `decoration.blur.water.strength` | number, 0.0 to 32.0 | `32.0` | maximum refraction displacement and injection strength for water blur in pixels |
| `decoration.blur.water.radius` | number, 1.0 to 1000.0 | `20.0` | pointer radius for water blur in pixels |
| `decoration.blur.water.speed` | number, 0.0 to 10.0 | `0.76` | propagation speed for water blur |
| `decoration.blur.water.damping` | number, 0.0 to 1.0 | `0.95` | decay damping for water blur |
| `decoration.blur.water.duration` | number, 0.5 to 60.0 | `12.0` | maximum water blur animation duration in seconds |
| `decoration.blur.fluid_jar.color` | colour | `"rgba(3399ffcc)"` | fluid color for fluid jar blur |
| `decoration.blur.fluid_jar.speed` | number, 0.0 to 10.0 | `3.7` | animation speed for fluid jar blur |
| `decoration.blur.fluid_jar.fill_amount` | number, 0.0 to 1.0 | `0.5` | fill amount for fluid jar blur |
| `decoration.blur.fluid_jar.mass` | number, 0.1 to 10.0 | `1.4` | inertial mass for fluid jar blur |
| `decoration.blur.fluid_jar.precision` | number, 0.5 to 8.0 | `2.0` | fluid simulation precision multiplier. 2x is a good compromise. 4x is expensive. 8x is extreme and unnecessary. |
| `decoration.blur.fluid_jar.turbulence` | number, 0.0 to 5.0 | `1.2` | interior fluid turbulence multiplier |
| `decoration.blur.fluid_jar.distortion` | number, 0.0 to 10.0 | `8.0` | fluid refraction distortion multiplier |
| `decoration.motion_blur.enabled` | boolean | `false` | enable motion blur for moving and resizing windows |
| `decoration.motion_blur.samples` | integer, 1 to 64 | `7` | amount of samples used for motion blur |
| `decoration.wobble.enabled` | boolean | `false` | enable wobble deformation for moving and resizing windows |
| `decoration.wobble.mesh` | integer, 2 to 32 | `12` | amount of wobble mesh vertices per edge |
| `decoration.wobble.stiffness` | number, 0.0001 to 1000.0 | `200.0` | spring stiffness for wobble deformation |
| `decoration.wobble.damping` | number, 0.0 to 1000.0 | `12.0` | spring damping for wobble deformation |
| `decoration.wobble.mass` | number, 0.0001 to 1000.0 | `1.0` | spring mass for wobble deformation |
| `decoration.wobble.intensity` | number, 0.0 to 2.0 | `0.2` | wobble deformation impulse multiplier |
| `decoration.wobble.value_epsilon` | number, 0.0 to 100.0 | `0.25` | position epsilon below which wobble is considered stable |
| `decoration.wobble.velocity_epsilon` | number, 0.0 to 1000.0 | `2.0` | velocity epsilon below which wobble is considered stable |
| `animations.enabled` | boolean | `true` | enable animations |
| `animations.workspace_wraparound` | boolean | `false` | changes the direction of slide animations between the first and last workspaces |
| `input.kb_model` | string | `""` | Appropriate XKB keymap parameter. |
| `input.kb_layout` | string | `"us"` | Appropriate XKB keymap parameter |
| `input.kb_variant` | string | `""` | Appropriate XKB keymap parameter |
| `input.kb_options` | string | `""` | Appropriate XKB keymap parameter |
| `input.kb_rules` | string | `""` | Appropriate XKB keymap parameter |
| `input.kb_file` | string | `""` | Appropriate XKB keymap file |
| `input.numlock_by_default` | boolean | `false` | Engage numlock by default. |
| `input.resolve_binds_by_sym` | boolean | `false` | Determines how keybinds act when multiple layouts are used. |
| `input.repeat_rate` | integer, 0 to 200 | `25` | The repeat rate for held-down keys, in repeats per second. |
| `input.repeat_delay` | integer, 0 to 2000 | `600` | Delay before a held-down key is repeated, in milliseconds. |
| `input.sensitivity` | number, -1.0 to 1.0 | `0.0` | Sets the mouse input sensitivity. Value is clamped to the range -1.0 to 1.0. |
| `input.accel_profile` | string | `""` | Sets the cursor acceleration profile. [adaptive/flat/custom] |
| `input.force_no_accel` | boolean | `false` | Force no cursor acceleration. |
| `input.rotation` | integer, 0 to 359 | `0` | Sets the rotation of a device in degrees clockwise. Value is clamped to the range 0 to 359. |
| `input.left_handed` | boolean | `false` | Switches RMB and LMB |
| `input.scroll_points` | string | `""` | Sets the scroll acceleration profile, when accel_profile is set to custom. |
| `input.scroll_method` | one of `""`, `"2fg"`, `"edge"`, `"on_button_down"`, `"no_scroll"` | `""` | Sets the scroll method. [2fg/edge/on_button_down/no_scroll] |
| `input.scroll_button` | integer, 0 to 300 | `0` | Sets the scroll button. 0 means default. |
| `input.scroll_button_lock` | boolean | `false` | If the scroll button lock is enabled, the button does not need to be held down. |
| `input.scroll_factor` | number, 0.0 to 100.0 | `1.0` | Multiplier added to scroll movement for external mice. |
| `input.natural_scroll` | boolean | `false` | Inverts scrolling direction. |
| `input.follow_mouse` | one of `"disabled"` (0), `"follow"` (1), `"detached"` (2), `"separate"` (3) (or the number) | `"follow"` | Specify if and how cursor movement should affect window focus. |
| `input.follow_mouse_threshold` | number | `0.0` | The smallest distance in logical pixels the mouse needs to travel for the window under it to get focused. |
| `input.swallow_focus_click` | boolean | `false` | If enabled, the click that changes window focus is not forwarded to the window. |
| `input.focus_on_close` | one of `"next"` (0), `"cursor"` (1), `"mru"` (2) (or the number) | `"next"` | Controls the window focus behavior when a window is closed. |
| `input.mouse_refocus` | boolean | `true` | if disabled, mouse focus won't switch to the hovered window unless the mouse crosses a window boundary when follow_mouse=1. |
| `input.float_switch_override_focus` | integer, 0 to 2 | `1` | If enabled (1 or 2), focus will change to the window under the cursor when changing from tiled-to-floating and vice versa. If 2, focus will also follow mouse on float-to-float switches. |
| `input.special_fallthrough` | boolean | `false` | if enabled, having only floating windows in the special workspace will not block focusing windows in the regular workspace. |
| `input.off_window_axis_events` | one of `"ignore"` (0), `"send"` (1), `"clamp"` (2), `"warp"` (3) (or the number) | `"send"` | How to handle axis events around a focused window. |
| `input.emulate_discrete_scroll` | one of `"disable"` (0), `"non_standard"` (1), `"force_all"` (2) (or the number) | `"non_standard"` | Emulates discrete scrolling from high resolution scrolling events. |
| `input.follow_mouse_shrink` | integer, 0 to 300 | `0` | Shrinks the inactive window hitboxes used for focus detection by the specified number of pixels. This creates a dead zone in gaps between windows where moving the cursor will not change focus. Works only with follow_mouse = 1. |
| `input.touchpad.disable_while_typing` | boolean | `true` | Disable the touchpad while typing. |
| `input.touchpad.natural_scroll` | boolean | `false` | Inverts scrolling direction. |
| `input.touchpad.scroll_factor` | number, 0.0 to 100.0 | `1.0` | Multiplier applied to the amount of scroll movement. |
| `input.touchpad.middle_button_emulation` | boolean | `false` | Sending LMB and RMB simultaneously will be interpreted as a middle click. |
| `input.touchpad.tap_button_map` | one of `""`, `"lrm"`, `"lmr"` | `""` | Sets the tap button mapping for touchpad button emulation. [lrm/lmr] |
| `input.touchpad.clickfinger_behavior` | boolean | `false` | Button presses with 1, 2, or 3 fingers will be mapped to LMB, RMB, and MMB respectively. |
| `input.touchpad["tap-to-click"]` | boolean | `true` | Tapping on the touchpad with 1, 2, or 3 fingers will send LMB, RMB, and MMB respectively. |
| `input.touchpad.drag_lock` | integer, 0 to 2 | `0` | When enabled, lifting the finger off while dragging will not drop the dragged item. |
| `input.touchpad["tap-and-drag"]` | boolean | `true` | Sets the tap and drag mode for the touchpad |
| `input.touchpad.flip_x` | boolean | `false` | Inverts the horizontal movement of the touchpad |
| `input.touchpad.flip_y` | boolean | `false` | Inverts the vertical movement of the touchpad |
| `input.touchpad.drag_3fg` | one of `"disable"` (0), `"3_finger"` (1), `"4_finger"` (2) (or the number) | `"disable"` | Whether to use 3 or 4 finger drag. |
| `input.touchdevice.transform` | integer, 0 to 6 | `0` | Transform the input from touchdevices. |
| `input.touchdevice.output` | string | `"[[Auto]]"` | The monitor to bind touch devices. |
| `input.touchdevice.enabled` | boolean | `true` | Whether input is enabled for touch devices. |
| `input.virtualkeyboard.share_states` | one of `"disable"` (0), `"enable"` (1), `"only_non_ime"` (2) (or the number) | `"only_non_ime"` | Unify key down states and modifier states with other keyboards. |
| `input.virtualkeyboard.release_pressed_on_close` | boolean | `false` | Release all pressed keys by virtual keyboard on close. |
| `input.tablet.enabled` | boolean | `true` | Whether input is enabled for tablets. |
| `input.tablet.transform` | integer, 0 to 6 | `0` | transform the input from tablets. |
| `input.tablet.output` | string | `""` | the monitor to bind tablets. |
| `input.tablet.region_position` | vector `{ x, y }` | `{ 0.0, 0.0 }` | position of the mapped region in monitor layout. |
| `input.tablet.absolute_region_position` | boolean | `false` | whether to treat the region_position as an absolute position in monitor layout. |
| `input.tablet.region_size` | vector `{ x, y }` | `{ 0.0, 0.0 }` | size of the mapped region. |
| `input.tablet.relative_input` | boolean | `false` | whether the input should be relative |
| `input.tablet.left_handed` | boolean | `false` | if enabled, the tablet will be rotated 180 degrees |
| `input.tablet.active_area_size` | vector `{ x, y }` | `{ 0.0, 0.0 }` | size of tablet's active area in mm |
| `input.tablet.active_area_position` | vector `{ x, y }` | `{ 0.0, 0.0 }` | position of the active area in mm |
| `input.tablettool.eraser_button_mode` | integer, 0 to 6 | `0` | Change the eraser button behavior on the tool. When set to 0, use the default hardware behavior of the tool. When set to 1, the eraser button on the tool sends a button event instead. |
| `input.tablettool.eraser_button_override` | integer, at least 0 | `0` | Set a button to be button event when eraser_button_mode is set to 1. Has to be an int, cannot be a string. Must be a valid button (e.g. BTN_STYLUS) excluding fake buttons (e.g. BTN_TOOL_*) and keys (KEY_*). Check wev if you have any doubts regarding the ID. 0 means default. |
| `input.tablettool.pressure_range_min` | number, -1.0 to 1.0 | `-1.0` | Set the minimum pressure range for the tool, a negative number will set the default minimum pressure value. This is usually 0.0 |
| `input.tablettool.pressure_range_max` | number, -1.0 to 1.0 | `-1.0` | Set the maximum pressure range for the tool, a negative number will set the default maximum pressure value. This is usually 1.0 |
| `gestures.workspace_swipe_distance` | integer, 0 to 2000 | `300` | in px, the distance of the touchpad gesture |
| `gestures.workspace_swipe_touch` | boolean | `false` | enable workspace swiping from the edge of a touchscreen |
| `gestures.workspace_swipe_invert` | boolean | `true` | invert the direction (touchpad only) |
| `gestures.workspace_swipe_touch_invert` | boolean | `false` | invert the direction (touchscreen only) |
| `gestures.workspace_swipe_min_speed_to_force` | integer, 0 to 200 | `30` | minimum speed in px per timepoint to force the change ignoring cancel_ratio. |
| `gestures.workspace_swipe_cancel_ratio` | number, 0.0 to 1.0 | `0.5` | how much the swipe has to proceed in order to commence it. |
| `gestures.workspace_swipe_create_new` | boolean | `true` | whether a swipe right on the last workspace should create a new one. |
| `gestures.workspace_swipe_direction_lock` | boolean | `true` | if enabled, switching direction will be locked when you swipe past the direction_lock_threshold. |
| `gestures.workspace_swipe_direction_lock_threshold` | integer, 0 to 200 | `10` | in px, the distance to swipe before direction lock activates. |
| `gestures.workspace_swipe_forever` | boolean | `false` | if enabled, swiping will not clamp at the neighboring workspaces but continue to the further ones. |
| `gestures.workspace_swipe_use_r` | boolean | `false` | if enabled, swiping will use the r prefix instead of the m prefix for finding workspaces. |
| `gestures.close_max_timeout` | integer, 10 to 2000 | `1000` | Timeout for closing windows with the close gesture, in ms. |
| `gestures.scrolling.move_snap_to_grid` | boolean | `true` | When releasing the scroll move gesture, whether it shoud try to snap to the grid. |
| `gestures.scrolling.move_snap_cursor` | boolean | `true` | When releasing the scroll move gesture, whether it shoud snap the cursor to the newly focused window. |
| `group.insert_after_current` | boolean | `true` | whether new windows in a group spawn after current or at group tail |
| `group.focus_removed_window` | boolean | `true` | whether HyperWM should focus on the window that has just been moved out of the group |
| `group.merge_groups_on_drag` | boolean | `true` | whether window groups can be dragged into other groups |
| `group.merge_groups_on_groupbar` | boolean | `true` | whether one group will be merged with another when dragged into its groupbar |
| `group.col.border_active` | gradient | `"rgba(ffff0066)"` | active group border color |
| `group.col.border_inactive` | gradient | `"rgba(77770066)"` | inactive group border color |
| `group.col.border_locked_inactive` | gradient | `"rgba(ff550066)"` | inactive locked group border color |
| `group.col.border_locked_active` | gradient | `"rgba(77550066)"` | active locked group border color |
| `group.auto_group` | boolean | `true` | automatically group new windows |
| `group.drag_into_group` | one of `"disabled"` (0), `"enabled"` (1), `"only_into_groupbar"` (2) (or the number) | `"enabled"` | whether dragging a window into a unlocked group will merge them. |
| `group.merge_floated_into_tiled_on_groupbar` | boolean | `false` | whether dragging a floating window into a tiled window groupbar will merge them |
| `group.group_on_movetoworkspace` | boolean | `false` | whether using movetoworkspace[silent] will merge the window into the workspace's solitary unlocked group |
| `group.groupbar.enabled` | boolean | `true` | enables groupbars |
| `group.groupbar.disable_when_only` | boolean | `false` | disable if contains single window. Considered only if enabled == true |
| `group.groupbar.font_family` | string | `""` | font used to display groupbar titles |
| `group.groupbar.font_weight_active` | font weight (100 to 1000 or a name) | `400` | weight of the font used to display active groupbar titles |
| `group.groupbar.font_weight_inactive` | font weight (100 to 1000 or a name) | `400` | weight of the font used to display inactive groupbar titles |
| `group.groupbar.font_size` | integer, 2 to 64 | `8` | font size of groupbar title |
| `group.groupbar.gradients` | boolean | `false` | enables gradients |
| `group.groupbar.height` | integer, 1 to 64 | `14` | height of the groupbar |
| `group.groupbar.indicator_gap` | integer, 0 to 64 | `0` | height of the gap between the groupbar indicator and title |
| `group.groupbar.indicator_height` | integer, 0 to 64 | `3` | height of the groupbar indicator |
| `group.groupbar.stacked` | boolean | `false` | render the groupbar as a vertical stack |
| `group.groupbar.priority` | integer, 0 to 6 | `3` | sets the decoration priority for groupbars |
| `group.groupbar.render_titles` | boolean | `true` | whether to render titles in the group bar decoration |
| `group.groupbar.scrolling` | boolean | `true` | whether scrolling in the groupbar changes group active window |
| `group.groupbar.middle_click_close` | boolean | `true` | whether middle clicking the groupbar closes the clicked window |
| `group.groupbar.rounding` | integer, 0 to 40 | `1` | how much to round the groupbar |
| `group.groupbar.rounding_power` | number, 1.0 to 10.0 | `2.0` | rounding power of groupbar corners (2 is a circle) |
| `group.groupbar.gradient_rounding` | integer, 0 to 40 | `2` | how much to round the groupbar gradient |
| `group.groupbar.gradient_rounding_power` | number, 1.0 to 10.0 | `2.0` | rounding power of groupbar gradient corners (2 is a circle) |
| `group.groupbar.round_only_edges` | boolean | `true` | if yes, will only round at the groupbar edges |
| `group.groupbar.gradient_round_only_edges` | boolean | `true` | if yes, will only round at the groupbar gradient edges |
| `group.groupbar.text_color` | colour | `"rgba(ffffffff)"` | color for window titles in the groupbar |
| `group.groupbar.text_color_inactive` | colour | `-1` | color for inactive windows' titles in the groupbar |
| `group.groupbar.text_color_locked_active` | colour | `-1` | color for the active window's title in a locked group |
| `group.groupbar.text_color_locked_inactive` | colour | `-1` | color for inactive windows' titles in locked groups |
| `group.groupbar.col.active` | gradient | `"rgba(ffff0066)"` | active group border color |
| `group.groupbar.col.inactive` | gradient | `"rgba(77770066)"` | inactive (out of focus) group border color |
| `group.groupbar.col.locked_active` | gradient | `"rgba(ff550066)"` | active locked group border color |
| `group.groupbar.col.locked_inactive` | gradient | `"rgba(77550066)"` | inactive locked group border color |
| `group.groupbar.gaps_out` | integer, 0 to 20 | `2` | gap between gradients and window |
| `group.groupbar.gaps_in` | integer, 0 to 20 | `2` | gap between gradients |
| `group.groupbar.keep_upper_gap` | boolean | `true` | keep an upper gap above gradient |
| `group.groupbar.text_offset` | integer, -20 to 20 | `0` | set an offset for a text |
| `group.groupbar.text_padding` | integer, 0 to 22 | `0` | set horizontal padding for a text |
| `group.groupbar.blur` | boolean | `false` | enable background blur for groupbars |
| `misc.disable_default_wallpaper` | boolean | `false` | disables the default wallpaper image (wall<N>.png from the data directory) |
| `misc.font_family` | string | `"Sans"` | Set the global default font to render the text. |
| `misc.force_default_wallpaper` | integer, -1 to 2 | `-1` | Force any of the 3 default wallpapers. [-1/0/1/2] |
| `misc.vrr` | one of `"off"` (0), `"on"` (1), `"fullscreen"` (2), `"fullscreen_game"` (3) (or the number) | `"off"` | controls the VRR (Adaptive Sync) of your monitors |
| `misc.mouse_move_enables_dpms` | boolean | `false` | If DPMS is set to off, wake up the monitors if the mouse moves |
| `misc.key_press_enables_dpms` | boolean | `false` | If DPMS is set to off, wake up the monitors if a key is pressed. |
| `misc.name_vk_after_proc` | boolean | `true` | Name virtual keyboards after the processes that create them. |
| `misc.always_follow_on_dnd` | boolean | `true` | Will make mouse focus follow the mouse when drag and dropping. |
| `misc.layers_hog_keyboard_focus` | boolean | `true` | If true, will make keyboard-interactive layers keep their focus on mouse move. |
| `misc.animate_manual_resizes` | boolean | `false` | If true, will animate manual window resizes/moves |
| `misc.animate_mouse_windowdragging` | boolean | `false` | If true, will animate windows being dragged by mouse. |
| `misc.disable_autoreload` | boolean | `false` | If true, the config will not reload automatically on save. |
| `misc.enable_swallow` | boolean | `false` | Enable window swallowing |
| `misc.swallow_regex` | string | `""` | The class regex to be used for windows that should be swallowed. |
| `misc.swallow_exception_regex` | string | `""` | The title regex to be used for windows that should not be swallowed. |
| `misc.focus_on_activate` | boolean | `false` | Whether HyperWM should focus an app that requests to be focused. |
| `misc.mouse_move_focuses_monitor` | boolean | `true` | Whether mouse moving into a different monitor should focus it |
| `misc.allow_session_lock_restore` | boolean | `false` | if true, will allow you to restart a lockscreen app in case it crashes. |
| `misc.session_lock_xray` | boolean | `false` | keep rendering workspaces below your lockscreen |
| `misc.session_lock_blur` | boolean | `false` | Enable blur for lockscreen. You probably want to enable `session_lock_xray`. |
| `misc.background_color` | colour | `"rgba(111111ff)"` | change the background color. |
| `misc.close_special_on_empty` | boolean | `true` | close the special workspace if the last window is removed |
| `misc.on_focus_under_fullscreen` | one of `"ignore"` (0), `"take_over"` (1), `"exit_fullscreen"` (2) (or the number) | `"exit_fullscreen"` | if there is a fullscreen or maximized window, decide whether a tiled window requested to focus should replace it. |
| `misc.exit_window_retains_fullscreen` | one of `"disable"` (0), `"enable"` (1), `"only_when_grouped"` (2), `"only_when_nongrouped"` (3) (or the number) | `"disable"` | whether closing a fullscreen window makes the next focused window to be fullscreened |
| `misc.initial_workspace_tracking` | integer, 0 to 2 | `1` | if enabled, windows will open on the workspace they were invoked on. |
| `misc.initial_workspace_token_timeout` | integer, 1 to 3600 | `10` | the time in seconds a window has to open on its invoked workspace before the tracking token expires. |
| `misc.middle_click_paste` | boolean | `true` | whether to enable middle-click-paste (aka primary selection) |
| `misc.render_unfocused_fps` | integer, 1 to 120 | `15` | the maximum limit for renderunfocused windows' fps in the background |
| `misc.disable_xdg_env_checks` | boolean | `false` | disable the warning if XDG environment is externally managed |
| `misc.disable_dialog_check` | boolean | `false` | disable the warning if hyperwm-dialog is missing |
| `misc.disable_watchdog_warning` | boolean | `false` | whether to disable the warning about not using start-hyperwm. |
| `misc.lockdead_screen_delay` | integer, 0 to 5000 | `1000` | the delay in ms after the lockdead screen appears. |
| `misc.enable_anr_dialog` | boolean | `true` | whether to enable the ANR (app not responding) dialog when your apps hang |
| `misc.anr_missed_pings` | integer, 1 to 20 | `5` | number of missed pings before showing the ANR dialog |
| `misc.screencopy_force_8b` | boolean | `true` | forces 8 bit screencopy |
| `misc.disable_scale_notification` | boolean | `false` | disables notification popup when a monitor fails to set a suitable scale |
| `misc.size_limits_tiled` | boolean | `false` | whether to apply minsize and maxsize rules to tiled windows |
| `misc.bell_sound` | string | `"default"` | path to custom wav/ogg system bell. `none` or an empty string mute it. `default` uses the system's current one. |
| `misc.new_float_force_onscreen` | integer | `2` | whether new floating windows must be placed fully/partially on-screen |
| `misc.float_force_onscreen` | integer | `0` | whether existing floating windows must remain fully/partially on-screen |
| `layers.allow_new_top_layers_over_existing_fullscreen` | boolean | `true` | If false, newly mapped layers are not allowed to render over existing covering fullscreen window. Note that fullscreen hides all pre-existing top layers regardless of this setting |
| `layers.layers_hog_keyboard_focus` | boolean | `true` | If true, will make keyboard-interactive layers keep their focus on mouse move. |
| `binds.pass_mouse_when_bound` | boolean | `false` | if disabled, will not pass the mouse events to apps / dragging windows around if a keybind has been triggered. |
| `binds.scroll_event_delay` | integer, 0 to 2000 | `300` | in ms, how many ms to wait after a scroll event to allow passing another one for the binds. |
| `binds.workspace_back_and_forth` | one of `"disabled"` (0), `"all_monitors"` (1), `"per_monitor"` (2) (or the number) | `"disabled"` | An attempt to switch to the currently focused workspace will instead switch to the previous workspace. |
| `binds.hide_special_on_workspace_change` | boolean | `false` | If enabled, changing the active workspace will hide the special workspace on the monitor. |
| `binds.allow_workspace_cycles` | boolean | `false` | If enabled, workspaces don't forget their previous workspace. |
| `binds.workspace_center_on` | integer, 0 to 1 | `1` | Whether switching workspaces should center the cursor on the workspace (0) or on the last active window (1) |
| `binds.focus_preferred_method` | integer, 0 to 1 | `0` | sets the preferred focus finding method when using focuswindow/movewindow/etc with a direction. |
| `binds.ignore_group_lock` | boolean | `false` | If enabled, dispatchers like moveintogroup, moveoutofgroup and movewindoworgroup will ignore lock per group. |
| `binds.movefocus_cycles_fullscreen` | boolean | `false` | If enabled, when on a fullscreen window, movefocus will cycle fullscreen. |
| `binds.movefocus_cycles_groupfirst` | boolean | `false` | If enabled, when in a grouped window, movefocus will cycle windows in the groups first. |
| `binds.disable_keybind_grabbing` | boolean | `false` | If enabled, apps that request keybinds to be disabled will not be able to do so. |
| `binds.window_direction_monitor_fallback` | boolean | `true` | If enabled, moving a window or focus over the edge of a monitor with a direction will move it to the next monitor. |
| `binds.allow_pin_fullscreen` | boolean | `false` | Allows fullscreen to pinned windows, and restore their pinned status afterwards |
| `binds.client_requested_fs_uses_layout_handler` | boolean | `true` | If false, client requested FS will use default FS handler |
| `binds.drag_threshold` | integer, 0 to 2147483647 | `0` | Movement threshold in pixels for window dragging and c/g bind flags. 0 to disable. |
| `binds.drag_center_window` | boolean | `true` | If enabled, dragging a tiled or fullscreen window will center it on the cursor when it becomes floating. |
| `xwayland.enabled` | boolean | `true` | allow running applications using X11 |
| `xwayland.use_nearest_neighbor` | boolean | `true` | uses the nearest neighbor filtering for xwayland apps, making them pixelated rather than blurry |
| `xwayland.force_zero_scaling` | boolean | `false` | forces a scale of 1 on xwayland windows on scaled displays. |
| `xwayland.create_abstract_socket` | boolean | `false` | Create the abstract Unix domain socket for XWayland |
| `opengl.nvidia_anti_flicker` | boolean | `true` | reduces flickering on nvidia at the cost of possible frame drops on lower-end GPUs. |
| `render.direct_scanout` | one of `"disable"` (0), `"enable"` (1), `"auto"` (2) (or the number) | `"disable"` | Enables direct scanout. |
| `render.expand_undersized_textures` | boolean | `true` | Whether to expand textures that have not yet resized to be larger. |
| `render.xp_mode` | boolean | `false` | Disable back buffer and bottom layer rendering. |
| `render.ctm_animation` | one of `"disable"` (0), `"enable"` (1), `"auto"` (2) (or the number) | `"auto"` | Whether to enable a fade animation for CTM changes. |
| `render.cm_enabled` | boolean | `true` | Enable Color Management pipelines (requires restart to fully take effect) |
| `render.send_content_type` | boolean | `true` | Report content type to allow monitor profile autoswitch |
| `render.cm_auto_hdr` | one of `"disable"` (0), `"hdr"` (1), `"hdredid"` (2) (or the number) | `"hdr"` | Auto-switch to hdr mode when fullscreen app is in hdr |
| `render.new_render_scheduling` | boolean | `false` | enable new render scheduling, which should improve FPS on underpowered devices. |
| `render.async_commit` | boolean | `false` | Submit eligible output commits asynchronously. |
| `render.non_shader_cm` | one of `"disable"` (0), `"always"` (1), `"ondemand"` (2), `"ignore"` (3) (or the number) | `"ignore"` | Enable CM without shader. |
| `render.cm_sdr_eotf` | string | `"default"` | Default transfer function for displaying SDR apps. |
| `render.commit_timing_enabled` | boolean | `true` | Enable commit timing proto. Requires restart |
| `render.icc_vcgt_enabled` | boolean | `true` | Enable sending VCGT ramps to KMS with ICC profiles |
| `render.use_shader_blur_blend` | boolean | `false` | Use experimental blurred bg blending |
| `render.use_fp16` | one of `"disable"` (0), `"enable"` (1), `"auto"` (2) (or the number) | `"auto"` | Use experimental internal FP16 buffer. |
| `render.keep_unmodified_copy` | one of `"disable"` (0), `"enable"` (1), `"auto"` (2) (or the number) | `"auto"` | Keep umodified SDR frame copy for sreensharing. |
| `render.non_shader_cm_interop` | one of `"disable"` (0), `"enable"` (1), `"auto"` (2) (or the number) | `"auto"` | non_shader_cm interaction with ctm proto (blue-light filters and similar). |
| `render.fp16_sdr_tf` | one of `"monitor"` (0), `"linear"` (1) (or the number) | `"monitor"` | Internal workbuffer transfer function for fp16 in SDR mode |
| `render.cm_tonemap` | one of `"off"` (0), `"on"` (1), `"clamp"` (2), `"limited"` (3), `"bt2390"` (4) (or the number) | `"bt2390"` | the tone mapping of HDR content brighter than its output, for windows without a tonemap window rule and for the shell's layers: bt2390 the ITU-R BT.2390 EETF (1:1 below a knee, the content peak on the output's peak), on the extended Reinhard curve, limited a knee curve, clamp clips at the output's peak, off none |
| `render.not_shown_fifo_lock` | one of `"always"` (0), `"ignore_unfocused"` (1), `"never"` (2) (or the number) | `"always"` | Control fifo locking for not shown surfaces. always - use fifo lock for any surface, ignore_unfocused - ignore render_unfocused windows, never - skip locking invisible surfaces |
| `cursor.invisible` | boolean | `false` | don't render cursors |
| `cursor.no_hardware_cursors` | one of `"Disabled"` (0), `"Enabled"` (1), `"Auto"` (2) (or the number) | `"Auto"` | disables hardware cursors. |
| `cursor.no_break_fs_vrr` | one of `"disable"` (0), `"enable"` (1), `"auto"` (2) (or the number) | `"auto"` | disables scheduling new frames on cursor movement for fullscreen apps with VRR enabled. |
| `cursor.min_refresh_rate` | integer, 10 to 500 | `24` | minimum refresh rate for cursor movement when no_break_fs_vrr is active. |
| `cursor.hotspot_padding` | integer, 0 to 20 | `0` | the padding, in logical px, between screen edges and the cursor |
| `cursor.inactive_timeout` | number, 0.0 to 1000.0 | `0.0` | in seconds, after how many seconds of cursor's inactivity to hide it. Set to 0 for never. |
| `cursor.no_warps` | boolean | `false` | if true, will not warp the cursor in many cases |
| `cursor.persistent_warps` | boolean | `false` | When a window is refocused, the cursor returns to its last position relative to that window. |
| `cursor.warp_on_change_workspace` | one of `"disable"` (0), `"enable"` (1), `"force"` (2) (or the number) | `"disable"` | Move the cursor to the last focused window after changing the workspace. |
| `cursor.warp_on_monitor_change` | one of `"same_as_warp_on_change_workspace"` (-1), `"disable"` (0), `"enable"` (1), `"force"` (2) (or the number) | `"same_as_warp_on_change_workspace"` | Move the cursor to the last focused window when focusing a different monitor. |
| `cursor.warp_on_toggle_special` | one of `"disable"` (0), `"enable"` (1), `"force"` (2) (or the number) | `"disable"` | Move the cursor to the last focused window when toggling a special workspace. |
| `cursor.default_monitor` | string | `""` | the name of a default monitor for the cursor to be set to on startup |
| `cursor.zoom_factor` | number, 1.0 to 10.0 | `1.0` | the factor to zoom by around the cursor. 1 means no zoom. |
| `cursor.zoom_rigid` | boolean | `false` | whether the zoom should follow the cursor rigidly or loosely |
| `cursor.zoom_disable_aa` | boolean | `false` | If enabled, when zooming, no antialiasing will be used |
| `cursor.zoom_detached_camera` | boolean | `true` | Detaches the camera from the mouse when zoomed in |
| `cursor.hide_on_key_press` | boolean | `false` | Hides the cursor when you press any key until the mouse is moved. |
| `cursor.hide_on_touch` | boolean | `true` | Hides the cursor when the last input was a touch input until a mouse input is done. |
| `cursor.hide_on_tablet` | boolean | `false` | Hides the cursor when the last input was a tablet input until a mouse input is done. |
| `cursor.use_cpu_buffer` | one of `"disable"` (0), `"enable"` (1), `"auto"` (2) (or the number) | `"auto"` | Makes HW cursors use a CPU buffer. |
| `cursor.sync_gsettings_theme` | boolean | `true` | sync xcursor theme with gsettings |
| `cursor.warp_back_after_non_mouse_input` | boolean | `false` | warp the cursor back to where it was after using a non-mouse input to move it. |
| `ecosystem.no_update_news` | boolean | `false` | disable the popup that shows up when you update HyperWM to a new version. |
| `ecosystem.no_donation_nag` | boolean | `false` | disable the popup that shows up twice a year encouraging to donate. |
| `ecosystem.enforce_permissions` | boolean | `false` | whether to enable permission control. |
| `debug.overlay` | boolean | `false` | print the debug performance overlay. |
| `debug.damage_blink` | boolean | `false` | flash damaged areas |
| `debug.gl_debugging` | boolean | `false` | enable OpenGL debugging and error checking. |
| `debug.disable_logs` | boolean | `true` | disable logging to a file |
| `debug.disable_time` | boolean | `true` | disables time logging |
| `debug.damage_tracking` | one of `"disable"` (0), `"monitor"` (1), `"full"` (2) (or the number) | `"full"` | redraw only the needed bits of the display. |
| `debug.enable_stdout_logs` | boolean | `false` | enables logging to stdout |
| `debug.manual_crash` | integer, 0 to 1 | `0` | set to 1 and then back to 0 to crash HyperWM. |
| `debug.suppress_errors` | boolean | `false` | if true, do not display config file parsing errors. |
| `debug.disable_scale_checks` | boolean | `false` | disables verification of the scale factors. |
| `debug.error_limit` | integer, 0 to 20 | `5` | limits the number of displayed config file parsing errors. |
| `debug.error_position` | one of `"top"` (0), `"bottom"` (1) (or the number) | `"top"` | sets the position of the error bar. |
| `debug.colored_stdout_logs` | boolean | `true` | enables colors in the stdout logs. |
| `debug.log_damage` | boolean | `false` | enables logging the damage. |
| `debug.pass` | boolean | `false` | enables render pass debugging. |
| `debug.full_cm_proto` | boolean | `false` | claims support for all cm proto features (requires restart) |
| `debug.ds_handle_same_buffer` | boolean | `true` | Special case for DS with unmodified buffer |
| `debug.ds_handle_same_buffer_fifo` | boolean | `true` | Special case for DS with unmodified buffer unlocks fifo |
| `debug.render_solitary_wo_damage` | boolean | `false` | Render solitary window with empty damage |
| `debug.vfr` | boolean | `true` | controls the VFR status of HyperWM. Do not turn off unless debugging |
| `debug.invalidate_buffers` | one of `"disable"` (0), `"enable"` (1) (or the number) | `"enable"` | allow buffer invalidation. |
| `debug.invalidate_fp16` | one of `"disable"` (0), `"enable"` (1), `"auto"` (2) (or the number) | `"enable"` | allow fp16 buffer invalidation. |
| `layout.single_window_aspect_ratio` | vector `{ x, y }` | `{ 0.0, 0.0 }` | If specified, whenever only a single window is open, it will be coerced into the specified aspect ratio. |
| `layout.single_window_aspect_ratio_tolerance` | number, 0.0 to 1.0 | `0.1` | Minimum distance for single_window_aspect_ratio to take effect. |
| `dwindle.force_split` | one of `"follow_mouse"` (0), `"left"` (1), `"right"` (2) (or the number) | `"follow_mouse"` | force a split direction for new windows |
| `dwindle.preserve_split` | boolean | `false` | if enabled, the split will not change regardless of what happens to the container. |
| `dwindle.smart_split` | boolean | `false` | if enabled, allows a more precise control over the window split direction based on the cursor's position. |
| `dwindle.smart_resizing` | boolean | `true` | if enabled, resizing direction will be determined by the mouse's position on the window. |
| `dwindle.permanent_direction_override` | boolean | `false` | if enabled, makes the preselect direction persist. |
| `dwindle.special_scale_factor` | number, 0.0 to 1.0 | `1.0` | specifies the scale factor of windows on the special workspace |
| `dwindle.split_width_multiplier` | number, 0.1 to 3.0 | `1.0` | specifies the auto-split width multiplier |
| `dwindle.use_active_for_splits` | boolean | `true` | whether to prefer the active window or the mouse position for splits |
| `dwindle.default_split_ratio` | number, 0.1 to 1.9 | `1.0` | the default split ratio on window open. |
| `dwindle.split_bias` | one of `"directional"` (0), `"current"` (1) (or the number) | `"directional"` | specifies which window will receive the split ratio. |
| `dwindle.precise_mouse_move` | boolean | `false` | if enabled, bindm movewindow will drop the window more precisely depending on where your mouse is. |
| `master.allow_small_split` | boolean | `false` | enable adding additional master windows in a horizontal split style |
| `master.special_scale_factor` | number, 0.0 to 1.0 | `1.0` | the scale of the special workspace windows. |
| `master.mfact` | number, 0.0 to 1.0 | `0.55` | the size as a percentage of the master window. |
| `master.new_status` | string | `"slave"` | `master`: new window becomes master; `slave`: new windows are added to slave stack; `inherit`: inherit from focused window |
| `master.new_on_top` | boolean | `false` | whether a newly open window should be on the top of the stack |
| `master.new_on_active` | string | `"none"` | `before`, `after`: place new window relative to the focused window; `none`: place new window according to new_on_top. |
| `master.orientation` | string | `"left"` | default placement of the master area |
| `master.slave_count_for_center_master` | integer, 0 to 10 | `2` | when using orientation=center, make the master window centered only when at least this many slave windows are open. |
| `master.center_master_fallback` | string | `"left"` | Set fallback for center master when slaves are less than slave_count_for_center_master |
| `master.center_ignores_reserved` | boolean | `false` | centers the master window on monitor ignoring reserved areas |
| `master.smart_resizing` | boolean | `true` | if enabled, resizing direction will be determined by the mouse's position on the window. |
| `master.drop_at_cursor` | boolean | `true` | when enabled, dragging and dropping windows will put them at the cursor position. |
| `master.always_keep_position` | boolean | `false` | whether to keep the master window in its configured position when there are no slave windows |
| `master.focus_master_on_close` | boolean | `false` | when enabled, closing a window focuses the master window |
| `scrolling.fullscreen_on_one_column` | boolean | `true` | when enabled, a single column on a workspace will always span the entire screen. |
| `scrolling.column_width` | number, 0.1 to 1.0 | `0.5` | the default width of a column. |
| `scrolling.focus_fit_method` | one of `"center"` (0), `"fit"` (1) (or the number) | `"fit"` | When a column is focused, what method should be used to bring it into view |
| `scrolling.follow_focus` | integer | `1` | Behaviour of the scrolling tape when a window is in focus. 0: Focus doesn't cause tape move. 1: Focus may cause tape move, mouse click always moves the tape. 2: Focus may cause tape move. |
| `scrolling.follow_min_visible` | number, 0.0 to 1.0 | `0.4` | when a window is focused, require that at least a given fraction of it is visible for focus to follow |
| `scrolling.explicit_column_widths` | string | `"0.333, 0.5, 0.667, 1.0"` | A comma-separated list of preconfigured widths for colresize +conf/-conf |
| `scrolling.direction` | string | `"right"` | Direction in which new windows appear and the layout scrolls |
| `scrolling.wrap_focus` | boolean | `true` | Determines if column focus wraps around |
| `scrolling.wrap_swapcol` | boolean | `true` | Determines if column movement wraps around |
| `experimental.wp_cm_1_2` | boolean | `true` | Allow wp-cm-v1 version 2 |
| `["input-capture"].capture_modifiers` | boolean | `false` | If enabled, modifiers are also captured and sent to the program |
| `["input-capture"].enforce_barriers` | boolean | `true` | If enabled, throw a wayland error when a invalid barrier is received |
| `quirks.prefer_hdr` | one of `"disable"` (0), `"enable"` (1), `"gamescope_only"` (2) (or the number) | `"disable"` | Prefer HDR mode. |
| `quirks.skip_non_kms_dmabuf_formats` | boolean | `false` | Do not report dmabuf formats which cannot be imported into KMS |
| `input.touchdevice.long_press_right_click` | boolean | `false` | A single finger held still on a touch device right-clicks where it rests. |
| `input.touchdevice.long_press_time` | integer, 100 to 5000 | `500` | How long, in ms, the finger has to rest for long_press_right_click. |
| `input.touchdevice.long_press_native_selection` | boolean | `true` | long_press_right_click leaves a resting finger to programs built on Chromium or Gecko, which select the word under it or open their own menu. |
| `gestures.bottom_swipe_touch` | boolean | `false` | take a swipe from the bottom edge of a touchscreen from the client and report it as the bottomswipe IPC event |
| `gestures.bottom_swipe_touch_zone` | integer, 1 to 500 | `32` | in px, how close to the bottom edge of a touchscreen a bottom swipe has to start |
| `gestures.bottom_swipe_touch_fast_zone` | integer, 0 to 1000 | `0` | in px, how far from the bottom edge of a touchscreen a finger already moving up quickly may go down and still start a bottom swipe, for a touchscreen that sees a finger swiped in off its bezel late; 0 for none |
| `gestures.bottom_swipe_touch_fast_time` | integer, 1 to 500 | `30` | in ms, how soon after going down a finger beyond bottom_swipe_touch_zone has to have moved up past the touch slop |
| `desktop.tablet_mode` | one of `"auto"` (0), `"on"` (1), `"off"` (2) (or the number) | `"auto"` | tablet mode: auto follows a convertible's tablet mode switch, on and off hold it |
| `desktop.auto_rotate` | one of `"off"` (0), `"tablet"` (1), `"always"` (2) (or the number) | `"off"` | automatic rotation of the built-in panel with the accelerometer (iio-sensor-proxy): off, only in tablet mode, or always |
| `desktop.rotate_output` | string | `""` | the output automatic rotation turns; empty for the first built-in panel (eDP, LVDS or DSI) |
| `desktop.rotation_lock` | boolean | `false` | keep the panel's rotation as it is (the rotation lock of automatic rotation) |
| `desktop.workspaces_per_monitor` | integer, 0 to 100 | `0` | workspaces per monitor: the monitor at index k of the order (connected monitors from the left, then from the top; an unplugged one keeps its place) holds workspaces k*N+1 to (k+1)*N; 0 for off |
| `desktop.overview` | boolean | `true` | the window overview (desks as rows over the wallpaper, a desk's live windows as a row of covers, docs/OVERVIEW.md); off: the overview dispatcher does nothing and bottom-edge swipes are posted as the bottomswipe IPC events |
| `desktop.power_button` | one of `"auto"` (0), `"suspend"` (1), `"logind"` (2) (or the number) | `"auto"` | the power button: auto suspends a laptop, tablet, convertible or phone with it and wakes the displays when one is off, and leaves a desktop machine to logind; suspend does that on every machine; logind leaves the key to logind's HandlePowerKey |

### Lists

The entries of a list are made by its function (`hyperwm.bind{...}`, `hyperwm.window_rule{...}`, ...) or by `hyperwm.add(list, entry)`. Entries with the same identity combine as the table says; entries without identity accumulate.

| List | Also | Identity | Within a file | Across files | Order across files |
|---|---|---|---|---|---|
| `monitors` |  | `output` | merged field by field | a higher rank overrides the fields it sets | lower ranks first |
| `devices` |  | `name` | merged field by field | a higher rank overrides the fields it sets | lower ranks first |
| `binds` |  | `submap`, `mods`, `key`, `flags` | kept in order | a higher rank replaces the entry | lower ranks first |
| `curves` |  | `name` | a later entry replaces an earlier one | a higher rank replaces the entry | lower ranks first |
| `animations` |  | `name` (the field `leaf`) | kept in order | a higher rank replaces the entry | lower ranks first |
| `gestures` |  | `fingers`, `direction`, `mods` | kept in order | a higher rank replaces the entry | lower ranks first |
| `window_rules` | `window-rules` | `name`, when not empty | merged field by field | a higher rank overrides the fields it sets | lower ranks first |
| `layer_rules` | `layer-rules` | `name`, when not empty | merged field by field | a higher rank overrides the fields it sets | lower ranks first |
| `workspace_rules` | `workspace-rules` | `workspace` | merged field by field | a higher rank overrides the fields it sets | lower ranks first |
| `env` |  | `name` | kept in order | a higher rank replaces the entry | lower ranks first |
| `exec` |  | `name`, when not empty | kept in order | a higher rank replaces the entry | lower ranks first |
| `permissions` |  | `binary`, `type` | kept in order | a higher rank replaces the entry | higher ranks first (the first match decides) |

#### `monitors`

one monitor rule per entry; a later entry for the same output updates the earlier rule: the fields it sets replace their values, the others are kept.

| Field | Type | Default | Description |
|---|---|---|---|
| `output` | string | required | the output's name or desc:<description>; an empty name is the rule for every output no other rule names |
| `mode` | string | `"preferred"` | preferred, highres, highrr, maxwidth, <width>x<height>[@<rate>] or modeline <modeline> |
| `position` | string | `"auto"` | auto, auto-left, auto-right, auto-up, auto-down, auto-center-* or <x>x<y> |
| `scale` | string | `"auto"` | auto or a number |
| `reserved` | integer\|integer[]\|string | `{ 0, 0, 0, 0 }` | reserved area (top, right, bottom, left) |
| `reserved_area` | integer\|integer[]\|string | `{ 0, 0, 0, 0 }` | reserved area (top, right, bottom, left), the second spelling |
| `disabled` | boolean | `false` | disable the output |
| `transform` | integer | `0` | wl_output transform, 0 to 7 |
| `mirror` | string | `""` | the output to mirror |
| `bitdepth` | integer | `8` | colour depth, 8 or 10 |
| `cm` | string | `"srgb"` | colour management preset (auto, srgb, wide, edid, hdr, hdredid) |
| `sdr_eotf` | string | `"default"` | transfer function used for SDR content |
| `sdrbrightness` | number | `1.0` | SDR brightness in HDR mode |
| `sdrsaturation` | number | `1.0` | SDR saturation in HDR mode |
| `vrr` | integer | `-1` | variable refresh, -1 (global setting) to 3 |
| `icc` | string | `""` | path of an ICC profile |
| `supports_wide_color` | integer | `0` | override the EDID: -1 no, 0 as reported, 1 yes |
| `supports_hdr` | integer | `0` | override the EDID: -1 no, 0 as reported, 1 yes |
| `sdr_min_luminance` | number | `0.2` | SDR minimum luminance in cd/m² |
| `sdr_max_luminance` | integer | `80` | SDR maximum luminance in cd/m² |
| `min_luminance` | number | `-1.0` | override the minimum luminance (-1: as reported) |
| `max_luminance` | integer | `-1` | override the maximum luminance (-1: as reported) |
| `max_avg_luminance` | integer | `-1` | override the maximum average luminance (-1: as reported) |
| `kiosk` | boolean | `false` | HyperWM option: make the output a kiosk output, cut off from the desktop and showing one program's window (docs/KIOSK.md); needs an output name |
| `kiosk_exec` | string | `""` | HyperWM option: a command line (run with /bin/sh -c) to keep running on the kiosk output; restarted with a growing delay |
| `kiosk_over_lock` | boolean | `false` | HyperWM option: keep showing the kiosk output while the session is locked (by default it is blank) |

#### `devices`

one device per entry; a later entry for the same name overrides the fields it sets.

| Field | Type | Default | Description |
|---|---|---|---|
| `name` | string | required | the device's name as hyperctl devices lists it |
| `sensitivity` | number | `0.0` | pointer sensitivity, -1.0 to 1.0 |
| `accel_profile` | string | `""` | acceleration profile (adaptive, flat, custom ...) |
| `rotation` | integer | `0` | rotation in degrees, 0 to 359 |
| `kb_file` | string | `""` | path of a keymap file |
| `kb_layout` | string | `"us"` | XKB layouts |
| `kb_variant` | string | `""` | XKB variants |
| `kb_options` | string | `""` | XKB options |
| `kb_rules` | string | `""` | XKB rules |
| `kb_model` | string | `""` | XKB model |
| `repeat_rate` | integer | `25` | key repeat rate, 0 to 200 |
| `repeat_delay` | integer | `600` | key repeat delay in ms, 0 to 2000 |
| `natural_scroll` | boolean | `false` | natural scrolling |
| `tap_button_map` | string | `""` | lrm or lmr |
| `numlock_by_default` | boolean | `false` | enable num lock at start |
| `resolve_binds_by_sym` | boolean | `false` | match binds by keysym of this keyboard's layout |
| `disable_while_typing` | boolean | `true` | disable the touchpad while typing |
| `clickfinger_behavior` | boolean | `false` | clickfinger button mapping |
| `middle_button_emulation` | boolean | `false` | middle button emulation |
| `tap_to_click` | boolean | `true` | tap to click |
| `tap_and_drag` | boolean | `true` | tap and drag |
| `drag_lock` | integer | `0` | drag lock, 0 to 2 |
| `left_handed` | boolean | `false` | left-handed mode |
| `scroll_method` | string | `""` | 2fg, edge, on_button_down or no_scroll |
| `scroll_button` | integer | `0` | button for on_button_down scrolling, 0 to 300 |
| `scroll_button_lock` | boolean | `false` | scroll button lock |
| `scroll_points` | string | `""` | custom acceleration points for scrolling |
| `scroll_factor` | number | `1.0` | scroll multiplier, 0.0 to 100.0 |
| `transform` | integer | `-1` | transform of a touch or tablet device (-1: the output's) |
| `output` | string | `""` | the output a touch or tablet device maps to |
| `enabled` | boolean | `true` | enable the device |
| `region_position` | number[]\|string | `{ 0.0, 0.0 }` | tablet region position |
| `absolute_region_position` | boolean | `false` | region position in global coordinates |
| `region_size` | number[]\|string | `{ 0.0, 0.0 }` | tablet region size |
| `relative_input` | boolean | `false` | relative tablet input |
| `active_area_position` | number[]\|string | `{ 0.0, 0.0 }` | tablet active area position in mm |
| `active_area_size` | number[]\|string | `{ 0.0, 0.0 }` | tablet active area size in mm |
| `flip_x` | boolean | `false` | flip the x axis |
| `flip_y` | boolean | `false` | flip the y axis |
| `drag_3fg` | integer | `0` | three-finger drag, 0 to 2 |
| `keybinds` | boolean | `true` | binds react to this keyboard |
| `share_states` | integer | `0` | share key states of virtual keyboards, 0 to 2 |
| `release_pressed_on_close` | boolean | `false` | release pressed keys when a virtual keyboard closes |
| `tags` | string | `""` | tags of the device |

#### `binds`

one bind per entry, registered in order.

| Field | Type | Default | Description |
|---|---|---|---|
| `keys` | string | required | key string of the bind (SUPER + SHIFT + Q, mouse:272, catchall) |
| `dispatcher` | string | required | dispatcher name in the classic syntax (exec, killactive, workspace ...) or one the embedded shell registers |
| `arg` | string | `""` | the dispatcher's argument string |
| `enabled` | boolean | `true` | whether the bind is active |
| `submap` | string | `""` | the submap the bind belongs to; empty: the default map |
| `submap_reset` | string | `""` | the submap that submap resets to |
| `repeating` | boolean | `false` | repeat while held |
| `locked` | boolean | `false` | also while the session is locked |
| `release` | boolean | `false` | fire on release |
| `non_consuming` | boolean | `false` | pass the key on to the client |
| `auto_consuming` | boolean | `false` | consume only when the dispatcher succeeds |
| `transparent` | boolean | `false` | cannot be shadowed by other binds |
| `ignore_mods` | boolean | `false` | fire regardless of modifiers |
| `dont_inhibit` | boolean | `false` | fire even when shortcuts are inhibited |
| `long_press` | boolean | `false` | fire on a long press |
| `submap_universal` | boolean | `false` | active in every submap |
| `mouse` | boolean | `false` | a mouse bind (drag to move or resize) |
| `click` | boolean | `false` | fire on a click (press and release without movement) |
| `drag` | boolean | `false` | fire on a drag |
| `allow_input_capture` | boolean | `false` | fire even while input is captured |
| `description` | string | `""` | a description of the bind |
| `device_list` | string[] | `{}` | the devices the bind is limited to (or excluded from) |
| `device_inclusive` | boolean | `true` | device_list includes (true) or excludes (false) devices |

#### `curves`

one curve per entry; a later curve of the same name replaces an earlier one.

| Field | Type | Default | Description |
|---|---|---|---|
| `name` | string | required | the curve's name, used by animations |
| `type` | string | required | bezier or spring |
| `points` | number[][] | `{}` | bezier: the two control points, coordinates from -1.0 to 2.0 (required for type bezier) |
| `stiffness` | number | `250.0` | spring: stiffness, above 0.5 (required for type spring) |
| `damping` | number | `25.0` | spring: damping, above 0.5 (required for type spring) |
| `mass` | number | `1.0` | spring: mass, above 0.5 (required for type spring) |

#### `animations`

one animation tree node per entry, applied in order.

| Field | Type | Default | Description |
|---|---|---|---|
| `leaf` | string | required | the animation tree node (global, windows, windowsIn, fade, workspaces ...) |
| `enabled` | boolean | `true` | enable the animation |
| `speed` | number | `0.0` | speed, 0.0 to 100.0 (required when enabled) |
| `bezier` | string | `""` | the bezier curve's name |
| `spring` | string | `""` | the spring curve's name (used when bezier is empty) |
| `style` | string | `""` | style (slide, popin 80%, fade ...) |

#### `gestures`

one gesture per entry, registered in order.

| Field | Type | Default | Description |
|---|---|---|---|
| `fingers` | integer | required | number of fingers, 2 to 9 |
| `direction` | string | required | swipe direction or pinch (horizontal, vertical, left, right, up, down, pinch, pinchin, pinchout) |
| `action` | string | required | workspace, resize, move, special, close, float, fullscreen, cursor_zoom, scroll_move, unset, or dispatcher (runs a dispatcher with arg) |
| `mods` | string | `""` | modifiers that must be held |
| `scale` | number | `1.0` | delta scale, -10.0 to -0.1 or 0.1 to 10.0 |
| `disable_inhibit` | boolean | `false` | also when shortcuts are inhibited |
| `workspace_name` | string | `""` | special: the special workspace |
| `mode` | string | `""` | float and fullscreen: the mode; cursor_zoom: the mode |
| `zoom_level` | string | `""` | cursor_zoom: the zoom level |
| `dispatcher` | string | `""` | dispatcher: the dispatcher name in the classic syntax, or one the embedded shell registers |
| `arg` | string | `""` | dispatcher: its argument string |

#### `window_rules`

one rule per entry, evaluated in order.

| Field | Type | Default | Description |
|---|---|---|---|
| `name` | string | `""` | rule name; entries with the same name merge into one rule |
| `enabled` | boolean | `true` | whether the rule applies |
| `match` | table<string, string\|boolean\|number> | `{}` | match properties to values (s, b or x): class, title, initial_class, initial_title, tag, xwayland, float, fullscreen, pin, focus, group, modal, fullscreen_state_internal, fullscreen_state_client, workspace, content, xdg_tag |

Other fields: window rule effects to values (s, b, x or d): float, tile, fullscreen, maximize, center, pseudo, no_initial_focus, pin, fullscreen_state, move, size, monitor, workspace, group, suppress_event, content, no_close_for, scrolling_width, rounding, border_size, rounding_power, scroll_mouse, scroll_touchpad, animation, idle_inhibit, opacity, tag, max_size, min_size, border_color, persistent_size, allows_input, dim_around, decorate, focus_on_activate, keep_aspect_ratio, nearest_neighbor, no_anim, no_blur, no_dim, no_focus, no_follow_mouse, no_max_size, no_shadow, no_glow, no_wobble, no_shortcuts_inhibit, opaque, force_rgbx, sync_fullscreen, immediate, xray, render_unfocused, no_screen_share, no_vrr, no_auto_hdr, stay_focused, confine_pointer, no_xdg_drags, tonemap, kiosk.

#### `layer_rules`

one rule per entry, evaluated in order.

| Field | Type | Default | Description |
|---|---|---|---|
| `name` | string | `""` | rule name; entries with the same name merge into one rule |
| `enabled` | boolean | `true` | whether the rule applies |
| `match` | table<string, string\|boolean\|number> | `{}` | match properties to values (s, b or x): namespace and the other layer match properties |
| `no_anim` | boolean | `false` | no animation |
| `blur` | boolean | `false` | blur behind the surface |
| `blur_popups` | boolean | `false` | blur behind its popups |
| `ignore_alpha` | number | `0.0` | ignore pixels below this alpha when blurring, 0.0 to 1.0 |
| `dim_around` | boolean | `false` | dim everything around |
| `xray` | boolean | `false` | blur only the wallpaper |
| `animation` | string | `""` | animation style |
| `order` | integer | `0` | order among surfaces of its layer |
| `above_lock` | integer | `0` | show above the lock screen, 0 to 2 |
| `no_screen_share` | boolean | `false` | hide from screen sharing |

Other fields: layer rule effects that plugins register at run time, to values (s, b, x or d).

#### `workspace_rules`

one rule per entry; rules for the same workspace merge in order.

| Field | Type | Default | Description |
|---|---|---|---|
| `workspace` | string | required | workspace selector (1, name:web, special:magic, w[tv1], f[1] ...) |
| `enabled` | boolean | `true` | whether the rule applies |
| `monitor` | string | `""` | the output the workspace belongs to |
| `default` | boolean | `false` | the output's default workspace |
| `persistent` | boolean | `false` | keep the workspace when empty |
| `gaps_in` | integer\|integer[]\|string | `{ 5, 5, 5, 5 }` | inner gaps (top, right, bottom, left) |
| `gaps_out` | integer\|integer[]\|string | `{ 20, 20, 20, 20 }` | outer gaps |
| `float_gaps` | integer\|integer[]\|string | `{ 0, 0, 0, 0 }` | gaps of floating windows |
| `border_size` | integer | `-1` | border size (-1: unchanged) |
| `no_border` | boolean | `false` | no borders |
| `no_rounding` | boolean | `false` | no rounding |
| `decorate` | boolean | `true` | decorations |
| `no_shadow` | boolean | `false` | no shadows |
| `on_created_empty` | string | `""` | command run when the workspace is created empty |
| `default_name` | string | `""` | default name |
| `layout` | string | `""` | layout of the workspace |
| `animation` | string | `""` | workspace animation style |
| `layout_opts` | table<string, string\|boolean\|number> | `{}` | layout options to values (s, b, x or d) |

#### `env`

one variable per entry, set in order.

| Field | Type | Default | Description |
|---|---|---|---|
| `name` | string | required | variable name |
| `value` | string | required | value |
| `dbus` | boolean | `false` | also export it to the D-Bus activation environment |

#### `exec`

one command per entry, run in order.

| Field | Type | Default | Description |
|---|---|---|---|
| `command` | string | required | the command (run by /bin/sh -c) |
| `name` | string | `""` | entry name, so that a later file can replace or remove the entry; an unnamed entry is exec-<n> in messages (its position in the list, from 1) |
| `when` | string | `"start"` | start (once at startup), reload (at every configuration load) or shutdown (at exit) |
| `rules` | table<string, string\|boolean\|number> | `{}` | window rule effects for the windows of the started process |

#### `permissions`

one rule per entry, the first matching rule decides.

| Field | Type | Default | Description |
|---|---|---|---|
| `binary` | string | required | regular expression matching the executable's path |
| `type` | string | required | screencopy, cursorpos, plugin or keyboard |
| `mode` | string | required | ask, allow or deny |
<!-- END GENERATED KEY REFERENCE -->
