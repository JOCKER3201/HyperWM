# HyperWM's home: the windows go under the desktop

Going home sends the windows under the desktop; the desktop is never raised over the windows. The desktop, meaning the
shell's wallpaper and icons on the scene's Desktop layer (in standalone HyperWM, the output's `background` and `bottom`
layer surfaces), stays at the bottom. The windows leave and come back; how they move is a proposed default
(section 2).

## 0. Decision and status

- Owner's decisions, 2026-12-28: the windows go under the desktop instead of the desktop rising over the windows; they
  go with the window close animation and come back with the window open animation.
- Contract 1.4 is in place since 2026-12-28, added by hand (section 4): the module `home` with `HomeState`,
  `Event::Home`, `OutputInfo::home` and the revised `NavigationOutcome::Home`. The compositor emits them since the
  fleet Picture and tools.
- HyperWM's part is built (unit hidden-windows of the fleet Picture and tools, 2026-12-28, with the session-security
  review's fixes): `crates/compositor/src/home/` (`home_manager`, `hidden_state`, with `background` and `launch` for
  docs/BACKGROUND.md), the `home` dispatcher, the overview's hand-over in hyperwm-overview, and the tests
  `crates/compositor/tests/home.rs` and `background.rs` on the headless backend. The owner started the fleet with
  sections 2, 3 and 7 as the defaults, and they are built as written; for the open points of section 6 every proposal
  is built (a new window that takes the focus brings every window back, pinned windows go under, an open special
  workspace closes and opening one ends home, the minimized state in wlr-foreign-toplevel, per output, a workspace
  switch ends home). As-built details and differences (docs/PICTURE.md section 9, "Hidden windows"):
  - a window takes no input from the moment it is sent under (the input block `FOCUS_BLOCK_HIDDEN`), but stops being
    drawn, gets no frame callbacks and is marked `suspended` only once the close animation that carries it has ended;
    while the overview is open on its output, a window hidden for home alone is shown live for the covers;
  - a focus request for a hidden window brings it back only for the reasons keybind, focuswindow, activation,
    switch-to-window and new window; every other focus request is refused, and while the session is locked none
    brings a hidden window back;
  - a hidden window's client may not open a grabbing popup (the grab is denied and the popup dismissed), so it cannot
    read the keyboard while hidden;
  - a transition ends when the windows' animations stop or at a deadline (the longest animation, 1.5 s for springs,
    plus 150 ms); ending home by the dispatcher or the Home outcome gives the focus back to the workspace's last
    focused window;
  - a window capture (toplevel export, the toplevel image capture source) does not stop the frame callbacks a captured
    hidden window gets for it, so it keeps drawing while it is captured (noted by the capture review, kept).
- The shell's part (section 5) is HyperTK's fleet 4.
- Section 1 holds the owner's decisions. Sections 2 to 5 and 7 are the defaults the fleet built (section 5 is
  HyperTK's). Section 6 lists the open points with the choices built.

## 1. Owner's decisions

1. Going home, the windows go under the desktop. The desktop is not raised over the windows.
2. They go with the window close animation: the `windowsOut` animation of the user's animation configuration. This
   replaced the owner's first idea, shrinking combined with fading, which may simply describe how his close animation
   looks.
3. They come back with the window open animation: the `windowsIn` animation of the user's animation configuration.

Why this fits:
- It matches the overview's one background (docs/OVERVIEW.md section 13.1 item 1): one wallpaper lies under everything
  and never moves.
- The video wallpaper keeps its HDR passthrough. While the desktop is raised over the windows, hyper-shell hides the
  video's HDR subsurface and shows the tone-mapped scene texture instead.
- Windows under the desktop need not be drawn, and their clients can be told to stop painting.

## 2. Behaviour (proposed defaults)

### 2.1 The state

- **Per output.** Home is a state of an output: the windows of its current workspace are under the desktop. Kiosk
  outputs (docs/KIOSK.md) have no home.
