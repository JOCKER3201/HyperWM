# HyperWM's packages

Scope: how HyperWM and the Rust HyperDE are packaged for the cports tree (apk), which files each package installs, why
they sit beside the packages that are already on a machine, how the source tarball is made and what the shell's package
has to provide. The shell runs only embedded in HyperWM (section 5). Nothing here is built by the project itself: the
templates live in the cports tree, in `user/hyperwm/` and `user/hyperde-rust/`.

The packages follow `docs/PICTURE.md` (binary names, crates) and `docs/DESKTOP.md` (the session). The version of every
package is 0.0.1; a new release of the package with the same version raises `pkgrel`.

## 1. Packages

Two templates build from one tarball. cports names a subpackage `<template>-<suffix>`, so a package called
`hyperde-rust` cannot be a subpackage of `hyperwm`; the Rust HyperDE has a template of its own.

| Package | Template | Contents |
|---|---|---|
| `hyperwm` | `user/hyperwm` | the compositor, `hyperctl`, `start-hyperwm`, the packaged defaults (`hyperwm.lua`), the libinput device quirks, man pages, licences |
| `hyperwm-portal` | `user/hyperwm` (subpackage `portal`) | `xdg-desktop-portal-hyperwm`, its D-Bus service, portal definition and portals.conf files |
| `hyperde-rust` | `user/hyperde-rust` | `hyperde` (crate `hyperde`), `hyperde-zram` (its own crate `hyperde-zram`), the HyperWM session entry, the packaged defaults of HyperDE (`hyperde.lua` and the mode overlay), the zram service files |
| `hyperde-rust-desktop` | `user/hyperde-rust` (subpackage `desktop`) | the HyperDE session entry for the embedded shell and the component link to the shell's prefix |

Both templates build with `cargo` in HyperWM's workspace (`build_wrksrc = "hyperwm"`), with the crates vendored in
`prepare`, and run no tests (`!check`: the tests need lavapipe, and the acceptance suites of `docs/ACCEPTANCE.md` run in
the project). Only the shipped binaries are built: `--bin` leaves out the test-only ones (`hyperwm-test-dialog`,
`hyperwm-test-xwayland`, `hyperwm-fake-compositor`).

### 1.1 `hyperwm`

| Path | What |
|---|---|
| `/usr/lib/hyperwm/bin/hyperwm`, `hyperctl`, `start-hyperwm` | the binaries, in a prefix of their own (section 3) |
| `/usr/bin/hyperwm`, `hyperctl`, `start-hyperwm` | links to them |
| `/usr/share/HyperDE/defaults/hyperwm.lua` | the packaged defaults of HyperWM (`crates/config/data/defaults/hyperwm.lua`): the first-launch binds, rules and animations, and the options whose packaged value differs from the built-in one. It is the lowest layer under the user's `hyperwm.lua` (docs/CONFIG.md) |
| `/usr/share/hypertk/libinput/*.quirks` | the device quirks of the input stack (52 files, section 1.1.1) |
| `/usr/share/man/man1/hyperwm.1`, `hyperctl.1`, `start-hyperwm.1` | man pages |
| `/usr/share/licenses/hyperwm/` | `LICENSE`, `NOTICE`, every file of `LICENSES/`, and HyperTK's `NOTICE` and `LICENSES/` as `NOTICE.hypertk` and `hypertk-<name>` |

Run-time dependencies: `hwdata-pnp` (monitor names, `pnp.ids`),
`libwacom` (the tablet database in `/usr/share/libwacom`, read by the input stack), `mesa-gbm-libs` (libgbm is opened
with `dlopen`), `vulkan-loader` (so is libvulkan), `xkeyboard-config` (the keyboard layouts) and `xwayland` (the program
the compositor starts for X11 clients). Shared libraries that are linked are found by cports itself. The compositor
itself opens no other library at run time; libpam is opened only by the shell embedded in it (section 5). The programs it
runs are `/bin/sh` (the `exec` dispatchers, kiosk commands) and `Xwayland`. The settings are Lua files that need no service: the
`dconf` package is not a dependency of `hyperwm` (section 1.1.3). Seat access goes through the seat daemon or
logind of the machine: neither is a dependency here (`hyperde-rust` depends on `elogind`).

