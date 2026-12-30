# Background apps and saved state

An app that is no longer in the overview keeps running in the background until the user stops it in the settings or the
computer is turned off. Every app follows macOS's model: it keeps running, throttled, with its memory compressed, and no
app is frozen by default. As macOS ends only apps that agree to it, the system stops on its own only apps built with
HyperTK, whose state is saved, so that they come back where they were; any other app is closed only with the user's yes.
Apps on a list in the settings are never stopped. All of it needs zram; without zram, closing an app closes it as usual.

## 0. Decision and status

- Owner's decisions, 2026-12-28 (section 1).
- It spans three projects:
  - HyperWM: the overview, the hidden windows: built by the fleet Picture and tools (unit hidden-windows,
    `crates/compositor/src/home/`), 2026-12-28;
  - HyperDE: the session manager in this workspace with its zram service: built by the same fleet (units
    hyperde-session, hyperde-apps and hyperde-zram; `crates/hyperde` with the binary `hyperde`, and since fleet 4 the
    root helper in its own crate `crates/hyperde-zram`, binary `hyperde-zram`);
  - HyperTK: the settings, the dock, the memory dialog and the toolkit's state API: not built, HyperTK's own fleets.
- Section 1 holds the owner's decisions and section 2 how Android and macOS do it. The owner started the fleet Picture
  and tools with sections 3 to 6 and 8 as the defaults; where section 3 restates a decision, it says so inline.
  Section 7 lists the open points.
- As built (fleet Picture and tools, with the session-security review's fixes; the code follows section 1 where this
  document contradicts itself):
  - **The switch** is the socket1 request `background on|off` (`background` alone reads it) and `backgroundfreeze
    <pid> 1|0`, never dconf: section 4 left "an embed host method, or an IPC dispatcher" open, and HyperDE is a
    separate process. Only the compositor's own process or one of its ancestors (HyperDE, which starts it) may switch
    or freeze; anyone may read. HyperDE sets it at session start, when zram goes up or down, and again when a new
    compositor instance starts; while zram is missing it shows a notification ("Background apps are off").
  - **Standalone HyperWM** (section 4: "has no HyperDE, leaves it off") runs under HyperDE's standalone mode, which
    runs no apps or zram side, so the switch stays off there too; a standalone compositor started without HyperDE
    has it off as well.
  - **HyperWM → HyperDE:** the socket2 events `backgroundwindow>>ADDRESS,ENTERED,PID,FREEZABLE,APPID` and
    `backgroundthaw>>PID`; HyperDE reads window pids from `j/clients` after `openwindow`. HyperWM's `exec` and `execr`
    go through `org.hyperde.Apps.LaunchCommand` while HyperDE owns its bus name (no D-Bus activation), and spawn
    directly otherwise. wlr-foreign-toplevel reports background windows as minimized; `WindowInfo::background` is
    contract 1.5's.
  - **HyperWM:** a window in the background leaves its group and its layout space, its fullscreen mode is dropped and
    restored when it comes back; a kiosk program's windows (every window of a process with a kiosk window) never go
    to the background; a frozen client's buffer limit is 8 MiB, one `backgroundthaw` is posted once its queue passes 4
    MiB, configures are held back until it is thawed, and a client bound to a broadcast global is not freezable.
  - **Launching and cgroups:** `Launch` with Exec field codes, desktop actions, `Terminal=true` through
    `xdg-terminal-exec` and `DBusActivatable=true` through `org.freedesktop.Application`; a leaf cgroup per launch and
    per adopted process tree (adopted when its first window maps). The proposed D-Bus activation helper (section 4) is
    not built: dbus-daemon starts activated apps itself, so they are adopted at their first window. An AppState
    registration links only to the app whose main process or window process made it. The delegated root comes from
    `org.hyperde.Memory1.DelegateCgroup` (section 7) or a configured `cgroup-root`; without either the apps run
    without cgroups.
  - **Values chosen for the open points** (the `apps` table of `hyperde.lua`, which was the `[apps]` section of the old TOML file; the settings
    `background.never_stop`, `background.freeze` off and `background.freeze_delay` 10 s, which were the dconf keys
    `org.hyperde.session` `never-stop`, `freeze-background-apps` and `freeze-delay`): log out runs the power-off
    sequence; never-stop apps are not napped; the napping cap `cpu.max` 5% of one CPU with `cpu.weight` and `io.weight`
    20; the stop grace 5 s; the background `oom_score_adj` 500; the PSI window 2 s, paging out from 50 ms of "some"
    stall per window (the most conservative choice: at a PSI level, not on entering the background), layer 3 from 150
    ms of "some" stall, layer 4 (the memory dialog) from 150 ms of "full" stall, the dialog's cooldown after Not now 10
    minutes; HyperTK apps opt out with the desktop key `X-HyperDE-AutomaticTermination=false` and ask for a new window
    on a new start with `X-HyperDE-StartAgain=new`; states across reboots only for apps that ask; layer 3 does not
    stop apps spared from the cap; windows stay in the background when zram goes away. zram's defaults: half of the
    RAM, zstd, swappiness 180, page-cluster 0, no writeback device.
  - **Power off and log out:** close requests through HyperWM and a grace period (HyperTK apps with no unsaved changes
    and no other programs in their cgroup are killed at once), then SIGTERM and `cgroup.kill`, then the services in
    reverse order and the compositor last. Signals to apps without cgroups go through pidfds bound to their main
    process, never by a number that may have been reused.
  - **Saved states** live in `$XDG_RUNTIME_DIR/hyperde/app-state/` (and `$XDG_STATE_HOME/hyperde/app-state/`), with
    directories 0700 and files 0600.
  - Open design points the review left for the owner: `ProtectProcesses` accepts the caller itself without polkit,
    `DelegateCgroup` asks no polkit action (as section 7 proposes), and any session-bus client that learns an instance
    token from `GetRunningApps` can register it after the app exited and read that app's saved state.

