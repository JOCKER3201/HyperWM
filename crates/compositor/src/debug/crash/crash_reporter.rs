// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner: runtime.
//
// The backtrace is a `std::backtrace::Backtrace`, captured after the report so far was flushed (capturing allocates and is not async-signal-safe); the symbolizer is std's, so the report holds one text block per frame.
// Rust panics unwind and are reported by a panic hook (`install_panic_hook`), docs/CONVENTIONS.md section 10; the signal path (`create_and_save_crash`, for SIGSEGV and SIGABRT) and the panic path write the same report, only the line naming the cause differs. A panic inside a call into the embedded shell is caught and restarts the shell (docs/ARCHITECTURE.md, section 2): the hook logs it and writes no report.
// The report names HyperWM's version next to the git fields (which are empty when not built from a checkout) and has no plugin list (`hyperwm-embed` replaces plugins).
// The report file is opened with `O_TRUNC`, so a second report of the same process (a second panic) replaces the first instead of leaving its tail.
// The "debug" flag is `crate::macros::ISDEBUG`; Xwayland is a runtime option, so there is no "no xwayland" flag.

use std::backtrace::Backtrace;
use std::ffi::{CStr, c_int};
use std::panic::PanicHookInfo;
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};

use crate::debug::crash::signal_safe::{self, BufFileWriter, MaxLengthCString};
use crate::debug::log::logger::logger;
use crate::embed::isolation::in_shell_call;
use crate::macros::ISDEBUG;
use crate::version::{GIT_COMMIT_DATE, GIT_COMMIT_HASH, GIT_TAG, HYPERWM_VERSION};

static MESSAGES: [&CStr; 18] = [
    c"Sorry, didn't mean to...",
    c"This was an accident, I swear!",
    c"Calm down, it was a misinput! MISINPUT!",
    c"Oops",
    c"Who tried dividing by zero?!",
    c"Maybe you should try dusting your PC in the meantime?",
    c"I tried so hard, and got so far...",
    c"I don't feel so good...",
    c"*thud*",
    c"Well this is awkward.",
    c"\"stable\"",
    c"I hope you didn't have any unsaved progress.",
    c"All these computers...",
    c"The math isn't mathing...",
    c"We've got an imposter in the code!",
    c"Well, at least the crash reporter didn't crash!",
    c"Everything's just fi-",
    c"Have you tried asking HyperWM politely not to crash?",
];

/// The shell commands the report runs for the GPU and os-release sections.
pub struct ReportCommands<'a> {
    pub gpu: &'a CStr,
    pub os_release: &'a CStr,
}

impl Default for ReportCommands<'static> {
    fn default() -> Self {
        ReportCommands {
            gpu: c"lspci -vnn | grep -E '(VGA|Display|3D)'",
            os_release: c"cat /etc/os-release | sed 's/^/\t/'",
        }
    }
}

static GPU_COMMAND: AtomicPtr<libc::c_char> = AtomicPtr::new(std::ptr::null_mut());
static OS_RELEASE_COMMAND: AtomicPtr<libc::c_char> = AtomicPtr::new(std::ptr::null_mut());

/// Replaces the commands the reports run for the GPU and os-release sections
/// (tests, and installations whose `lspci` lives elsewhere). Stored in
/// atomics so the signal path reads them without a lock.
pub fn set_report_commands(gpu: &'static CStr, os_release: &'static CStr) {
    GPU_COMMAND.store(gpu.as_ptr().cast_mut(), Ordering::SeqCst);
    OS_RELEASE_COMMAND.store(os_release.as_ptr().cast_mut(), Ordering::SeqCst);
}

