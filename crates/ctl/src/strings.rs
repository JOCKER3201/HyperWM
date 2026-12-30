// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit ctl-start; docs/PICTURE.md.
//
// The program is called `hyperctl` in every usage text (docs/PICTURE.md: the binary names), and the product is HyperWM where a text names it (the notification system, the config reload, `instances`, `version`); the colour format of `notify` is "the same as for colors in the config".
// The entries of `eval` and `repl` say that they run Lua in the compositor (docs/SCRIPTING.md); the entry of `plugin` says that HyperWM answers it with an error, because it has no plugin API (docs/MAP.md, section 7).

//! The usage and help texts of `hyperctl`.

/// The general usage text: printed without arguments, for an unknown flag and for `--help`
/// of a command without a help text of its own.
pub const USAGE: &str = r#"usage: hyperctl [flags] <command> [args...|--help]

commands:
    activewindow        → Gets the active window name and its properties
    activeworkspace     → Gets the active workspace and its properties
    animations          → Gets the current config'd info about animations
                          and beziers
    binds               → Lists all registered binds
    clients             → Lists all windows with their properties
    configerrors        → Lists all current config parsing errors
    configfiles         → Lists the config files and their status
    configsources       → Shows which file and line each config value
                          comes from
    cursorpos           → Gets the current cursor position in global layout
                          coordinates
    decorations <window_regex> → Lists all decorations and their info
    devices             → Lists all connected keyboards and mice
    dismissnotify [amount] → Dismisses all or up to AMOUNT notifications
    dispatch <dispatcher> [args] → Issue a dispatch to call a keybind
                          dispatcher with arguments
    eval <code>         → Run a Lua string in the compositor and print what
                          it returns
    getoption <option>  → Gets the config option status (values)
    globalshortcuts     → Lists all global shortcuts
    instances           → Lists all running instances of HyperWM with
                          their info
    keyword <name> <value> → Issue a keyword to call a config keyword
                          dynamically (a runtime value above the config
                          files, until reload);
                          'keyword reset <name> [selector]' drops runtime
                          values
    kill                → Issue a kill to get into a kill mode, where you can
                          kill an app by clicking on it. You can exit it
                          with ESCAPE
    layers              → Lists all the surface layers
    layouts             → Lists all layouts available (including plugin'd ones)
    monitors            → Lists active outputs with their properties,
                          'monitors all' lists active and inactive outputs
    notify ...          → Sends a notification using the built-in HyperWM
                          notification system
    output ...          → Allows you to add and remove fake outputs to your
                          preferred backend
    plugin ...          → Issue a plugin request (not supported by HyperWM:
                          answers with an error)
    reload [config-only] → Issue a reload to force reload the config. Pass
                          'config-only' to disable monitor reload
    repl [code]         → Enter interactive Lua REPL mode (^D to exit)
                          or run one Lua string and print the result
    rollinglog          → Prints tail of the log. Also supports -f/--follow
                          option
    setcursor <theme> <size> → Sets the cursor theme and reloads the cursor
                          manager
    seterror <color> <message...> → Sets the hyperctl error string. Color has
                          the same format as in colors in config. Will reset
                          when HyperWM's config is reloaded
    setprop ...         → Sets a window property
    getprop ...         → Gets a window property
    status              → Get internal status information
    switchxkblayout ... → Sets the xkb layout index for a keyboard
    systeminfo          → Get system info
    version             → Prints the HyperWM version, meaning flags, commit
                          and branch of build.
    workspacerules      → Lists all workspace rules
    workspaces          → Lists all workspaces with their properties

flags:
    -j                  → Output in JSON
    -r                  → Refresh state after issuing command (e.g. for
                          updating variables)
    --batch             → Execute a batch of commands, separated by ';'
    --instance (-i)     → use a specific instance. Can be either signature or
                          index in hyperctl instances (0, 1, etc)
    --quiet (-q)        → Disable the output of hyperctl

--help:
    Can be used to print command's arguments that did not fit into this page
    (three dots)"#;

/// The help text of the `notify` command.
pub const NOTIFY_HELP: &str = r#"usage: hyperctl [flags] notify <icon> <time_ms> <color> <message...>

icon:
    Integer of value:
        0       → Warning
        1       → Info
        2       → Hint
        3       → Error
        4       → Confused
        5       → Ok
        6 or -1 → No icon

time_ms:
    Time to display notification in milliseconds

color:
    Notification color. Format is the same as for colors in the config. Use
    0 for default color for icon

message:
    Notification message

flags:
    See 'hyperctl --help'"#;

/// The help text of the `output` command.
pub const OUTPUT_HELP: &str = r#"usage: hyperctl [flags] output <create <backend> | remove <name>>

create <backend>:
    Creates new virtual output. Possible values for backend: wayland, x11,
    headless or auto.

remove <name>:
    Removes virtual output. Pass the output's name, as found in
    'hyperctl monitors'

flags:
    See 'hyperctl --help'"#;

/// The help text of the `plugin` command.
pub const PLUGIN_HELP: &str = r#"usage: hyperctl [flags] plugin <request>

requests:
    load <path>     → Loads a plugin. Path must be absolute
    unload <path>   → Unloads a plugin. Path must be absolute
    list            → Lists all loaded plugins

flags:
    See 'hyperctl --help'"#;

/// The help text of the `setprop` command.
pub const SETPROP_HELP: &str = r#"usage: hyperctl [flags] setprop <regex> <property> <value> [lock]

regex:
    Regular expression by which a window will be searched

property:
    See the wiki for a list of properties

value:
    Property value

lock:
    Optional argument. If lock is not added, will be unlocked. Locking means a
    dynamic windowrule cannot override this setting.

flags:
    See 'hyperctl --help'"#;

/// The help text of the `getprop` command.
pub const GETPROP_HELP: &str = r#"usage: hyperctl [flags] getprop <regex> <property>

regex:
    Regular expression by which a window will be searched

property:
    See the wiki for a list of properties

flags:
    See 'hyperctl --help'"#;

/// The help text of the `switchxkblayout` command.
pub const SWITCHXKBLAYOUT_HELP: &str = r#"usage: [flags] switchxkblayout <device> <cmd>

device:
    You can find the device using 'hyperctl devices' command

cmd:
    'next' for next, 'prev' for previous, or ID for a specific one. IDs are
    assigned based on their order in config file (keyboard_layout),
    starting from 0

flags:
    See 'hyperctl --help'"#;