## 1. Owner's decisions

1. An app that is no longer in the overview keeps running in the background until the user stops it in the settings or
   the computer is turned off, as on Android.
2. Apps keep their state as on Android: when the system has to stop a background app, the app comes back where it was.
3. The settings have a list of apps that are never stopped.
4. The overview's close button sends the window to the background instead of closing it. Extended on 2026-12-29:
   every close the user asks the compositor for does the same (the close key, the dock, a console's `closewindow`,
   gestures, taskbars); only a kill closes for good.
5. All of this applies only to apps that are not visible in the overview.
6. Every app follows macOS's model: it keeps running in the background, napped and with its memory paged out, and no app
   is frozen by default. As macOS's automatic termination ends only apps that opt in, the system stops on its own only
   apps built with HyperTK, whose state is saved (decision 2); HyperDE never stops any other app on its own. This
   replaced, the same day, a first version in which HyperTK apps followed Android's model and were frozen.
7. Memory pressure is handled in layers, so that the kernel's OOM killer practically never acts: zram and paging out,
   protection of the apps in front, early stopping of HyperTK apps, a dialog that lets the user choose what to close,
   and the OOM score as the last line (section 3.6).
8. zram is a hard dependency of HyperDE, and its settings are part of our settings app (section 3.9).
9. Without zram there is no background state: the overview's close button closes the window as usual, and apps quit as
   they normally do.
10. Before an app that is not built with HyperTK is closed automatically, a dialog asks the user whether to close it.

Decisions 2 and 6 fit together as follows: only HyperTK apps are ever stopped by the system's own policy, and they come
back where they were. HyperDE never stops any other app on its own; the user does, by force stop or by confirming the
memory dialog (decision 10). The kernel's OOM killer, the last line of decision 7, is not a policy of the system and
practically never acts. If it does, an app that is not built with HyperTK loses its state, because nothing saved it.

## 2. How Android and macOS do it

### 2.1 Android (AOSP, checked in frameworks/base and Launcher3)

- **Leaving an app does not stop it.** Home leaves the task in the background.
  - Back on a task's root activity moves the task to the back only in one case: the activity is the task's base
    activity, the last one in it, launched from home with a main intent (or the device sets
    `config_alwaysMoveTaskToBackOnBackPressed`). The code is `ActivityClientController.onBackPressed` and
    `shouldMoveTaskToBack`.
  - Otherwise Back finishes the activity, and its process stays cached.
- **Dismissing a task in recents** removes the task (Launcher3's `RecentsView.removeGroupTaskInternal` calls
  `ActivityManagerWrapper.removeTask`; Clear all uses `removeAllRecentTasks`).
  - `ActivityTaskSupervisor.cleanUpRemovedTask` and `killTaskProcessesIfPossible` kill the app's processes. They spare
    the home process, a process with a foreground service, and one with an activity not yet stopped or in another task
    that is also in recents.
  - Started services are stopped only when they set `stopWithTask`; the others get `onTaskRemoved` and go on
    (`ActiveServices.cleanUpServicesLocked`).
  - A `START_STICKY` service whose process dies is started again (`scheduleServiceRestartLocked`).
  - Jobs, alarms and push messages can start the process again at any time. This is why an app seems to run all the
    time.
- **Force stop** (`ActivityManagerService.forceStopPackage`) kills the app and marks it stopped
  (`setPackageStoppedState`). Its alarms are removed, and it gets no implicit broadcasts until the user starts it again.
- **Cached processes are frozen.**
  - `CachedAppOptimizer` freezes a process 10 s after it becomes cached (`config_defaultFreezerDebounceTimeout`). It uses
    the cgroup v2 freezer, on by default.
  - It can also page the process's memory out (`process_madvise` with `MADV_PAGEOUT`).
- **lmkd kills cached processes first** when memory pressure rises, before the kernel's OOM killer would act. It lives
  outside the checkout (`system/memory/lmkd`); this point is from documentation, not from reading the code.
- **Saved state is saved when an activity stops, not when its process is killed.**
  - `Activity.onSaveInstanceState` runs after `onStop`, and the system keeps the state outside the app's process
    (`ActivityRecord.activityStopped`, `mIcicle`). It gives the state back when it recreates the activity after the
    process died, so the kill itself needs no cooperation.
  - Most of it happens without app code: the default implementation saves the state of every view with an id.
  - `mPersistentState` is kept across a reboot only for the root activity of a task with
    `persistableMode=persistAcrossReboots`.

### 2.2 macOS (Apple's documentation)

macOS leaves much more to the app than Android: the system throttles background apps, and it ends only those that
agree to it.

- **Closing an app's last window** usually leaves the app running; the app decides
  (`applicationShouldTerminateAfterLastWindowClosed`). This comes from the API itself, not from a fetched page: Apple's
  current reference pages need JavaScript.
- **App Nap throttles instead of freezing** (Energy Efficiency Guide for Mac Apps).
  - It applies to an app that is not in front, has not updated a visible part of a window lately, is not audible, and
    holds no activity or power assertion.
  - Such an app gets a smaller share of the processor, less frequent timers and slower device I/O.
  - It leaves App Nap at once when brought to the front, or when it receives an XPC message or an Apple event.
  - Apps keep user-initiated work out of it with `NSProcessInfo` activities.