/// The commands the reports run: the defaults unless `set_report_commands` ran.
fn report_commands() -> ReportCommands<'static> {
    let defaults = ReportCommands::default();
    let gpu = GPU_COMMAND.load(Ordering::SeqCst);
    let os_release = OS_RELEASE_COMMAND.load(Ordering::SeqCst);
    ReportCommands {
        // SAFETY: the pointers come from `&'static CStr`s in `set_report_commands`.
        gpu: if gpu.is_null() {
            defaults.gpu
        } else {
            unsafe { CStr::from_ptr(gpu) }
        },
        // SAFETY: as above.
        os_release: if os_release.is_null() {
            defaults.os_release
        } else {
            unsafe { CStr::from_ptr(os_release) }
        },
    }
}

/// What the report says happened.
pub enum Cause<'a> {
    /// The process received a fatal signal.
    Signal(c_int),
    /// A panic that is not caught by the shell isolation.
    Panic {
        thread: &'a str,
        message: &'a str,
        location: &'a str,
    },
}

/// <random> is not async-signal-safe, fake it with time(NULL) instead
fn get_random_message() -> &'static CStr {
    // SAFETY: `time` with a null pointer only returns the time.
    let now = unsafe { libc::time(std::ptr::null_mut()) };
    MESSAGES[(now as u64 % MESSAGES.len() as u64) as usize]
}

/// Exits the with error.
fn exit_with_error(err: &CStr) -> ! {
    // SAFETY: writes the bytes of a C string to stderr, then aborts.
    unsafe {
        let _ = libc::write(
            libc::STDERR_FILENO,
            err.as_ptr().cast::<libc::c_void>(),
            err.to_bytes().len(),
        );
        // perror() is not signal-safe, but we use it here
        // because if the crash-handler already crashed, it can't get any worse.
        libc::perror(c"".as_ptr());
        libc::abort()
    }
}

/// Writes the crash report of a fatal signal to `$XDG_CACHE_HOME/hyperwm`
/// (or `$HOME/.cache/hyperwm`)
/// and announces it on stderr. Meant to be called from the signal handler:
/// everything up to the backtrace uses the stack only.
pub fn create_and_save_crash(sig: c_int) {
    create_and_save(&Cause::Signal(sig), &report_commands());
}

/// The report for a panic (called by the panic hook).
pub fn create_and_save_panic(thread: &str, message: &str, location: &str) {
    create_and_save(
        &Cause::Panic {
            thread,
            message,
            location,
        },
        &report_commands(),
    );
}

