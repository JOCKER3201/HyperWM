// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `executor()` is the thread-local global slot filled on the first call.
// Commands run through `std::process::Command` with `/bin/sh -c` and a `pre_exec` hook that restores the file limit and clears the signal mask in the child; the environment is set on the command instead of in the child, and stdout/stderr go to /dev/null. The child is not waited for (the compositor reaps children).
// The overloads are `spawn`/`spawn_request` and `spawn_with_rules`/`spawn_with_rules_rule`.
// There are no systemd-only paths; the D-Bus environment update is the plain command.

use std::cell::Cell;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};

use hyperwm_config::shared::types::Integer;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Global, Mut, Object, Sp, Wp, make_unique_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::string::trim;
use hyperwm_utils::upcast;

use crate::compositor::G_COMPOSITOR;
use crate::config::config_value::ConfigValue;
use crate::desktop::desktop_types::WorkspaceSp;
use crate::desktop::rule::engine::rule_engine;
use crate::desktop::rule::rule::{IRule, RULE_PROP_EXEC_PID, RULE_PROP_EXEC_TOKEN};
use crate::desktop::rule::window_rule::window_rule::{EXEC_RULE_ENV_NAME, WindowRule};
use crate::desktop::state::focus_state::focus_state;
use crate::desktop::view::window::window::InitialWorkspaceToken;
use crate::event::event_bus::bus;
use crate::log;
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::managers::token_manager::G_TOKEN_MANAGER;

/// A request to run a command, with its exec rule and token.
#[derive(Clone, Default)]
pub struct ExecRequest {
    pub exec: String,
    pub with_rules: bool,

    /// if this rule is passed, don't put any match: on it, executor will do it
    /// for you
    /// also dont set `with_rules`
    pub rule: Sp<WindowRule>,
}

/// The listeners the executor keeps.
#[derive(Default)]
struct ExecutorListeners {
    init: ListenerHandle,
    shutdown: ListenerHandle,
}

/// Runs commands for the compositor: startup commands, shutdown commands and dispatcher `exec`s.
pub struct Executor {
    exec_once: Mut<Vec<ExecRequest>>,
    exec_shutdown: Mut<Vec<ExecRequest>>,
    listeners: Mut<ExecutorListeners>,
    first_exec_dispatched: Mut<bool>,
    is_launching_exec_once: Mut<bool>,
}

impl Object for Executor {}
hyperwm_utils::impl_castable!(Executor);

/// A token for an exec rule, valid for one second.
fn register_exec_token() -> String {
    // The token's payload is an empty `Rc<()>`.
    G_TOKEN_MANAGER
        .pin()
        .register_new_token(std::rc::Rc::new(()), std::time::Duration::from_secs(1))
}

impl Executor {
    pub fn new(this: &Wp<Executor>) -> Self {
        let s = Self {
            exec_once: Mut::new(Vec::new()),
            exec_shutdown: Mut::new(Vec::new()),
            listeners: Mut::new(ExecutorListeners::default()),
            first_exec_dispatched: Mut::new(false),
            is_launching_exec_once: Mut::new(false),
        };

        let this = this.clone();
        s.listeners.borrow_mut().init = bus().events.start.listen(move |_| {
            let Some(p) = this.try_pin() else {
                return;
            };
            p.on_start(this.clone());
        });
        s
    }