- **Automatic termination** (Mac App Programming Guide) applies only to apps that opt in (`NSSupportsAutomaticTermination`).
  - The system may quit such an app to reclaim memory, usually some time after all its windows are closed, and also
    while it is hidden.
  - The app must save continuously and preserve its interface, so that coming back does not look like a crash.
- **Sudden termination** applies only to apps that opt in (`NSSupportsSuddenTermination`).
  - The system may kill such an app at once at log out, restart and shutdown.
  - Around work that must not be cut off, the app disables it with a counter (`disableSuddenTermination` and
    `enableSuddenTermination`).
- **User interface preservation (Resume)** saves windows' positions and sizes and views' state (the selected tab, the
  selection), through restorable state and a restoration class.
  - Cocoa writes it at key moments, such as switching apps or logging out.
  - It uses it at launch, and at log in to restore the desktop.
  - It is not meant for the app's real data.
- **Auto Save and Versions.** Document apps save in place automatically, and earlier versions can be browsed and
  restored. Single-window apps save at checkpoints: when they resign active, hide or terminate.
- **Memory.** Inactive memory is compressed and paged out to swap on the boot volume (Activity Monitor's user guide, and
  the archived Memory Usage guide, which says that only iOS terminates apps).
  - The "Your system has run out of application memory" dialog, in which the user picks apps to force quit, appears only
    in sources outside Apple.
- **Sources:**
  - https://developer.apple.com/library/archive/documentation/Performance/Conceptual/power_efficiency_guidelines_osx/AppNap.html
  - https://developer.apple.com/library/archive/documentation/Performance/Conceptual/power_efficiency_guidelines_osx/PrioritizeWorkAtTheAppLevel.html
  - https://developer.apple.com/library/archive/documentation/General/Conceptual/MOSXAppProgrammingGuide/CoreAppDesign/CoreAppDesign.html
  - https://developer.apple.com/library/archive/documentation/Performance/Conceptual/ManagingMemory/Articles/AboutMemory.html
  - https://support.apple.com/guide/activity-monitor/view-memory-usage-actmntr1004/mac

**What HyperDE takes from them:**
- from macOS, for every app: napping instead of freezing, with work in progress kept out of it, and compressed memory;
- from macOS, for apps not built with HyperTK: no stopping by the system, and the user confirming before one is closed
  when memory runs out;
- from macOS, for HyperTK apps: automatic termination (stopped by the system and brought back), killing at once, at
  power off, the apps that report no unsaved changes, and automatic saving of documents;
- from Android, for HyperTK apps: the state saved when an app leaves for the background, kept outside its process; and
  the freezer, only as an optional setting, "Freeze background apps" (section 3.10).

## 3. Behaviour (proposed defaults)

### 3.1 The background state

- **Entering it.** Every close the user asks the compositor for sends the window to the background instead of asking
  it to close (decision 4, which revises docs/OVERVIEW.md section 13.1 item 6, as extended on 2026-12-29):
  - the overview's close button, Clear all, the dismissing of a window from the overview and Delete in the overview;
  - the key bindings `killactive` (the usual close key) and `closewindow` (the dock's close, a console);
  - the touchpad's close gesture, a taskbar's close through foreign-toplevel, a group bar's close button.
  - One function decides for all of them (`home::background::close_by_user`).
  - Exceptions, which get the close request: a dialog (a window with a parent: its app waits for its answer), a kiosk
    program's window, and every window while the state is off. A kill (`killwindow`, `forcekillactive`, a signal)
    stays a kill, and HyperDE's own close request for force stop and the end of the session is the dispatcher
    `requestclose`, which never sends to the background (section 3.3).
  - Only with zram (decision 9, section 3.9). Without it, all of these close the window as before.
  - It is a deliberate difference from Android, where dismissing a task kills its app; decision 1 asks for the app to
    keep running.
  - An app's own close button or quit command (client-side decorations, Ctrl+Q) closes as before: the compositor
    cannot intercept what the app draws and does itself.
  - The shell learns it from `WindowChanged` with `WindowInfo::background` (contract 1.5), sent when a window enters
    and when it leaves the background; the dock shows no running indicator for it.
- **What it means.**
  - A window has one hidden state with two reasons, home and background (docs/HOME.md section 2.2). It is hidden while
    either holds, so the end of home does not bring a background window back.
  - The window leaves the overview and the layouts, so a tiled one leaves no hole. A hidden fullscreen window does not
    make its workspace fullscreen.
  - It gets xdg-shell's `suspended` state, no frame callbacks and no input.
  - The app's process keeps running, napped (section 3.5).
- **Per window.** The overview shows windows; sending one window of a multi-window app to the background hides that
  window only.
- **Only apps not visible in the overview** (decision 5). Every rule of sections 3.4 to 3.6 and 3.10 applies to an app
  only while none of its windows is in the overview. Proposed: an app with a window in the overview, on any workspace
  and also under home, is left alone; a window that comes back to the overview ends the rules at once.
- **Kiosk outputs.** Programs on a kiosk output (docs/KIOSK.md) are never sent to the background, napped or frozen, and
  neither is a process with a kiosk window that also has a window on the desktop.

### 3.2 Coming back

- **Starting the app again** (from the dock, the app drawer or a notification) brings its background windows back
  instead of starting a second copy.
  - The shell matches the app by its id, the desktop entry (proposed default); Xwayland windows match by class.
  - An app can opt out with a desktop-entry key (proposed: `X-HyperDE-StartAgain=new`): starting it again opens a new
    window, as terminals do.
  - Asking for a new window always starts one: the dock's middle click ("New window") and a desktop entry's actions
    (such as "New Window" or "New Private Window") never bring background windows back instead.
- **An activation** of a background window brings it back as well: foreign-toplevel, or xdg-activation with a token that
  grants focus. So does a single-instance app that raises its own window when started again.
- **HyperDE lifts the app's cap first** (section 3.5), and with freezing on thaws a frozen HyperTK app (section 3.10),
  so that it can answer the start or activation request quickly.
- It comes back with the window open animation, as windows return from home (docs/HOME.md section 1).

### 3.3 Stopping an app

- **Force stop.** The settings list the running apps with a force-stop button.
  - HyperDE sends SIGTERM to the app's processes and writes its cgroup's `cgroup.kill` after a grace period (proposed:
    5 s; Linux 5.14), which also reaches children forked meanwhile. With freezing on, it thaws a frozen app first: a
    SIGTERM to a frozen process would stay pending, while `cgroup.kill` works on a frozen cgroup.
- **Power off** (decision 1: apps run until the computer is turned off; the sequence is proposed):
  1. HyperDE thaws any frozen app and sends the usual close requests (`requestclose`, never the background), so apps
     can still ask about saving. Their dialogs
     open on the focused monitor's current workspace without taking the focus automatically, as a kiosk program's
     dialogs do (docs/KIOSK.md section 2).
  2. After a grace period, SIGTERM; then SIGKILL. Apps that hide in their tray on close would otherwise never quit.
  - **HyperTK apps that report no unsaved changes** (section 4) are killed at once instead, as macOS's sudden
    termination does; power off does not wait for them.
- **Log out:** the same sequence (proposed; open point).

### 3.4 HyperTK apps: stopped and brought back, as macOS's automatic termination (decision 6)

- **Napped like every app** (section 3.5); not frozen, unless the user turns freezing on (section 3.10).
- **Their state is saved** when they leave for the background, and again whenever they push a newer one (section 3.7).
- **Stopped by the system** only under memory pressure (section 3.6, layer 3), and they come back where they were. As
  with macOS's automatic termination, they agree to it by being built with HyperTK. An app can opt out (proposed: a
  flag in its desktop entry) and is then treated as any other app.