- **Entering home:**
  - the navigation's Home outcome, a swipe from the bottom edge that goes home, now handled by HyperWM;
  - the `home` dispatcher (`toggle`, `show`, `hide`, with an optional output name): the shell's home button, key
    bindings (a default of HyperDE's configuration, the owner's to set) and gesture bindings. In standalone HyperWM it
    is "show desktop".
  - A Home outcome while a shell overlay (app drawer, shade, power menu) is open on that output only closes the
    overlay, as today; it does not change home.
- **What goes under:**
  - every window of that workspace: tiled, floating, fullscreen and pinned ones;
  - an open special workspace on that output closes first (section 6);
  - layer-shell surfaces stay (panels, docks, notifications), and so do the shell's Panel, Raised and Overlay
    elements.
- **The motion.**
  - The windows go under with the window close animation, with the style, curve and speed of `windowsOut` (the
    owner's decision). It runs on the live windows, not on the fading copy a closed window leaves, and they stay mapped
    and hidden afterwards.
  - They come back with the window open animation, with the style, curve and speed of `windowsIn` (the owner's
    decision), again on the live windows.
  - During the bottom-edge swipe the windows follow the finger as the overview's flights do (docs/OVERVIEW.md section
    13.2 item 12), since the swipe may still end in the overview. When it ends in Home, the close animation runs from
    where they are. The close gesture drives `windowsOut` from a gesture in the same way
    (`crates/compositor/src/managers/input/trackpad/gestures/close_gesture.rs`).
  - A later transition takes over an earlier one from where it is, without a jump: a swipe that turns back, or leaving
    home while the windows are still going under.
  - On a workspace without windows there is no animation; the state and the events change all the same.

### 2.2 While home

- **One hidden state, two reasons.** A window is hidden for home or for the background (apps whose windows left the
  overview, docs/BACKGROUND.md section 3.1), and stays hidden while either holds. The end of home does not bring back a
  background window.
- **Drawing and frames.**
  - The windows are not drawn and take no input.
  - They get no frame callbacks and no presentation feedback.
  - Their toplevels get xdg-shell's `suspended` state, which HyperWM implements. Clients may still commit; their
    commits neither damage the output nor schedule a frame.
- **Focus.**
  - The desktop-wide focused window is cleared for that output's windows, so `killactive` and the other dispatchers
    that act on the active window do nothing.
  - Focus candidates (the fallback when a window closes, `cyclenext`, directional focus, focus that follows the mouse)
    skip the hidden windows.
- **The keyboard.**
  - The focused output decides. While it is home, the keyboard goes to the shell's desktop, which takes it on
    `Event::Home` (section 4).
  - In standalone HyperWM, a `background` or `bottom` layer surface with keyboard interactivity gets the keyboard as
    usual; otherwise no client has it.
  - When the shell goes away while an output is home, the keyboard does not return to a hidden window. It stays with no
    client until home ends.
- **What else stops for the hidden windows:**
  - their popups and grabs, and their Xwayland override-redirect windows, are dismissed;
  - the pointer constraints and keyboard-shortcut inhibitors of a hidden client are released;
  - an interactive move or resize is cancelled;
  - direct scanout, tearing and VRR for a hidden fullscreen window end;
  - idle inhibition by a hidden window still counts.

### 2.3 Leaving home