    fn on_start(&self, this: Wp<Executor>) {
        if self.first_exec_dispatched.get() {
            return;
        }

        self.is_launching_exec_once.set(true);

        // update dbus env
        if G_COMPOSITOR.valid() {
            let backend = G_COMPOSITOR.pin().backend.get();
            // Not in a HyperDE session, whose HyperDE sets the bus's
            // activation environment (`compositor::session_manages_activation_environment`).
            if backend.valid()
                && backend.has_session()
                && !crate::compositor::session_manages_activation_environment()
            {
                self.spawn_raw(
                    "dbus-update-activation-environment --systemd WAYLAND_DISPLAY XDG_CURRENT_DESKTOP HYPERWM_INSTANCE_SIGNATURE QT_QPA_PLATFORMTHEME PATH XDG_DATA_DIRS",
                );
            }
        }

        self.first_exec_dispatched.set(true);

        for c in self.exec_once.get() {
            self.spawn_request(&c);
        }

        self.exec_once.clear(); // free some kb of memory :P

        self.is_launching_exec_once.set(false);

        // set input, fixes some certain issues
        // The input manager exists once the compositor started; without it (tests of the executor) there are no devices to configure.
        if G_INPUT_MANAGER.valid() {
            let im = G_INPUT_MANAGER.pin();
            im.set_keyboard_layout();
            im.set_pointer_configs();
            im.set_touch_device_configs(hyperwm_utils::memory::Sp::null());
            im.set_tablet_configs();
        }

        // check for user's possible errors with their setup and notify them if needed
        // this is additionally guarded because exiting safe mode will re-run this.
        if G_COMPOSITOR.valid() {
            G_COMPOSITOR.pin().perform_user_checks();
        }

        let listener = bus().events.exit.listen(move |_| {
            let Some(this) = this.try_pin() else {
                return;
            };
            for c in this.exec_shutdown.get() {
                this.spawn_request(&c);
            }
            this.exec_shutdown.clear();
        });
        self.listeners.borrow_mut().shutdown = listener;
    }

    fn apply_rule_to_proc(&self, rule: Sp<WindowRule>, pid: i64, token: &str) {
        rule.mark_as_exec_rule(token, pid as u64, false /* TODO: could be nice. */);
        rule.register_match(RULE_PROP_EXEC_TOKEN, token);
        rule.register_match(RULE_PROP_EXEC_PID, &pid.to_string());
        rule_engine().register_rule(upcast!(rule, dyn IRule));
        log!(Debug, "Applied rule arguments for exec, pid {}.", pid);
    }

    pub fn add_exec_once(&self, cmd: ExecRequest) {
        self.exec_once.push(cmd);
    }

    pub fn add_exec_shutdown(&self, cmd: ExecRequest) {
        self.exec_shutdown.push(cmd);
    }

    /// Forgets the queued shutdown commands (the configuration manager refills them
    /// on every reload, as the shutdown commands are
    /// queued again on every reload).
    pub fn clear_exec_shutdown(&self) {
        self.exec_shutdown.clear();
    }

    /// The queued startup commands (for tests and the configuration manager).
    pub fn exec_once_queue(&self) -> Vec<String> {
        self.exec_once
            .with(|v| v.iter().map(|r| r.exec.clone()).collect())
    }

    /// The queued shutdown commands (for tests and the configuration manager).
    pub fn exec_shutdown_queue(&self) -> Vec<String> {
        self.exec_shutdown
            .with(|v| v.iter().map(|r| r.exec.clone()).collect())
    }

    /// Whether the startup commands ran already.
    pub fn first_exec_dispatched(&self) -> bool {
        self.first_exec_dispatched.get()
    }

    /// Spawns.
    pub fn spawn(&self, args: &str) -> Option<u64> {
        self.spawn_with_rules(args.to_string(), None)
    }

    /// Spawns the request.
    pub fn spawn_request(&self, args: &ExecRequest) -> Option<u64> {
        if args.rule.valid() {
            return self.spawn_with_rules_rule(args.exec.clone(), None, args.rule.clone());
        }

        if args.with_rules {
            self.spawn(&args.exec)
        } else {
            self.spawn_raw(&args.exec)
        }
    }

    pub fn spawn_raw(&self, args: &str) -> Option<u64> {
        self.spawn_raw_proc(args, None, "")
    }

    /// Spawns the with rules.
    pub fn spawn_with_rules(
        &self,
        args: String,
        p_initial_workspace: Option<WorkspaceSp>,
    ) -> Option<u64> {
        self.spawn_with_rules_rule(args, p_initial_workspace, Sp::null())
    }