- **Not stopped** (proposed): an app on the never-stop list (section 3.8); one that section 3.5 spares from the cap;
  one that declares work in progress or reports unsaved changes (section 4), as a macOS app holds off automatic
  termination around work in progress.

### 3.5 Every app: macOS's model (decision 6)

- **It keeps running** in the background and is not frozen (only HyperTK apps can be, with the optional freezing,
  section 3.10). An app not built for freezing could lose its connections, or be disconnected by the compositor when
  its socket fills up, and a running app keeps receiving messages and finishing downloads.
- **Napping**, as macOS's App Nap. While all of an app's windows are in the background, HyperDE lowers its cgroup's
  `cpu.weight` and `io.weight`, and caps its processor time with `cpu.max` (proposed: 5% of one CPU, `5000 100000`), so
  that it does not slow the apps in front; it restores them when a window comes back.
  - Weights only matter when apps compete for the processor; the cap also limits an app when the processor is idle.
  - Weights and the cap inside the delegated subtree need no capability. `io.weight` takes effect only with the BFQ
    scheduler or `blk-iocost`; `cpu.idle` is a stronger option for the processor.
  - Napping does not stop an app's timers from waking the processor; only freezing does (section 3.10).
- **Spared from the cap** (proposed), as App Nap spares an app that is audible or holds an activity or power assertion.
  Such an app keeps only the lower weights:
  - an app that plays media (MPRIS `PlaybackStatus` `Playing`);
  - one with a PipeWire node of its own (`application.process.id`), or with an active camera or screen-sharing portal
    session;
  - one that holds an idle or suspend inhibitor (HyperDE answers those interfaces);
  - one allowed to run in the background by the Background portal;
  - a HyperTK app that declares work in progress (section 4);
  - one with child processes that are not its own helpers (a terminal with a running build, a transfer or an ssh
    session).
- **Paging out**, as macOS's compressed memory: under memory pressure, HyperDE reclaims the app's memory into zram
  through `memory.reclaim` on its cgroup (Linux 5.19 and later, no capability needed; AOSP uses it for its system
  cgroup), picking the least recently used apps first. Nothing is lost, and coming back takes only the page-in.
  - `memory.reclaim` accepts `swappiness=` (Linux 6.8 and later) to prefer anonymous memory, and answers EAGAIN when it
    reclaims less than asked.
  - A napped app keeps touching some of its memory, so less of it can be paged out than of a frozen one.
- **Stopping.** HyperTK apps as section 3.4 says. Any other app is never stopped by HyperDE on its own: only the user
  stops it, by force stop or by confirming the dialog that asks before it is closed automatically (decision 10; section
  3.6, layer 4).

### 3.6 Memory pressure, in layers (decision 7)

1. **zram and paging out.** Background apps' memory goes to zram first (sections 3.5 and 3.9). Usually this alone is
   enough.
2. **Protection of the apps in front.**
   - The apps visible in the overview, the compositor, the shell and HyperDE get `memory.low` protection, with finite
     values.
   - `memory.low` on a leaf counts only up to what every ancestor's `memory.low` allows, so the privileged setup sets it
     on the delegated root and above it (or the hierarchy is mounted with `memory_recursiveprot`).
   - Background apps' cgroups get a `memory.high` limit, but only while the zram device has free space, never below the
     app's anonymous memory, and not for the apps that section 3.5 spares from the cap. Otherwise HyperDE relies on
     `memory.reclaim`: `memory.high` throttles and stalls an app, which would make PSI trigger layers 3 and 4 falsely.
   - The kernel then takes memory from the background first and leaves the protected ones alone as long as it has
     anything else to take.
