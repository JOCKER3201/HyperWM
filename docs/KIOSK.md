# HyperWM's kiosk outputs

A kiosk output is reserved for one program's window and cut off from the desktop. It is meant for screens that only
show things, such as statistics or animations: a display built into the computer's case, or a monitor nobody works on.
Cage (MIT) is a whole compositor for this; HyperWM provides it per output, beside the desktop.

## 0. Decision and status

- Owner's decision, 2026-12-27: a mode as close to Cage as possible and separated from the rest of the desktop, rather
  than the monocle layout.
- Built by the unit kiosk of the fleet Picture and tools, 2026-12-28, with the session-security review's fixes
  (section 7 records what was built and the choices made for the open points). The owner started the fleet with
  sections 2 to 4 as the defaults, and they are built as written. As-built differences and additions:
  - the lock exception of section 5 exists as the monitor rule field `kiosk_over_lock` (off by default: a kiosk output
    is black while the session is locked);
  - the window rule effect `kiosk none` keeps a window off a kiosk output;
  - a kiosk program's layer surfaces get no keyboard interactivity and its popup grabs are denied, and no window of a
    process with a kiosk window goes to the background;
  - `kiosk_exec`'s program is stopped through its pidfd's process group;
  - in Xwayland's layout a kiosk output stands after the desktop's outputs, which is not its Wayland place when the
    desktop's outputs are not in one row;
  - not built: virtual (headless) kiosk outputs for USB case displays (section 5: not planned until one is used).
- Section 1 holds the owner's decisions. Sections 2 to 4 are the defaults the fleet built. Section 5 lists the open
  points; section 7 says which choice was built for each.

## 1. Owner's decisions

1. A kiosk output only shows things; nobody works on it. It works as Cage does, separated from the rest of the desktop,
   not as a layout of it.
2. It holds only one window, and only a non-dialog one.
3. A dialog of the program running there shows only on the focused monitor, on its current desk.
4. A second ordinary window of that program is treated as a dialog.
5. Dialogs and second windows do not take the focus automatically.
6. A program gets onto a kiosk output only through a terminal command or a dedicated GUI.

## 2. The kiosk window and dialogs (proposed defaults)

- **The kiosk window** is the program's first ordinary toplevel.
  - It is fullscreen at the output's size and stays so: requests to leave fullscreen or to move to another output are
    ignored.
  - It has no decorations.
  - It gets no keyboard focus and no pointer. Its toplevel state still says activated, so that toolkits neither dim it
    nor slow its animations down.
- **A dialog** is a toplevel with a parent (`xdg_toplevel.set_parent`) or one marked by xdg-dialog-v1. Dialogs and
  second windows open floating and centred on the focused monitor's current workspace.
- **No automatic focus.** The compositor sets the window state `NO_INITIAL_FOCUS` on these windows itself; it is the
  state the window rule effect `no_initial_focus` sets. The compositor also ignores their activation requests
  (xdg-activation) and leaves them out of the focus fallback when another window closes. They get the focus only when
  the user clicks them or switches to them.

## 3. Separation (proposed defaults)

- **Configuration.** Two new fields of the `monitors` list (`hyperwm.monitor{ output = "HDMI-A-1", kiosk = true }` in
  `hyperwm.lua`, docs/CONFIG.md) mark the output; the entry's `output` field matches it
  by name or by `desc:<description>`, as for every monitor rule.
  - `kiosk` (b, default false) makes it a kiosk output.
  - `kiosk_exec` (s, default empty) names a program to keep running on it.
- **The desktop does not know the output.**
  - It holds no workspace of the desktop's. The kiosk window lives on a hidden workspace of its own.
  - It is not in the overview.
  - `focusmonitor`, `movetoworkspace`, `movewindow` and dragging cannot reach it.
  - The cursor's layout leaves it out, so the pointer never enters it.
  - No client gets the keyboard focus there.
- **The shell is not told about it.** `Host::outputs` and `Event::OutputAdded` leave it out, so the shell puts no panel,
  wallpaper or notification there. The contract does not change.
  - IPC's `monitors` request (with or without `all`) lists it with `"kiosk": true`, so that the settings keep it out of
    the screen layout, identify, screen size and keyboard pages and show it on the kiosk page (proposed).
  - Output management (wlr-output-management) still lists it, so that its mode and scale can be set (proposed).
- **Other clients do not see it.** The display's global filter (`filter_globals` in `compositor.rs`, used today for
  security contexts) hides its `wl_output` from every client that is not one of its own (section 4). Other programs
  therefore cannot put a window or a layer surface, such as a panel or a wallpaper, there.