    fn spawn_with_rules_rule(
        &self,
        args: String,
        p_initial_workspace: Option<WorkspaceSp>,
        rule: Sp<WindowRule>,
    ) -> Option<u64> {
        let mut args = trim(&args).to_string();

        let mut rules = String::new();

        if args.starts_with('[') {
            // we have exec rules
            let end = args.find(']')?;

            rules = args[1..end].to_string();
            args = args[end + 1..].to_string();
        }

        let mut legacy_rule: Sp<WindowRule> = Sp::null();

        if !rules.is_empty() {
            match WindowRule::build_from_exec_string(rules) {
                Ok(r) => legacy_rule = r,
                Err(e) => {
                    log!(Err, "Failed to parse exec rule: {}", e);
                    return None;
                }
            }
        }

        if !legacy_rule.valid() && !rule.valid() {
            return self.spawn_raw_proc(&args, p_initial_workspace, "");
        }

        let token = register_exec_token();
        let proc = self.spawn_raw_proc(&args, p_initial_workspace, &token);

        let proc = proc.filter(|p| *p != 0)?;

        if legacy_rule.valid() {
            self.apply_rule_to_proc(legacy_rule, proc as i64, &token);
        }
        if rule.valid() {
            self.apply_rule_to_proc(rule, proc as i64, &token);
        }

        Some(proc)
    }

    fn get_launch_env(&self, p_initial_workspace: Option<WorkspaceSp>) -> Vec<(String, String)> {
        let pinitialwstracking = ConfigValue::<Integer>::new("misc:initial_workspace_tracking");
        let pinitialwstrackingtimeout =
            ConfigValue::<Integer>::new("misc:initial_workspace_token_timeout");

        if pinitialwstracking.get() == 0 || self.is_launching_exec_once.get() {
            return Vec::new();
        }

        let pmonitor = focus_state().monitor();
        if !pmonitor.valid() || !pmonitor.active_workspace.valid() {
            return Vec::new();
        }

        let mut result = Vec::new();

        let p_initial_workspace = match p_initial_workspace.filter(|w| w.valid()) {
            Some(ws) => ws,
            None => {
                if pmonitor.active_special_workspace.valid() {
                    pmonitor.active_special_workspace.get()
                } else {
                    pmonitor.active_workspace.get()
                }
            }
        };

        // The "no timeout" value is 1337 average Gregorian months (2629746 s each).
        let timeout = if pinitialwstracking.get() == 2 {
            std::time::Duration::from_secs(1337 * 2_629_746)
        } else {
            std::time::Duration::from_secs(pinitialwstrackingtimeout.get().max(0) as u64)
        };
        let token = InitialWorkspaceToken {
            primary_owner: hyperwm_utils::memory::Wp::null(),
            workspace_id: p_initial_workspace.id(),
            workspace_address: p_initial_workspace.addressable_name(),
            workspace_type: p_initial_workspace.type_(),
        };
        result.push((
            "HYPERWM_INITIAL_WORKSPACE_TOKEN".to_string(),
            G_TOKEN_MANAGER
                .pin()
                .register_new_token(std::rc::Rc::new(token), timeout),
        ));

        result
    }