3. **Early stopping of HyperTK apps.** When memory pressure (PSI) crosses a first threshold, HyperDE stops HyperTK
   background apps, the least recently used first, except those that section 3.4 keeps out. It kills each with
   `cgroup.kill`, as lmkd kills a cached process: the app's state is already with HyperDE (section 3.7), so it loses
   nothing.
4. **The user confirms** (decision 10), as in macOS. If pressure crosses a second threshold even so, the shell shows a
   dialog before any app that is not built with HyperTK (or opted out, section 3.4) is closed:
   - it names the app HyperDE would close, the least recently used background app not on the never-stop list, with its
     memory use, and asks whether to close it (proposed buttons: Close, Not now, Choose another, which lists the apps
     with their memory use, the background ones first);
   - on Close, HyperDE sends the app's windows the usual close requests, so the app can still ask about saving (its
     dialogs open on the focused monitor's current workspace without taking the focus, section 3.3), then SIGTERM, and
     `cgroup.kill` after a grace period;
   - on Not now, nothing is closed, and the dialog does not come back for a while unless pressure keeps rising
     (proposed);
   - HyperDE never closes such an app without the user's yes.
5. **The OOM score as the last line.**
   - HyperDE raises the background apps' `oom_score_adj` (allowed without privileges), so that if the kernel's OOM
     killer must act, it picks a background app, and restores the old value when a window comes back.
   - App cgroups get `memory.oom.group` 1, so that the OOM killer takes the whole app, not one helper process.
   - The compositor, the shell and HyperDE get a moderately negative `oom_score_adj` (not -1000, which would forbid OOM
     kills of them), written by the privileged helper into `/proc/<pid>/oom_score_adj` when the session starts, since
     lowering it needs privileges. Children inherit it, so `Launch` and HyperWM's `exec` reset a child's value to 0.
   - An app in front dies only if it eats the memory itself (a leak). Then it is the culprit, and the kernel rightly
     picks the largest user; otherwise the system would grind to a halt swapping.

### 3.7 Saved state

- **When.** As on Android, a HyperTK app's state is saved when it leaves for the background, and again whenever the app
  pushes a newer state. HyperDE keeps the latest, so stopping the app needs no cooperation, and even a kernel OOM kill
  loses nothing beyond the last push.
- **HyperTK apps (saved state as on Android).** HyperTK gets `save_state` and `restore_state` (section 4).
  - Widgets with an id save their state themselves (text, scroll position, selected tab), as Android's default
    implementation does.
  - HyperDE keeps the states outside the apps' processes.
  - **Automatic saving.** HyperTK's document support saves documents continuously, as macOS's Auto Save does, so a
    stopped app loses no work even where its state is not enough.
- **Other apps.** The system never stops them, so they need no saved state for it. For reopening after a force stop or
  a power off:
  - Qt 6.12's Wayland platform saves and restores sessions through the Wayland protocol xdg-session-management-v1
    (`QtWaylandClient::QWaylandSession`). This was checked in the Qt 6.12.1 binaries, not in its sources.
  - The protocol is not in the vendored set, so HyperWM would add and serve it; optional.
  - GTK 4 apps implement no session management. Browsers and editors restore their own sessions.
- **The limit.** A running GUI process cannot be checkpointed to disk and restored: CRIU does not handle the compositor
  connection or the GPU's state. This is why only HyperTK apps are stopped by the system.

### 3.8 The never-stop list (decision 3; the rest proposed)

- The settings list the installed apps (desktop entries), each with a switch "Never stop".
- The list is kept in `hyperde.lua` as `background.never_stop`, a list of app ids (it was the dconf key
  `org.hyperde.session` `never-stop`; docs/CONFIG.md section 11). HyperDE's policy reads it and follows changes live.
- Decided: an app on it is never stopped by the system.
- Proposed: the memory dialog never names it first (Choose another still lists it), freezing never applies to it, and
  its `oom_score_adj` is not raised; whether it is napped is an open point (section 7).
- The user's force stop still works for these apps (decision 1), and at power off they get the same close requests as
  every app.

### 3.9 zram (decisions 8 and 9)

- **A hard dependency.** HyperDE's package requires its zram service, enabled by default.
- **Where it is built.** The service is its own crate, `crates/hyperde-zram` (the binary `hyperde-zram`, run as root),
  built into HyperDE's package; its packaging data (the dinit service, the bus activation file and policy, the polkit
  action and the generic `zram.conf`) is in `crates/hyperde-zram/data/zram/`. The crate links neither mlua nor HyperTK's
  Lua crates, because the root helper reads only `/etc/hyperde/zram.conf` (a plain `key = value` file) and no Lua
  settings file; `cargo xtask no-lua-check` fails when `cargo tree -p hyperde-zram` shows one. The session's side of
  zram (the background switch and the notification, below) is the crate's `session` module, which the session manager
  in `crates/hyperde` uses.
- **At boot.** The service runs as root, since zram needs it. It loads the module, then sets the compression algorithm
  of `/dev/zram0` (and the writeback device, if any), then its size, in this order, since these settings are refused
  once the device is set up. It runs `mkswap` and turns it on with `swapon` at a priority above any swap on disk.
  - The size (`disksize`) is the uncompressed size: 50% of the RAM does not take 50% of the RAM. `mem_limit` caps the
    compressed memory if needed.
  - The configuration lives in `/etc`; the repository holds only a generic default.
  - Proposed defaults: 50% of the RAM, zstd, `vm.swappiness` raised (typically about 180 with zram), and
    `vm.page-cluster` 0, since read-ahead only hurts with zram.