#### 1.1.1 The libinput quirks

`hypertk-libinput` (HyperTK, `crates/libinput`) is the port of libinput's device quirks loader. Its default data
directory is `/usr/share/hypertk/libinput` (`LIBINPUT_QUIRKS_DIR` in `src/libinput.rs`; a build can replace it with
`HYPERTK_LIBINPUT_QUIRKS_DIR`, and the run-time variable `LIBINPUT_QUIRKS_DIR` replaces it again, as in libinput itself).
The files are the `*.quirks` files of `crates/libinput/quirks/`, copied unchanged from the `quirks/` directory of libinput
1.31.3 (MIT; `crates/libinput/quirks/VENDORED.md`). The only crates that depend on `hypertk-libinput` are HyperWM's
`hyperwm-backend` and `hyperwm-compositor`, so the `hyperwm` package installs the directory, from the HyperTK tree of the
tarball (`../hypertk/crates/libinput/quirks/*.quirks`). The embedded shell links the compositor and therefore the crate,
but it is covered by its dependency on `hyperwm`; a package of any other program that uses the crate needs the same
files (HyperTK itself has no package, so it owns none). Only the `*.quirks` files are installed: the loader reads nothing else of the directory,
and upstream does not install the format description (`README.md`) either. The licence of the files is libinput's MIT
licence; its text is in the licence directory of the package twice, as `libinput-MIT.txt` (HyperWM's `LICENSES/`) and
`hypertk-MIT-libinput.txt` (HyperTK's). The local override file `/etc/libinput/local-overrides.quirks` is read after
them when it exists; the package installs none. The directory is not the one of the system's libinput package
(`/usr/share/libinput`), so the two never share a file.

#### 1.1.2 The defaults directory

The settings of HyperWM and HyperDE are Lua files (docs/CONFIG.md). The packages install their defaults, and no GSettings schema
and no dconf profile or database any more (`/usr/share/glib-2.0/schemas/org.hyperde.hyperwm.gschema.xml`, `/etc/dconf/profile/*`
and `/etc/dconf/db/*` are no longer installed; `org.hyperde.session` has no schema either). The defaults directory is
`<datadir>/HyperDE/defaults`, with `/usr/share` as the data directory (the build variable `HYPERDE_DATADIR`; there is no search in
`XDG_DATA_DIRS`):

| Path | Package | Source |
|---|---|---|
| `/usr/share/HyperDE/defaults/hyperwm.lua` | `hyperwm` | `crates/config/data/defaults/hyperwm.lua` |
| `/usr/share/HyperDE/defaults/hyperde.lua` | `hyperde-rust` | `crates/hyperde/data/defaults/hyperde.lua` (comments only: HyperDE's built-in values are its defaults) |
| `/usr/share/HyperDE/defaults/hyperde/hyperwm.lua` | `hyperde-rust` | `crates/hyperde/data/defaults/hyperde/hyperwm.lua`, HyperDE's defaults for `hyperwm.lua`; in a HyperDE session they replace HyperWM's standalone defaults |

The shell's package adds `hyper-shell.lua` to the same directory. All of them are owned by root and not writable by others, as
the file checks require (docs/CONFIG.md section 14), and none of them is a configuration file (no `etcfiles`): a package
upgrade replaces them, and a running session reloads them.

There is no tool that moves settings from dconf, `config.toml` or `portal.conf`, and no package for one (docs/CONFIG.md section 12).

#### 1.1.3 `dconf` is a soft dependency

HyperWM uses dconf for one thing only: it writes the GNOME cursor theme and size keys (`cursor-theme`, `cursor-size` of
`org.gnome.desktop.interface`, with `cursor:sync_gsettings_theme` on) that GTK applications read: it looks the schema up in the
GSettings schema directories (the `gsettings-desktop-schemas` data) and writes through the dconf writer service with a client of
its own. Without a writer nothing is written, and that is logged. So `hyperwm` and `hyperde-rust` do not depend on `dconf` any
more; it stays installed on a desktop because GTK applications need it, and the shell's package, `hyper-shell-rust`, keeps the
dependency because it bridges its settings to dconf for them.

### 1.2 `hyperwm-portal`

| Path | What |
|---|---|
| `/usr/lib/hyperwm/bin/xdg-desktop-portal-hyperwm` | the portal backend |
| `/usr/share/dbus-1/services/org.freedesktop.impl.portal.desktop.hyperwm.service` | the D-Bus service, made from `crates/portal/data/*.service.in` with `@LIBEXECDIR@` replaced by `/usr/lib/hyperwm/bin` |
| `/usr/share/xdg-desktop-portal/portals/hyperwm.portal` | the portal definition (`UseIn=HyperDE;HyperWM;`) |
| `/usr/share/xdg-desktop-portal/hyperwm-portals.conf`, `hyperde-portals.conf` | which backend serves which interface in a HyperWM and in a HyperDE session |
| `/usr/share/hyperwm/portal/config.sample` | a commented sample of the `portal` section of `hyperde.lua` with every default (`crates/portal/data/config.sample`); the portal reads that section (docs/CONFIG.md section 11) |
| `/usr/share/man/man1/xdg-desktop-portal-hyperwm.1` | man page |

Depends on `hyperwm`, `pipewire` and `xdg-desktop-portal`. The two portals.conf files send ScreenCast, Screenshot,
GlobalShortcuts and InputCapture to `hyperwm` and everything else to `gtk`; their names are the lower-cased
`XDG_CURRENT_DESKTOP` of the two kinds of session (`HyperDE`, `HyperWM`).

### 1.3 `hyperde-rust`

| Path | What |
|---|---|
| `/usr/lib/hyperde-rust/bin/hyperde`, `hyperde-zram` | the binaries: `hyperde` is built from `crates/hyperde`, `hyperde-zram` from `crates/hyperde-zram` (`cargo build -p hyperde -p hyperde-zram`) |
| `/usr/bin/hyperde-rust` | link to `hyperde`; the command is not called `hyperde` here (section 2) |
| `/usr/bin/hyperde-zram` | link to `hyperde-zram`; the zram service files run this path |
| `/usr/lib/hyperde-rust/root/hyperde`, `root/hyperwm` | the component root (section 4): links to `..` and to `../../hyperwm` |
| `/usr/share/wayland-sessions/hyperwm.desktop` | the session entry of HyperWM alone (`hyperde --standalone`) |
| `/usr/share/HyperDE/defaults/hyperde.lua`, `hyperde/hyperwm.lua` | the packaged defaults of HyperDE (section 1.1.2) |
| `/usr/lib/dinit.d/hyperde-zram` | the dinit service of the zram helper (split into the automatic `-dinit` package) |
| `/usr/share/dbus-1/system-services/org.hyperde.Memory1.service` | bus activation of the zram helper |
| `/usr/share/dbus-1/system.d/org.hyperde.Memory1.conf` | its system bus policy |
| `/usr/share/polkit-1/actions/org.hyperde.memory.policy` | its polkit action |
| `/usr/share/hyperde-rust/zram.conf` | an example of the zram configuration |
| `/usr/share/man/man1/hyperde.1`, `man8/hyperde-zram.8` | man pages (`crates/hyperde/data/man/hyperde.1`, `crates/hyperde-zram/data/man/hyperde-zram.8`) |

The zram service files (the dinit service, the bus activation file and policy, the polkit action and `zram.conf`) are in
`crates/hyperde-zram/data/zram/`. The binary name, its path and `/etc/hyperde/zram.conf` are as they were before the crate
was split off. `hyperde-zram` links neither mlua nor HyperTK's Lua crates (`cargo xtask no-lua-check`): the root helper
reads no Lua, and `zram.conf` stays a plain `key = value` file.

The package has no file of its own in `/etc`; `/etc/hyperde/zram.conf` is the administrator's. The dinit service and the bus activation file are alternatives, as the
service file says: neither is enabled by the package, and a second instance of the helper cannot own the bus name and
exits. Without `/etc/hyperde/zram.conf` the helper runs with its defaults, so the example only needs copying when
something is to change.

Depends on `hyperwm`, `hyperwm-portal`, `dbus`, `elogind`, `polkit`, `xdg-desktop-portal` and
`xdg-desktop-portal-gtk`, and on `kmod` (`modprobe zram`), `util-linux-mkfs` (`mkswap`) and `util-linux-mount` (`swapon`,
`swapoff`), the programs `hyperde-zram` runs by name (with `PATH=/usr/sbin:/usr/bin:/sbin:/bin`). The session manager
itself runs `dbus-daemon` (the `dbus` package) when the login session has no session bus.

### 1.4 `hyperde-rust-desktop`

| Path | What |
|---|---|
| `/usr/share/wayland-sessions/hyperde-hyperwm.desktop` | the session entry "HyperDE on HyperWM" (`hyperde`, with the embedded shell) |
| `/usr/lib/hyperde-rust/root/hyper-shell` | link to `../../hyper-shell-rust`, the shell's prefix (section 5) |

Depends on `hyperde-rust`, `at-spi2-core` (the accessibility bus the shell's on-screen keyboard follows) and
`hyper-shell-rust`, the shell's own package, which ships the embedded binary (section 5). The template lists each
component link as an allowed broken symlink in the package that carries it (`root/hyperwm` in `hyperde-rust`,
`root/hyper-shell` in `hyperde-rust-desktop`): they point into packages of other templates.

## 2. Side by side with what is installed

A machine may have the Python HyperDE session, the QML shell (`hyper-shell`), the Rust shell (`hyper-shell-rust`) and
`dms` installed. (The Rust shell's package changes with this work: it ships the embedded binary and loses `/usr/bin`
entries, section 5; what it installed before is not touched by the two templates.) Nothing here replaces, upgrades, provides or conflicts with them, by package name or by file path; the
person who uses them switches to the Rust session when he wants to, by choosing its session entry.

- No package of these two templates is called `hyperde`, `hyper-shell`, `hyper-shell-rust` or `dms`, and none provides
  one of these names or their `cmd:` names. The new `cmd:` names are `hyperwm`, `hyperctl`, `start-hyperwm`, `hyperde-rust`, `hyperde-zram`
  and `xdg-desktop-portal-hyperwm`.
- `/usr/bin/hyperde` and `/usr/share/wayland-sessions/hyperde.desktop` belong to the Python package; the Rust command is
  `/usr/bin/hyperde-rust` and its entries are `hyperwm.desktop` and `hyperde-hyperwm.desktop`.
- The Python package keeps its components under `/usr/lib/hyperde`, which is also the root HyperDE assumes when
  `$HYPERDE_ROOT` is not set. The Rust session entries set `HYPERDE_ROOT=/usr/lib/hyperde-rust/root` so that HyperDE
  never scans that tree (section 4).
- The settings of the Rust session are in `~/.config/HyperDE/` and its defaults in `/usr/share/HyperDE/defaults`, names that no other
  package uses; the session does not set `DCONF_PROFILE`.
- `/usr/lib/hyperwm`, `/usr/lib/hyperde-rust`, `/usr/share/hyperwm`, `/usr/share/hyperde-rust`,
  `/usr/share/HyperDE` and `/usr/share/hypertk` are new directories.

The check was repeated when the shell became embedded-only: every installed path of both templates (binaries, links,
data, session entries, the defaults, the dinit, bus and polkit files, the man pages, the licence directories) was looked up
with `apk info -W` over the whole system, and the packages `hyperde`, `hyper-shell`, `hyper-shell-rust` and `dms` were
listed with `apk info -L`; the planned `cmd:` names were searched with `apk search -e cmd:...`. No path is owned by an
installed package and no `cmd:` name exists. The one directory shared with another package is
`/usr/lib/hyper-shell-rust`, which the component link of `hyperde-rust-desktop` points at and which the shell's package
owns.

## 3. Paths

cports allows no `/usr/libexec`. HyperWM's programs live in `/usr/lib/hyperwm/bin` and HyperDE's in
`/usr/lib/hyperde-rust/bin`, each with the layout HyperDE expects of a component prefix (`bin/`, `share/`), and the
commands that people type are links in `/usr/bin`. The D-Bus service of the portal runs the binary from
`/usr/lib/hyperwm/bin`. Files in `/etc` need the `etcfiles` option, so everything else that has a choice is an example in
`/usr/share/<package>`.

## 4. The component root

HyperDE starts the compositor as `start-hyperwm --path hyper-shell` (HyperDE mode) or `start-hyperwm --path hyperwm`
(standalone mode) and puts `$HYPERDE_ROOT/<component>/bin` first in `PATH` for every directory under the root
(`crates/hyperde/src/session/env.rs`: `component_prefixes`, `COMPONENT_ORDER`). The packaged root is a directory of links:

```
/usr/lib/hyperde-rust/root/hyperde     -> ..                       (hyperde-rust)
/usr/lib/hyperde-rust/root/hyperwm     -> ../../hyperwm            (hyperde-rust)
/usr/lib/hyperde-rust/root/hyper-shell -> ../../hyper-shell-rust   (hyperde-rust-desktop)
```

`start-hyperwm --path hyper-shell` therefore finds `hyper-shell` in the shell's own prefix, `hyperwm` in HyperWM's, and
the session's `hyperde` in HyperDE's, and no other program of any of the three prefixes shadows a command of the
system. The shell's prefix is `/usr/lib/hyper-shell-rust`: its `bin/` holds the one binary `hyper-shell` (the shell's
other commands are in `/usr/bin`), and its `share/` (which then also goes first in `XDG_DATA_DIRS`) holds only
`hyper-shell/`, the shell's own data. The session entries set the variable in their `Exec` line (`env HYPERDE_ROOT=... hyperde`), the one place a login
manager gives a session entry.

## 5. What the shell's package must provide

The shell is embedded in the compositor: its binary is the one that calls `hyperwm_compositor::main::main(args, Some(shell
factory))`, linked from HyperWM's compositor crate, and it is not a client of the compositor any more. It is packaged by
the shell's own template (`user/hyper-shell-rust`), which this project does not edit. There is no `hyper-shell-rust-embedded`
subpackage: the shell's package ships the embedded binary, and `hyperde-rust-desktop` depends on `hyper-shell-rust`.

What `hyperde-rust-desktop` and the session need from it:

1. The binary installed as `/usr/lib/hyper-shell-rust/bin/hyper-shell`, in a `bin/` that holds nothing else, and **no
   `/usr/bin` entry for it** (no `/usr/bin/hyper-shell-rust` link either): HyperDE finds it through the component root
   (section 4), by `start-hyperwm --path hyper-shell`. The commands the shell uses from `PATH` (the screenshot tool, the
   settings launcher) stay in `/usr/bin`.
2. The shell's data reachable from the binary as `<directory of the executable>/../share/hyper-shell`, that is
   `/usr/lib/hyper-shell-rust/share/hyper-shell` (fonts and the PAM service file).
3. A build from a tarball whose HyperWM tree is the same tree (the same commit, the same files) as the one the `hyperwm`
   package was built from, so that the compositor linked into the shell matches the installed `hyperwm`, `hyperctl` and
   `start-hyperwm`. The two packages are made from one packed tree.
4. Run-time dependencies: `hyperwm` (which brings the compositor's own needs: `hwdata-pnp`, `libwacom`,
   `mesa-gbm-libs`, `vulkan-loader`, `xkeyboard-config`, `xwayland`, and the libinput quirks, section 1.1.1), and what the
   shell adds: `linux-pam-libs` (libpam, opened by the lock screen) and `polkit` (the shell's authentication agent runs
   `/usr/lib/polkit-1/polkit-agent-helper-1`). The list in the shell's template should name the compositor's needs itself
   as well (`hwdata-pnp`, `xkeyboard-config`, `vulkan-loader`, `mesa-gbm-libs`, `xwayland`), so that it stays
   correct if `hyperwm`'s list changes.
5. None of the files of `hyperwm`: no `hyperwm`, `hyperctl`, `start-hyperwm` or portal binary, no
   no defaults file of HyperWM or HyperDE (it adds only its own `hyper-shell.lua` to `/usr/share/HyperDE/defaults`), no session entry, no portals.conf, no quirks. It then conflicts neither with
   `hyperwm` nor with the installed packages.
6. HyperWM's licence files (`LICENSE`, `NOTICE`, `LICENSES/*`), because the binary links HyperWM's code, among it
   `crates/overview` under Apache-2.0, and HyperTK's.
7. A binary built with panics that unwind (`panic = "unwind"`: the compositor's shell isolation catches shell panics) and
   without the test-only binaries of `hyperwm-compositor`.

## 6. The source tarball

The sources are packed by hand from the working trees into the cports tree's `sources/hyperwm-0.0.1/` (and, as the same
file, `sources/hyperde-rust-0.0.1/`), like the other templates of this project do. `cargo xtask dist` makes it, run
in the HyperWM tree:

```
cargo xtask dist --name hyperwm --version 0.0.1 --tree <HyperWM tree> --tree <HyperTK tree> --output <directory>
```

It stores every file git does not ignore (tracked files, and untracked files that no ignore rule hides) of each tree
below `hyperwm-0.0.1/<name of the tree's directory>/`, so the tarball has `hyperwm/` and `hypertk/` side by side, as
HyperWM's manifests expect (`../../../hypertk/crates/...`). Entries are sorted, owned by 0:0 with no owner names, and
have mode 0644 or 0755 (the executable bit); their time is `SOURCE_DATE_EPOCH` when it is set, else the newest commit
time of the trees. Names too long for a ustar header go into pax headers. The gzip header holds no name and no time.
The same trees therefore give the same bytes. The tool only reads the trees and refuses an output directory inside one.
It prints the path and the SHA-256, which goes into `sha256` of both templates. The command lives in
`xtask/src/dist.rs` (with its tests in `xtask/src/dist/`).

Because the tarball holds the files of the working tree, a build packages what is on disk, uncommitted work included.
Pack from the tree that is to be released.

## 7. Open points

These are checked when the packages are finished (the templates were written without building anything):

1. The sum in both templates is a placeholder (64 zeros) until the tarball is packed; both sources directories get the
   same file, and the shell's template gets the same tree.
2. `hyperde-rust-desktop` depends on `hyper-shell-rust`, whose template has to ship the embedded binary as described in
   section 5 before the two can be installed together.
3. The dinit service of `hyperde-zram` writes its dependency as `depends-on = dbus`; cports' linter prefers
   `depends-on: dbus` (a warning only).
4. `url` of both templates names the HyperDE project page, as the shell's template does, because neither package has a
   repository of its own yet.
5. `./cbuild lint` passes for both templates; `cbuild pkg` has not been run (its cargo vendoring downloads crates).
6. The compositor embeds Lua 5.5 (`hyperwm-lua`, through `mlua` with its vendored `lua-src`, MIT; compiled by the
   C compiler of the build environment, statically linked: no run-time dependency, so neither template depends on a Lua
   package). Their licence texts are in `LICENSES/` (`lua-MIT.txt`, `mlua-MIT.txt`, `lua-src-MIT.txt`) with entries in
   `NOTICE`, and the packages' licence directories are made from `LICENSES/`, so they ship with the binary.
7. The tablet database (`libwacom`) and the seat daemon are run-time needs of the compositor that are not linked
   libraries; `libwacom` is a dependency of `hyperwm`, the seat daemon is not (section 1.1).
8. The session's key bindings run the embedded shell's dispatcher `hyper-shell` (argument `shell drawer`, `shell lock`
   and so on), not a program, so they need no `hyper-shell` in `PATH`. `start-hyperwm --path hyper-shell` finds the
   shell binary through the component prefix of a HyperDE session, because the shell has no `/usr/bin` entry.