- **Its window is not listed.** foreign-toplevel (ext and wlr), the embed host's windows and their events, and IPC's
  `clients` request leave the kiosk window out, so that no dock or task bar shows a window it cannot activate;
  `hyperwm kiosk list` names what runs there (proposed). The program's dialogs and second windows on the desktop are
  ordinary desktop windows and are listed.
- **The kiosk's own clients see every output.** The dialogs they show on a desktop output therefore get that output's
  `enter` and scale as usual. Where their windows appear is the window policy's decision (section 2). Their layer
  surfaces go to the kiosk output.
- **The kiosk's clients are sandboxed.** They see none of the privileged globals that the security-context filter
  hides (screencopy, toplevel management, data control and the like). Whether this is a security boundary or only
  keeps the display apart is an open point (section 5).
- **Capture.** Screen sharing and screencopy do not offer the output (Picture and tools).

## 4. Starting programs (proposed defaults)

- **A socket per output.** Every kiosk output gets its own Wayland socket in the runtime directory, `kiosk-<connector>`:
  it takes the connector's name even when the rule matched the output by `desc:`.
  - The compositor listens on the socket itself and creates the clients that connect, as it does for the
    security-context protocol's sandboxed clients (`protocols/security_context.rs`).
  - It records each such client's kiosk output; the global filter and the window policy read that record.
  - The wayland-server crate needs no change.
- **The command.** Subcommands of the `hyperwm` binary, over HyperWM's IPC as the request `kiosk`:
  - `hyperwm kiosk run <output> -- <program> [arguments]` asks the compositor for the socket's name and starts the
    program itself with `WAYLAND_DISPLAY` set to it, so the program keeps the caller's environment and working directory;
  - `hyperwm kiosk stop <output>` asks the kiosk window to close;
  - `hyperwm kiosk list` lists the kiosk outputs and what runs on them.
- **A GUI.** A page of HyperTK's settings application (HyperTK's work) shows the kiosk outputs, lets the user pick the
  program for each from the desktop entries, and says whether it starts with the session (`kiosk_exec`).
- **`kiosk_exec`.** Here the compositor starts the program, on the output's socket, when the output appears. It
  restarts the program, with a growing delay, after it exits, and stops it when the output goes away. This works in
  standalone HyperWM as well, so HyperDE needs nothing extra.
- **X11 programs.** They share one Xwayland and cannot use the socket. A new window rule effect `kiosk <output>` sends an
  X11 window there instead, matched by class or title.
- **When the kiosk window closes**, the output stays black until the next program starts. A dialog or second window
  still open on the desktop does not move to the kiosk output.
- **Splash screens.** A program whose first window is a splash screen would hand the output to the splash. A window rule
  (class or title) keeps such a window off the kiosk.
  *As built:* the window rule effect `kiosk none` (matched by class or title, as any window rule) exempts a window of
  a kiosk program: it is a secondary window, shown on the desktop, floating, centred and without the focus, and the
  program's next window becomes the kiosk window.
- **Popups.** Menus and tooltips stay with the kiosk window, as the protocol places them. Without input they do not
  appear anyway.

## 5. Open points (the owner decides)

- **Session lock.** The lock protocol requires every output to be covered while the session is locked. The shell, which
  locks the session, does not know the kiosk output (section 3), so HyperWM covers it itself. Proposed: HyperWM blanks
  the kiosk output while locked. Showing it through the lock, for example for temperatures, would be a deliberate
  exception: an option, off by default.
- **Idle.** The shell's idle policy does not know the kiosk output either, so HyperWM switches its power itself.
  Proposed: it turns off and on together with the desktop's outputs; the alternative is that it stays on.
- **Sandbox.** Whether the kiosk's clients stay sandboxed (section 3), or whether a program shown there may, for
  example, list the desktop's windows.
- **Dialog urgency.** Whether a dialog that appears without the focus is marked urgent, with the shell's attention hint.
- **Displays that are not DRM outputs.** Many small case displays are USB devices fed with pictures over their own
  protocol. For them HyperWM would offer a virtual, headless kiosk output, and a small bridge program would send its
  frames to the panel. This is not planned until such a display is used.
- **Touch.** A kiosk display with a touch panel gets no input, being display-only. Whether its touches should reach the
  program is open.

## 6. Plan