- **In our settings,** a Memory page of HyperTK's settings application:
  - the zram size, in percent of the RAM or in GiB;
  - the compression algorithm, from those the kernel offers (zstd, lz4, lzo-rle);
  - the priority against swap on disk;
  - optionally, writing rarely used pages back to disk (zram writeback), as Android does. It needs a kernel with
    `CONFIG_ZRAM_WRITEBACK` and a spare partition given before the size is set. Idle pages are marked through `idle` and
    written out through `writeback`; marking by age needs `CONFIG_ZRAM_TRACK_ENTRY_ACTIME`. Writeback wears an SSD, so
    `writeback_limit` caps it;
  - live statistics from `/sys/block/zram0/mm_stat`: how much memory is compressed and at what ratio, as macOS's
    Activity Monitor shows compressed memory;
  - beside them, the background settings: the never-stop list and "Freeze background apps" with its delay.
- **Privileges.** The settings change the configuration through a small privileged helper on the system bus, which
  polkit authorises; HyperTK already has polkit dialogs.
- **Resizing**, and changing the algorithm, needs `swapoff`, then `echo 1 > /sys/block/zram0/reset`, then the setup
  again. `swapoff` brings the whole compressed memory back into RAM and can fail for lack of memory; then the new
  settings apply at the next boot, and the settings say so. A planned resize does not turn the background state off;
  HyperDE drops `memory.high` during it.
- **Without zram** (no module, a failed service), decision 9 holds:
  - there is no background state: the overview's close button, Clear all, dismissing and Delete close windows as
    usual, and apps quit as they normally do;
  - HyperDE shows a notification saying why;
  - with no background windows, napping, paging out, stopping and freezing do not apply. What remains is the
    protection of the compositor, the shell and HyperDE (`memory.low`, the negative `oom_score_adj`) and the memory
    dialog, which then lists all apps by memory use.
- **If zram goes away** while windows are in the background (proposed): they stay there until they come back.
  - The switch gates only entering the background state, never leaving it, and the hidden state does not depend on it;
    activation, the dock and force stop keep working.
  - HyperDE hides no more windows. The apps already in the background keep running with no swap behind them (with
    freezing on, frozen ones stay frozen), so layers 3 to 5 are the only defence; the settings list them for force
    stop.

### 3.10 Freezing background apps: an option for HyperTK apps (proposed, off by default)

For laptops and tablets, where napped apps' timers still cost energy: a switch in the Memory page, "Freeze background
apps" (proposed name; earlier drafts called it the battery saver, a name that would clash with the Battery Saver tile
and the power-saver profile), that freezes HyperTK background apps, as Android does with cached apps. Apps not built
with HyperTK are never frozen.