The windows come back with the window open animation (`windowsIn`, the owner's decision). Home ends on:
- the `home` dispatcher again (`toggle` or `hide`), or the Home outcome again (with no shell overlay open);
- activating a window of that workspace when the window would get the focus: from the dock, through foreign-toplevel
  (including `unset_minimized`), through xdg-activation with a token that grants focus, or a binding that focuses a
  window. An activation that only marks a window urgent does not end home. The activated window gets the focus.
- a new window on that workspace that takes the focus. A window that does not take it maps already hidden, with no
  animation: one with `no_initial_focus`, a `silent` rule, or a kiosk program's dialog.
- switching that output to another workspace: the new workspace shows as usual, and home ends.

A window that a rule maps onto another workspace, or that is moved onto the home workspace, does not end home; on the
home workspace it is hidden at once.

### 2.4 The overview from home

- The overview can open from home. While it shows them, its covers show the hidden windows live: those windows are not
  suspended and get frame callbacks (docs/OVERVIEW.md section 1 item 1).
- The hidden windows come into their covers with the overview's opening (its atomic opening), not from their places
  on screen, where they are hidden.
- Like any overview, it does not draw the desktop's icons while it shows (docs/OVERVIEW.md section 13.1 item 1); they
  return when it closes.
- Closed without a launch (Escape, a click on the background), it returns to home: the covers leave as the overview
  closes, and the windows are hidden and suspended again.
- Closed with a launch, it ends home with `Event::Home { Left }`, and the hand-back gives the keyboard to the launched
  window.
- The overview opens on one output at a time, so an overview on one output while another is home is allowed.

### 2.5 Locked session

The `home` dispatcher and the swipe do nothing while the session is locked, as the navigation does. Home keeps its state
under the lock.

## 3. Drawing and protocols (proposed defaults)

- **Drawing.** While home is on, the renderer draws the output's desktop (the shell's Desktop-layer elements, or the
  `background` and `bottom` layer surfaces) and everything above the windows: panels, the shell's Raised and Overlay
  elements, and the `top` and `overlay` layers. It does not draw the workspace's windows. During the close and open
  animations the windows draw as the compositor draws its window animations (their animated position, size and opacity); no
  projective transform is needed.
- **Capture.** Screencopy, image-capture-source and image-copy-capture were implemented by the fleet Picture and tools.
  Screencopy of the output shows the desktop. A hidden window's capture gives its last buffer, which may be stale or
  empty for a suspended client.
- **Toplevel lists.**
  - wlr-foreign-toplevel today sends only the activated, fullscreen and maximized states; the minimized requests reach
    only the IPC event and `WindowInfo::minimized`.
  - Proposed: `send_state` gains the minimized state for windows hidden by home or in the background
    (docs/BACKGROUND.md), with a `done` on every change, and the same state again without it when they come back.
    Third-party task bars then list them as minimized.
  - `WindowInfo::minimized` stays the record of the shell's minimize requests; home does not set it.

## 4. Contract addition (hyperwm-embed 1.4, additions only; in place since 2026-12-28)

- **New module `home`:**
  - `#[non_exhaustive] enum HomeState { Entering, Entered, Leaving, Left }`: `Entering` when the windows start going
    under, `Entered` when they are hidden and suspended, `Leaving` when they start coming back, `Left` when they are
    back in place.
  - `Event::Home { output, state }`.
  - Events for an output that is gone are dropped, as the overview's are.
- **`OutputInfo::home: bool`** (an addition to a `#[non_exhaustive]` struct) tells a shell that starts or restarts which
  outputs are home; the restarted shell's snapshot carries it.
- **`NavigationOutcome::Home`** keeps its type. Its meaning in embedded mode is revised in 1.4's revision notes:
  HyperWM sends the windows under the desktop, or brings them back when they are under, and the shell no longer raises
  its home screen. `Event::Navigation { outcome: Home }` is still sent as today, and `Event::Home` follows it when the
  state changes. No shell implements embedded mode yet, so nothing depends on the old meaning.
- **The dispatcher `home`** (`toggle`, `show`, `hide` [output]) is a HyperWM dispatcher like `overview`. The shell
  reaches it through the existing `Host::dispatch("home", ...)`.
- **`CONTRACT_VERSION`** becomes 1.4.
- **IPC, for tools other than the shell (docks, panels, scripts):**
  - **Event.** socket2 carries `home>>MONITOR,STATE` on every home state transition of an output, at the same moments as
    `Event::Home`, so a tool sees the same sequence as the embedded shell. `MONITOR` is the output's name and `STATE`
    is one of `entering`, `entered`, `leaving` and `left` (the four `HomeState` values). A transition has two events:
    `entering` then `entered` (at once on a workspace without windows or with animations off), and `leaving` then
    `left`. A request that changes nothing posts nothing. Events for an output that is gone are dropped, as for the
    embedded events.
  - **Field.** The reply of `j/monitors` has `"home": true|false` per monitor, and the plain-text reply has a
    `home: yes|no` line. It is true from the start of `entering` to the start of `leaving`, as `OutputInfo::home`
    is, so a tool that starts later reads the current state there and follows the event from then on.
  - **Button.** A home button outside the shell (a dock's, a panel's, a launcher script) uses the existing dispatcher:
    `hyperctl dispatch home toggle` (also `show` and `hide`, each with an optional output name). Nothing else is
    needed for it.