- **One unit of the fleet Picture and tools.** It covers:
  - the monitor rule fields `kiosk` and `kiosk_exec`, the window rule effect `kiosk`, and the regenerated schema;
  - the separation in the desktop model (cursor layout, focus, workspaces, dispatchers), in the overview's model adapter
    (`enabled_monitors`), in the embed host's output list and in the global filter;
  - the kiosk sockets, their clients and the sandbox;
  - the window policy of section 2 and `kiosk_exec`;
  - the IPC request and the `hyperwm kiosk` command.
- **Tests** on the headless backend with two outputs: the separation, the window policy, dialogs and second windows
  without focus, and the lock.
- **No contract change.** HyperTK's settings page is HyperTK's work.
- **Licence.** HyperWM's own code, BSD-3-Clause. Cage (MIT) is the model for the behaviour; no code is taken from it.

## 7. As built (unit kiosk, fleet Picture and tools)

- **Where.** `crates/compositor/src/kiosk/` (`kiosk_manager`, `policy`, `socket`, `exec`, `render`, `ipc`); the
  subcommands are in `src/bin/hyperwm.rs`; the tests are `tests/kiosk.rs` with `tests/kiosk_support/`, `tests/kiosk_render.rs` (frames of
  a kiosk output on lavapipe: black when empty, the kiosk window, black while locked, `kiosk_over_lock`) and
  `tests/kiosk_xwayland.rs` (the window rule effect `kiosk` on an X11 window, against a real Xwayland).
- **Configuration.** The monitor rule fields `kiosk` and `kiosk_exec` as proposed, and `kiosk_over_lock` (the lock
  exception of section 5, off by default); the window rule effect `kiosk <output>` (and `kiosk none`, which keeps a window off the kiosk output). A `kiosk` field on the rule for
  every output (an empty `output`) is ignored, and a kiosk output mirrors nothing. A rule that turns an output into
  a kiosk output (or back) reconnects it.
- **Separation.** A kiosk output is a monitor of `all_monitors()` but not of `monitors()`, as a mirror is not; its
  hidden workspace is a named workspace (`kiosk:<connector>`) that is not in the workspace state, announces no event
  and is never moved. It stands in a row to the right of the desktop's layout. Everything that asks for the desktop's
  monitors (queries, the pointer, the focus, the dispatchers, ext-workspace, the overview, the embed host and its
  events) therefore leaves it out; the renderer, damage, the dmabuf feedback, output management, `monitors` in IPC
  and the lock use `kiosk_manager::monitors_with_kiosk()`.
- **Choices for the open points.** Sandbox: the kiosk's clients are sandboxed as proposed (no setting). Lock: blank
  while locked, `kiosk_over_lock` keeps an output on. Idle: the kiosk outputs follow the desktop's power. Dialog
  urgency: none (the most conservative choice: a dialog is not marked urgent). Touch: a kiosk output gets no input.
  Virtual outputs: not built.
- **`kiosk_exec`.** `/bin/sh -c <command>` in a process group of its own, `WAYLAND_DISPLAY` set to the socket's name;
  the restart delay is 1 s, doubling to 30 s, and starts anew after a run of 60 s; a stopped program gets SIGTERM and
  SIGKILL after 3 s. The group is signalled through the program's pidfd (`PIDFD_SIGNAL_PROCESS_GROUP`, Linux 6.9), so
  that the late SIGKILL never reaches a later group that took the number of a program already gone; an older kernel
  signals by the number only while the program still runs.
- **No input, also on request.** A kiosk program's layer surfaces get no keyboard interactivity (an exclusive one
  would hold the desktop's keyboard), and its `xdg_popup.grab` is denied (the popup is dismissed), since a grab would
  hand it the keyboard and the pointer. Its windows, and every window of a process with a kiosk window, never go to
  the background (docs/BACKGROUND.md section 3.1): the overview's close button closes them as before.
- **`hyperwm kiosk run`** replaces itself with the program (`exec`), so the program keeps the caller's environment and
  working directory and the exit status is its own.
- **Drawing.** `kiosk::render::draw_kiosk_monitor` clears to black, then draws the ordinary workspace walk of the
  output's hidden workspace. `render_all_clients_for_workspace_mode` does not apply the session lock's stop to a kiosk
  output (no lock surface ever covers it, and the embedded shell's lock does not name a lock client), so the lock is
  decided by the kiosk frame alone: black, unless `kiosk_over_lock`.
- **X11 clients.** A kiosk output stands after the desktop's outputs in Xwayland's layout (the packed row of
  `MonitorPositionController::arrange`, with `xwayland:force_zero_scaling` honoured), which is not its place in the
  Wayland layout when the desktop's outputs are not in one row.