- **Freezing.** 10 s after all windows of a HyperTK app are in the background state (proposed, Android's default),
  HyperDE freezes it with the cgroup v2 freezer (`cgroup.freeze`). A window merely hidden by home or on another
  workspace does not count.
  - **Before freezing,** HyperDE tells the app (`Freezing`, section 4). The toolkit stops its timers and animations,
    hands over its newest state and acknowledges; after `Thawed`, it resumes. Android's `onStop` plays this part.
    Without an acknowledgement within 2 s (proposed), HyperDE leaves the app napped.
- **Thawing.** HyperDE thaws an app:
  - before one of its windows comes back;
  - before a start or activation request reaches it, a tray menu opens or a notification action runs;
  - before a close request, a SIGTERM or a state request (section 3.7).
  - **Who thaws for calls over D-Bus** (proposed): the shell asks HyperDE to thaw the app (`Thaw`, section 4) and waits
    for the answer before it opens the app's tray menu (DBusMenu) or invokes one of its notification actions. HyperDE
    also watches the session bus as a monitor (`BecomeMonitor`, allowed for the bus's own user) for method calls
    addressed to a frozen app's names and thaws the app at once, so that calls from other programs do not wait for the
    25 s timeout. HyperDE freezes the app again after the delay.
- **Frozen apps and HyperWM.**
  - A frozen client cannot read its Wayland socket. The wayland-server crate disconnects a client once more than 1 MiB is
    queued for it (`compositor.rs` sets the default maximum buffer size).
  - So HyperWM sends a frozen client nothing that can be left out (frame callbacks, presentation feedback, configure
    events, pings). HyperDE freezes only apps that HyperWM reports as freezable: those that bind no broadcast globals
    (foreign-toplevel, data-control and the like).
  - Every client still gets registry, output, seat and keymap changes. HyperWM raises a frozen client's limit
    (`Client::set_max_buffer_size` in `crates/wayland-server/src/client.rs`), tracks what is queued for it, and asks
    HyperDE to thaw it briefly to drain its queue once the queue passes half of the limit.
  - HyperWM's ANR manager skips clients whose windows are all in the background state, and a thawed client starts with
    a fresh count of missed pings. Otherwise a frozen app would be reported as not responding after about 7.5 s (pings
    every 1.5 s, `misc:anr_missed_pings` 5).
  - D-Bus calls to a frozen app time out (25 s by default); the thawing rules above avoid them.
- **Not frozen, only napped:** the apps that section 3.5 spares from the cap, and the apps on the never-stop list
  (section 3.8). A frozen cgroup freezes its children too, so freezing a terminal would stop its running build.
- **Gain.** A frozen app does not wake the processor at all, and its memory is cold, so `memory.reclaim` pages more of
  it out.

## 4. Interfaces (proposed)

- **Launching (HyperDE).** A D-Bus method `Launch` starts an app in a leaf cgroup of its own. The shell's dock and app
  drawer use it, and so does HyperWM's `exec`.
  - Proposed arguments: the desktop id, an optional desktop action id, the files or URLs to open, and the activation
    token. HyperDE fills in the Exec field codes (`%f`, `%F`, `%u`, `%U` and the rest) as the Desktop Entry
    specification says, runs an action's own Exec line, runs a `Terminal=true` entry in the configured terminal
    emulator, and activates a `DBusActivatable=true` entry over `org.freedesktop.Application`.
  - Without HyperDE (the shell on its own), the shell starts apps itself, as now.
  - For every other process, HyperDE moves the window's process tree into a leaf cgroup of its own when its first
    window maps: an app started from a terminal, or one started by dbus-daemon through D-Bus activation.
  - A process moved after it started keeps the memory it already used in its old cgroup, and so do children it forked
    before. For such apps napping works, but paging out and memory protection reach only new allocations.
    This is why `Launch` is the main path; a D-Bus activation helper of HyperDE's could send activated apps through it
    too (proposed).
  - The window's process id comes from `WindowInfo::pid` and HyperWM's IPC.
  - Processes in another pid namespace (Flatpak) and Xwayland windows do not map this way. They are not napped until a
    later design covers them.
- **HyperDE → HyperWM: whether the background state is on.** HyperDE sets it at session start and whenever zram goes
  up or down, through a runtime call that is not stored in a settings file (proposed: an embed host method, or an IPC dispatcher).
  HyperWM's options are persistent user configuration, so a stored key would outlive a crash and mislead a standalone
  session. Standalone HyperWM, which has no HyperDE, leaves it off.
- **HyperWM → HyperDE.** HyperWM's IPC (fleet Picture and tools) reports windows entering and leaving the background,
  with their app id and process id, and whether the client is freezable (for freezing, section 3.10). HyperDE
  subscribes to it.
- **HyperWM → the shell.** For the dock's running indicators and the settings' list:
  - `WindowInfo` gains `background: bool`, an addition in contract 1.5. `WindowInfo` is `#[non_exhaustive]`, and the
    contract test's "newer" version then becomes 1.6.
  - wlr-foreign-toplevel reports background windows as minimized (docs/HOME.md section 3), so third-party task bars list
    them as minimized.
- **HyperDE ↔ HyperTK apps:** a D-Bus interface in `hyperde-dbus` (proposed: `org.hyperde.AppState`).
  - `Freezing` before a freeze, which the app acknowledges, and `Thawed` after it; `Thaw`, which the shell calls before
    it opens a frozen app's tray menu or runs one of its notification actions (freezing, section 3.10).
  - HyperDE asks the app for its state when it leaves for the background, and the app may push newer states. HyperDE
    keeps the latest, keyed by app id and instance token. When it starts the app again, it passes the token, and the
    app fetches its state with `Restore`.
  - States live in `$XDG_RUNTIME_DIR/hyperde/app-state/`, cleared when the session ends, and in
    `$XDG_STATE_HOME/hyperde/app-state/` for apps that ask to keep them across reboots (as Android's persistable state;
    proposed).
  - An app reports whether it has unsaved changes, with a counter as macOS's `disableSuddenTermination` and
    `enableSuddenTermination`. At power off, an app at zero is killed at once (section 3.3); layer 3 does not stop an
    app above zero (section 3.6).
  - An app declares work in progress with a second counter, as macOS's `NSProcessInfo` activities. While it is above
    zero, the app is spared from the cap and from freezing, and layer 3 does not stop it (sections 3.5, 3.6 and 3.10).
- **HyperDE ↔ the settings and the shell:** the running apps, force stop, the never-stop list, and the memory dialog's
  list (section 3.6, layer 4), over the same D-Bus service.
- **The Memory page ↔ the system:** the privileged helper on the system bus (proposed: `org.hyperde.Memory1`, polkit
  action `org.hyperde.memory.configure`).

## 5. Where it lives (proposed)

- **HyperWM:**
  - the overview's background action, on only while HyperDE says so, and the hidden state with its two reasons;
  - background windows leaving the layouts and not making a workspace fullscreen;
  - bringing a background window back on activation;
  - for freezing: holding back optional events for frozen clients, and the ANR manager's exception;
  - the IPC events with the freezable flag, `WindowInfo::background` and the minimized state;
  - `exec` through HyperDE's `Launch`.
- **HyperDE:**
  - `Launch` and the leaf cgroups, moving processes into them;
  - napping (`cpu.weight`, `cpu.max`, `io.weight`), `memory.reclaim`, `memory.low` and `memory.high`, the PSI monitor,
    the stop policy and `oom_score_adj`;
  - the freezer for HyperTK apps, the bus monitor that thaws them, and `Thaw`;
  - the state store, the D-Bus interfaces and the power-off sequence;
  - the zram service and the privileged helper, in its package.
- **HyperTK:**
  - the settings: running apps, force stop, the never-stop switches, and the Memory page;
  - the memory dialog in the shell, and its `Thaw` call before a frozen app's tray menu or notification action;
  - the dock and the app drawer starting apps through `Launch` and bringing background windows back;
  - the toolkit's state API with its two counters (unsaved changes, work in progress), the widgets' automatic state and
    automatic saving, and the handling of `Freezing` and `Thawed`.

## 6. Order (proposed)

1. The zram service, the background state, napping, paging out and memory protection: they cover every app and need no
   app changes.
2. HyperTK apps: saved state, and stopping and bringing back by the system.
3. The memory dialog.
4. Freezing background HyperTK apps, the option.
5. xdg-session-management for reopening Qt apps, optional.

## 7. Open points (the owner decides)

- **Log out.** The same sequence as power off (proposed), or background apps survive a log-out.
- **Napping for the never-stop list:** whether apps on it are napped (proposed: not napped).
- **Freezing background apps:** off by default (proposed); the delay 10 s (Android's default); the setting's name
  (proposed: "Freeze background apps").
- **Napping:** the processor cap (`cpu.max`; proposed: 5% of one CPU) and the list of apps it spares (section 3.5).
- **HyperTK apps' opt-out** of being stopped by the system: a desktop-entry flag (proposed).
- **Memory thresholds.** The PSI levels of layers 3 and 4, and the memory dialog's wording.
- **When paging out starts:** on entering the background, after a delay, or only at a PSI level.
- **Layer 3 and the spared apps:** whether layer 3 may stop a HyperTK app that section 3.5 spares from the cap
  (proposed: no).
- **zram defaults:** the size, the algorithm, and whether a writeback device is set up.
- **zram going away** while windows are in the background: they stay there until they come back (proposed).
- **HyperTK states across reboots:** only for apps that ask (proposed).
- **The opt-out key's name** for apps that start a new window when started again.
- **Expected constraints, to confirm before the work starts:**
  - cgroups: on a session without a systemd user manager, an unprivileged session manager can create child cgroups only
    in a subtree delegated to it: its `cgroup.procs`, `cgroup.subtree_control`, `cgroup.freeze` and `cgroup.kill`
    owned by the user, with the memory, cpu and io controllers enabled in the parent's `cgroup.subtree_control` by the
    privileged setup. The freezer is not a controller in cgroup v2; `cgroup.freeze` and `cgroup.kill` are core files.
  - **Built as a helper method** (round 3 of the fleet Picture and tools; not left to packaging): the privileged helper
    `org.hyperde.Memory1` has the method `DelegateCgroup()`, and the session calls it before the apps' setup. For the
    caller's user and login session the helper finds or creates the delegated cgroup (an already delegated cgroup of
    the caller, such as a systemd user manager's, is used as it is), enables `cpu`, `io` and `memory` in the
    `cgroup.subtree_control` of every ancestor, sets `memory.low` to `max` on the ancestors and on the delegated root
    (section 3.6, layer 2; a hierarchy mounted with `memory_recursiveprot` needs nothing more), gives the directory and
    the four files to the caller's user and moves the caller into it, with the caller's own descendants of its user
    that shared its cgroup. Like `ProtectProcesses` it acts only for the caller's own user and processes and asks no
    polkit action. A configured `cgroup-root` is the owner's own delegation
    and the helper is not asked; a missing helper is a warning, and the apps then use the session's own cgroup when it
    is delegated already, or run without cgroups.
  - **Where the delegated cgroup lies.** elogind keeps each login session in a top-level cgroup named by its id (`/3`,
    `/c2`) and tells a process's session by the first component of its cgroup path; polkit asks elogind. A cgroup
    outside the session's (`/hyperde/...`) takes the compositor, the shell in its process, HyperDE and every app out of
    their session: polkit then refuses the shell's authentication agent ("Passed session and the session the caller is
    in differs") and no longer counts the apps as in an active session. So, when the caller sits in its login session's
    own cgroup (named after its audit session id, or given to its user by the login manager's record in
    `/run/systemd/sessions`), the delegated cgroup is `/<session>/hyperde`; the session cgroup's other processes (the
    display manager's session process) move to the leaf `/<session>/login`, which stays root's, because the session
    cgroup can pass the controllers on only while it holds no process itself. Elsewhere it is
    `/hyperde/user-<uid>/session-<id>` below the cgroup mount, and the empty cgroups of that user's ended sessions there
    are removed.
  - **The session start does not wait for the helper.** The session waits at most 500 ms for the answer: a helper that
    runs answers within milliseconds, and the compositor then starts in the layout. A helper that the bus has to start
    first, or one that does not answer, no longer holds up the login (the session's method timeout on the system bus
    is 25 s, which was a black screen of 25 s): the compositor starts at once, and when the answer arrives the apps'
    layout is made in the delegated cgroup and the compositor and the services that already run go to their leaves.
    That works because the helper moves the caller's descendants with it: the user could not move them out of the
    session cgroup (or the root-owned login leaf) afterwards, since a move needs write access to the common ancestor's
    `cgroup.procs`. The helper delegates for one caller at a time; a call that finds another one under way waits at
    most 3 s and then fails (the helper logs which process holds it) instead of waiting behind it for good.
  - Once controllers are enabled below it, the delegated root holds no processes: HyperDE and the shell live in sibling
    leaves.
  - Moving a process needs write access to the common ancestor, and its already charged memory does not move with it.
  - `memory.low` protects a cgroup only relative to its siblings within what its parent is given.
  - `memory.reclaim` needs Linux 5.19. `process_madvise` on another process needs `CAP_SYS_NICE` since Linux 5.12, so
    `memory.reclaim` is the way.
  - PSI triggers need no capability when the window is a multiple of 2 s (`/proc/pressure/memory` or a cgroup's own
    `memory.pressure`); `CAP_SYS_RESOURCE` allows windows down to 500 ms.
  - A negative `oom_score_adj` needs `CAP_SYS_RESOURCE`; raising it does not.

## 8. Plan (proposed)

- **HyperWM's part:** a unit of the fleet Picture and tools, beside home (docs/HOME.md), with which it shares the hidden
  state.
- **HyperDE's part:** units of the fleet Picture and tools; the same fleet also writes HyperDE, the session manager in
  Rust, including the zram service and its privileged helper.
- **HyperTK's part:** its own fleets: the settings pages, the memory dialog and the toolkit's state API.
- **Licence:** HyperWM's and HyperDE's own code, BSD-3-Clause. Android's and macOS's behaviour is the model; no code is
  taken from AOSP, ksmserver, libSM or libICE.