## 5. The shell's side (HyperTK, proposed defaults)

- In embedded mode the shell drops raising its home screen over the windows, together with the raise animation. Its
  desktop stays on the Desktop layer.
- It closes its overlays on `Event::Navigation { Home }`, as today, and hides the on-screen keyboard.
- On `Event::Home { Entering }` it takes the keyboard for its desktop with `Host::set_keyboard_focus`. On `Leaving` it
  lets the keyboard go, but only when no other output is home. HyperWM then gives the keyboard only to a window it would
  focus, as after the overview (docs/OVERVIEW.md section 7, input).
- On a start or restart it reads `OutputInfo::home`.
- Its home button and its "show desktop" call `Host::dispatch("home", "toggle")`.
- The video wallpaper no longer needs its raised-desktop case for the HDR passthrough.
- There is no client variant of the shell any more: it runs only embedded in HyperWM and uses HyperWM's home. Tools
  outside the shell learn the home state from the `home>>` event and from `j/monitors` (section 4).

## 6. Open points (the owner decides)

- **A new window while home** that takes the focus. It brings every window back (proposed), or it shows alone while the
  others stay under, as a phone does. Showing alone needs the layouts to leave the hidden windows out.
- **Pinned windows.** They go under (proposed) or stay.
- **Special workspace.** It closes and does not reopen (proposed), or its windows go under with the others. Opening one
  while home ends home (proposed).
- **Minimized state** for docks and task bars (proposed: yes).
- **Scope.** Per output (proposed) or every output at once.
- **Workspace switch.** It ends home (proposed).

## 7. Plan (proposed)

- **Contract 1.4 by hand, before HyperTK's fleet 4**, as contract 1.3 was (done 2026-12-28):
  - module `home` with `HomeState`, `Event::Home` and `OutputInfo::home`;
  - the revision note on `NavigationOutcome::Home` and `CONTRACT_VERSION` 1.4;
  - the revision list in `crates/embed/src/lib.rs`, and the module docs of `overview.rs` and `events.rs`;
  - the tests in `crates/embed/tests/contract.rs`: the version asserts move up, the "newer" version becomes 1.5, and
    a `contract_1_4_additions` test;
  - the compositor's side then emits nothing yet.
- **HyperWM's part, one unit of the fleet Picture and tools.** It needs the renderer to leave the windows out and to
  animate them. It covers:
  - a per-window hidden state of its own with its reasons (home, and background from docs/BACKGROUND.md), not
    `Window::set_hidden`, which groups and zero-size windows use. The suspended states (`update_suspended_states`), hit
    testing, focus, frame callbacks (`send_frame_events_to_workspace`) and the overview's model read it.
  - the flag set when the Home outcome is decided or the dispatcher runs, not when the animation ends, so the windows
    are never drawn in place between the animation and the hidden state;
  - the close and open animations on the live windows through the compositor's window animations, with the
    `windowsOut` and `windowsIn` configuration, as the close gesture sets them;
  - in hyperwm-overview, the hand-over at the Home outcome: the machine's `go_home`, which shrinks the running desk with
    a `home_fade` copied from the shell's raise, gives way to the close animation from where the windows are. The
    navigation's Home action does nothing today (`crates/overview/src/navigation/mod.rs`).
  - in the glue: the `home` dispatcher (a new `Dispatch` variant and its parser), the effects of section 2.2, the
    minimized state in wlr-foreign-toplevel, `Event::Home`, `OutputInfo::home`, and the leaving rules of section 2.3;
  - tests on the headless backend.
- **The shell's part:** HyperTK's fleet 4.
- **Licence.** HyperWM's own code: BSD-3-Clause in the glue, Apache-2.0 in hyperwm-overview, as its other own files.