/// The body of `create_and_save_crash` with the report's commands made
/// explicit (the tests run `echo` instead of `lspci`).
pub fn create_and_save(cause: &Cause<'_>, commands: &ReportCommands<'_>) {
    let report_fd: c_int;

    // We're in the signal handler, so we *only* have stack memory.
    // To save as much stack memory as possible,
    // destroy things as soon as possible.
    {
        let mut report_path = MaxLengthCString::<255>::new();

        let home = signal_safe::getenv(c"HOME");
        let cache_home = signal_safe::getenv(c"XDG_CACHE_HOME");

        if let Some(cache_home) = cache_home.filter(|c| !c.is_empty()) {
            report_path.push_cstr(cache_home);
            report_path.push_str("/hyperwm");
        } else if let Some(home) = home.filter(|h| !h.is_empty()) {
            report_path.push_cstr(home);
            report_path.push_str("/.cache/hyperwm");
        } else {
            exit_with_error(c"$CACHE_HOME and $HOME not set, nowhere to report crash\n");
        }

        // SAFETY: `get_str` is a NUL-terminated string that lives on the stack.
        let ret = unsafe { libc::mkdir(report_path.get_str().as_ptr(), libc::S_IRWXU) };
        if ret < 0 && last_errno() != libc::EEXIST {
            exit_with_error(c"failed to mkdir() crash report directory\n");
        }

        report_path.push_str("/hyperwmCrashReport");
        // SAFETY: getpid cannot fail.
        report_path.write_num(unsafe { libc::getpid() } as usize);
        report_path.push_str(".txt");

        {
            let mut stderr_out = BufFileWriter::<64>::new(libc::STDERR_FILENO);
            stderr_out.push_str("HyperWM has crashed :( Consult the crash report at ");
            if !report_path.bounds_exceeded() {
                stderr_out.push_cstr(report_path.get_str());
            } else {
                stderr_out.push_str("[ERROR: Crash report path does not fit into memory! Check if your $CACHE_HOME/$HOME is too deeply nested. Max 255 characters.]");
            }

            stderr_out.push_str(" for more information.\n");
            stderr_out.flush();
        }

        // SAFETY: the path is a NUL-terminated string that lives on the stack.
        report_fd = unsafe {
            libc::open(
                report_path.get_str().as_ptr(),
                libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC,
                (libc::S_IRUSR | libc::S_IWUSR) as libc::c_uint,
            )
        };
        if report_fd < 0 {
            exit_with_error(c"Failed to open crash report path for writing");
        }
    }
    let mut final_crash_report = BufFileWriter::<512>::new(report_fd);

    final_crash_report.push_str("--------------------------------------------\n   HyperWM Crash Report\n--------------------------------------------\n");
    final_crash_report.push_cstr(get_random_message());
    final_crash_report.push_str("\n\n");

    match cause {
        Cause::Signal(sig) => {
            final_crash_report.push_str("HyperWM received signal ");
            final_crash_report.write_num(*sig as usize);
            final_crash_report.push_char(b'(');
            final_crash_report.push_cstr(signal_safe::strsignal(*sig));
            final_crash_report.push_str(")");
        }
        Cause::Panic {
            thread,
            message,
            location,
        } => {
            final_crash_report.push_str("HyperWM panicked in thread '");
            final_crash_report.push_str(thread);
            final_crash_report.push_str("': ");
            final_crash_report.push_str(message);
            final_crash_report.push_str("\nat ");
            final_crash_report.push_str(location);
        }
    }
    final_crash_report.push_str("\nVersion: ");
    final_crash_report.push_str(GIT_COMMIT_HASH);
    final_crash_report.push_str("\nTag: ");
    final_crash_report.push_str(GIT_TAG);
    final_crash_report.push_str("\nDate: ");
    final_crash_report.push_str(GIT_COMMIT_DATE);
    final_crash_report.push_str("\nHyperWM: ");
    final_crash_report.push_str(HYPERWM_VERSION);
    final_crash_report.push_str("\nFlags:\n");
    if ISDEBUG {
        final_crash_report.push_str("debug\n");
    }
    final_crash_report.push_str("\n");

    final_crash_report.push_str("System info:\n");

    {
        // SAFETY: a zeroed utsname is valid for `uname` to fill.
        let mut uname_info: libc::utsname = unsafe { std::mem::zeroed() };
        // SAFETY: `uname_info` is a valid utsname.
        unsafe { libc::uname(&mut uname_info) };

        final_crash_report.push_str("\tSystem name: ");
        final_crash_report.push_cstr(
            // SAFETY: `uname` fills NUL-terminated fields.
            unsafe { CStr::from_ptr(uname_info.sysname.as_ptr()) },
        );
        final_crash_report.push_str("\n\tNode name: ");
        final_crash_report.push_cstr(
            // SAFETY: as above.
            unsafe { CStr::from_ptr(uname_info.nodename.as_ptr()) },
        );
        final_crash_report.push_str("\n\tRelease: ");
        final_crash_report.push_cstr(
            // SAFETY: as above.
            unsafe { CStr::from_ptr(uname_info.release.as_ptr()) },
        );
        final_crash_report.push_str("\n\tVersion: ");
        final_crash_report.push_cstr(
            // SAFETY: as above.
            unsafe { CStr::from_ptr(uname_info.version.as_ptr()) },
        );
        final_crash_report.push_str("\n\n");
    }

    final_crash_report.push_str("GPU:\n\t");
    final_crash_report.write_cmd_output(commands.gpu);

    final_crash_report.push_str("\n\nos-release:\n");
    final_crash_report.write_cmd_output(commands.os_release);

    final_crash_report.push_char(b'\n');

    // The backtrace allocates, and hence is NOT async-signal-safe.
    // Make sure that we save the current known crash report information,
    // so that if we are caught in a deadlock during a call to malloc(),
    // there is still something to debug from.
    final_crash_report.flush();

    final_crash_report.push_str("Backtrace:\n");

    let callstack = Backtrace::force_capture().to_string();
    final_crash_report.push_str(&callstack);

    final_crash_report.push_str("\n\nLog tail:\n");

    final_crash_report.push_str(&logger().rolling());
}