    /// Spawns the raw proc.
    pub fn spawn_raw_proc(
        &self,
        args: &str,
        p_initial_workspace: Option<WorkspaceSp>,
        exec_rule_token: &str,
    ) -> Option<u64> {
        log!(Debug, "[executor] Executing {}", args);

        let launch_env = self.get_launch_env(p_initial_workspace);

        // In a HyperDE session the command starts through HyperDE's LaunchCommand, in a cgroup of its own, with the environment the child would get here; otherwise, and when that fails, it is spawned below (docs/BACKGROUND.md section 4).
        {
            // HyperDE spawns with its own environment, so the child gets the compositor's whole environment (as a direct spawn inherits it); variables that are not UTF-8 cannot travel over D-Bus and are left out.
            let mut env: Vec<(String, String)> = std::env::vars_os()
                .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
                .collect();
            env.extend(launch_env.iter().cloned());
            if G_COMPOSITOR.valid() {
                env.push((
                    "WAYLAND_DISPLAY".to_string(),
                    G_COMPOSITOR.pin().wl_display_socket.get(),
                ));
            }
            if !exec_rule_token.is_empty() {
                env.push((EXEC_RULE_ENV_NAME.to_string(), exec_rule_token.to_string()));
            }
            if let Some(pid) = crate::home::launch::launch_command(args, &env) {
                return Some(pid);
            }
        }

        let mut cmd = Command::new("/bin/sh");
        cmd.arg("-c").arg(args);
        cmd.stdout(Stdio::null()).stderr(Stdio::null());

        for (k, v) in &launch_env {
            cmd.env(k, v);
        }
        if G_COMPOSITOR.valid() {
            cmd.env(
                "WAYLAND_DISPLAY",
                G_COMPOSITOR.pin().wl_display_socket.get(),
            );
        }
        if !exec_rule_token.is_empty() {
            cmd.env(EXEC_RULE_ENV_NAME, exec_rule_token);
        }

        let restore_nofile = G_COMPOSITOR.valid();
        // A child does not inherit the compositor's negative oom_score_adj (docs/BACKGROUND.md section 3.6).
        let reset_oom = crate::home::launch::reset_oom_score_in_child();
        // SAFETY: the hook runs in the forked child before exec; it only resets the
        // file limit through the compositor, clears the
        // signal mask with sigprocmask and may write its oom_score_adj with open,
        // write and close, all async-signal-safe.
        unsafe {
            cmd.pre_exec(move || {
                // run in child
                if restore_nofile {
                    G_COMPOSITOR.pin().restore_nofile();
                }

                let mut set: libc::sigset_t = std::mem::zeroed();
                libc::sigemptyset(&mut set);
                libc::sigprocmask(libc::SIG_SETMASK, &set, std::ptr::null_mut());

                // Raising oom_score_adj back to 0 needs no privilege; open, write and close are async-signal-safe.
                if reset_oom {
                    let fd = libc::open(
                        c"/proc/self/oom_score_adj".as_ptr(),
                        libc::O_WRONLY | libc::O_CLOEXEC,
                    );
                    if fd >= 0 {
                        libc::write(fd, b"0".as_ptr().cast(), 1);
                        libc::close(fd);
                    }
                }
                Ok(())
            });
        }

        let child = match cmd.spawn() {
            Ok(c) => c,
            Err(_) => {
                log!(Debug, "Fail to fork");
                return None;
            }
        };
        // run in parent

        let pid = child.id();
        log!(Debug, "[executor] Process created with pid {}", pid);

        // the compositor reaps its children (SIGCHLD); the handle is not waited for
        drop(child);

        Some(pid as u64)
    }
}

global!(static EXECUTOR: Executor);

thread_local! {
    static EXECUTOR_MADE: Cell<bool> = const { Cell::new(false) };
}

pub fn executor() -> &'static Global<Executor> {
    if !EXECUTOR_MADE.with(|m| m.replace(true)) {
        EXECUTOR.set(make_unique_cyclic(Executor::new));
    }
    &EXECUTOR
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_rule_tokens_are_uuids() {
        use crate::managers::token_manager::TokenManager;
        use hyperwm_utils::memory::make_unique;

        G_TOKEN_MANAGER.set(make_unique(TokenManager::default()));
        let t = register_exec_token();
        // A random UUID: 8-4-4-4-12 hex digits.
        assert_eq!(t.len(), 36);
        assert!(
            t.bytes()
                .enumerate()
                .all(|(i, c)| if [8, 13, 18, 23].contains(&i) {
                    c == b'-'
                } else {
                    c.is_ascii_hexdigit()
                })
        );
        assert_ne!(t, register_exec_token());
        assert!(G_TOKEN_MANAGER.pin().get_token(&t).valid());
        G_TOKEN_MANAGER.reset();
    }
}