fn last_errno() -> c_int {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

/// The text of a panic payload (`&str` and `String`, which `panic!` makes).
fn payload_text(info: &PanicHookInfo<'_>) -> String {
    if let Some(s) = info.payload().downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = info.payload().downcast_ref::<String>() {
        s.clone()
    } else {
        "<non-string panic payload>".to_string()
    }
}

/// Set while the hook writes a report, so a panic inside it does not recurse.
static REPORTING: AtomicBool = AtomicBool::new(false);

/// `alarm`'s handler: kills the program if the reporter is caught in a
/// deadlock (installed as the SIGALRM handler by the signal path).
extern "C" fn on_report_timeout(_sig: c_int) {
    let msg = c"\nCrashReporter exceeded timeout, forcefully exiting\n";
    // SAFETY: write and abort are async-signal-safe.
    unsafe {
        let _ = libc::write(
            libc::STDERR_FILENO,
            msg.as_ptr().cast::<libc::c_void>(),
            msg.to_bytes().len(),
        );
        libc::abort();
    }
}

/// The panic hook: logs the panic, and unless it happens in a call into the
/// embedded shell (caught by the isolation, which restarts the shell) writes
/// the crash report. Chains to the hook that was installed before.
fn panic_hook(info: &PanicHookInfo<'_>) {
    let thread = std::thread::current();
    let thread_name = thread.name().unwrap_or("<unnamed>");
    let message = payload_text(info);
    let location = match info.location() {
        Some(l) => format!("{}:{}:{}", l.file(), l.line(), l.column()),
        None => "<unknown location>".to_string(),
    };

    if in_shell_call() {
        crate::log!(
            Err,
            "panic in a call into the shell (the shell is restarted): {} at {}",
            message,
            location
        );
        crate::debug::log::logger::logger().utils_logger().flush();
        return;
    }

    crate::log!(
        Crit,
        "panic in thread '{}': {} at {}",
        thread_name,
        message,
        location
    );
    // The log file is written out here: the logger's destructor does not run on a
    // Rust panic.
    crate::debug::log::logger::logger().utils_logger().flush();

    if REPORTING.swap(true, Ordering::SeqCst) {
        return;
    }

    // Kill the program if the crash-reporter is caught in a deadlock.
    // SAFETY: installs a handler that only calls async-signal-safe functions.
    unsafe {
        libc::signal(
            libc::SIGALRM,
            on_report_timeout as *const () as libc::sighandler_t,
        );
        libc::alarm(15);
    }

    create_and_save_panic(thread_name, &message, &location);

    // SAFETY: cancels the alarm and restores the default action.
    unsafe {
        libc::alarm(0);
        libc::signal(libc::SIGALRM, libc::SIG_DFL);
    }

    REPORTING.store(false, Ordering::SeqCst);
}

/// Installs the crash reporter's panic hook (once; the previous hook, usually
/// the standard one that prints the message, still runs after it).
pub fn install_panic_hook() {
    static INSTALLED: AtomicBool = AtomicBool::new(false);
    if INSTALLED.swap(true, Ordering::SeqCst) {
        return;
    }

    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        panic_hook(info);
        previous(info);
    }));
}
