// HyperWM's own test of src/debug/crash/crash_reporter.rs: the report text of the
// signal path and of the panic hook, written under the target directory.
//
// Everything is one #[test]: it sets XDG_CACHE_HOME and HOME for the process
// and installs the process-wide panic hook, which no other test of this
// binary may see. The report's commands (lspci, cat /etc/os-release) are
// replaced by `echo`, so the test reads no hardware.

use std::ffi::CStr;
use std::fs;
use std::panic::catch_unwind;
use std::path::PathBuf;

use hyperwm_compositor::debug::crash::crash_reporter::{
    Cause, ReportCommands, create_and_save, install_panic_hook, set_report_commands,
};
use hyperwm_compositor::debug::log::logger::logger;
use hyperwm_compositor::embed::registration::{shell_active, start_shell, stop_shell};
use hyperwm_compositor::event::event_bus::{bus, reset_bus};
use hyperwm_embed::{Event, Host, Registration, RestartPolicy, Shell, ShellFactory, Snapshot};
use std::rc::Rc;

/// The messages of the crash reporter's `MESSAGES`.
const MESSAGES: [&str; 18] = [
    "Sorry, didn't mean to...",
    "This was an accident, I swear!",
    "Calm down, it was a misinput! MISINPUT!",
    "Oops",
    "Who tried dividing by zero?!",
    "Maybe you should try dusting your PC in the meantime?",
    "I tried so hard, and got so far...",
    "I don't feel so good...",
    "*thud*",
    "Well this is awkward.",
    "\"stable\"",
    "I hope you didn't have any unsaved progress.",
    "All these computers...",
    "The math isn't mathing...",
    "We've got an imposter in the code!",
    "Well, at least the crash reporter didn't crash!",
    "Everything's just fi-",
    "Have you tried asking HyperWM politely not to crash?",
];

const BANNER: &str = "--------------------------------------------\n   HyperWM Crash Report\n--------------------------------------------\n";

fn commands() -> ReportCommands<'static> {
    ReportCommands {
        gpu: c"echo test-gpu-line",
        os_release: c"echo test-os-release",
    }
}

fn report_path(cache_dir: &std::path::Path) -> PathBuf {
    cache_dir
        .join("hyperwm")
        .join(format!("hyperwmCrashReport{}.txt", std::process::id()))
}

/// A shell that panics when the configuration reloads.
struct PanickingShell;

impl Shell for PanickingShell {
    fn registration(&self) -> Registration {
        Registration::new("crash-test-shell")
    }

    fn registered(&mut self, host: Rc<dyn Host>, snapshot: Snapshot) {
        let _ = (host, snapshot);
    }

    fn event(&mut self, event: &Event) {
        if *event == Event::ConfigReloaded {
            panic!("the shell panics on purpose");
        }
    }
}

/// Checks the parts every report has; returns the text.
fn check_common(path: &std::path::Path, marker: &str) -> String {
    let report = fs::read_to_string(path).expect("the report was not written");

    // the banner, then one of the messages
    assert!(report.starts_with(BANNER), "banner: {report}");
    let after_banner = &report[BANNER.len()..];
    let message_line = after_banner.lines().next().unwrap();
    assert!(MESSAGES.contains(&message_line), "message: {message_line}");

    // system info from uname
    let hostname = fs::read_to_string("/proc/sys/kernel/hostname").unwrap();
    assert!(report.contains("System info:\n\tSystem name: Linux\n\tNode name: "));
    assert!(report.contains(&format!(
        "\n\tNode name: {}\n\tRelease: ",
        hostname.trim_end()
    )));

    // the commands' output in the report's layout
    assert!(
        report.contains("GPU:\n\ttest-gpu-line\n\n\nos-release:\ntest-os-release\n"),
        "commands: {report}"
    );
    assert!(report.contains("\nFlags:\n"));
    assert!(report.contains("\nHyperWM: 0.0.1"));

    // the backtrace, and the log tail with what was logged before
    assert!(report.contains("\nBacktrace:\n"));
    assert!(report.contains("\n\nLog tail:\n"));
    let tail = &report[report.find("Log tail:\n").unwrap()..];
    assert!(tail.contains(marker), "log tail: {tail}");

    report
}

#[test]
fn runtime_crash_report_and_panic_hook() {
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("crash_reporter");
    let _ = fs::remove_dir_all(&root);
    let cache = root.join("cache");
    let home = root.join("home");
    fs::create_dir_all(&cache).unwrap();
    fs::create_dir_all(home.join(".cache")).unwrap();

    // SAFETY: this is the only test of the binary, so no other thread reads
    // or writes the environment while it changes.
    unsafe {
        std::env::set_var("XDG_CACHE_HOME", &cache);
        std::env::set_var("HOME", &home);
    }

    // The log tail: the rolling log of this thread's logger.
    logger().init_is(root.to_str().unwrap());
    hyperwm_compositor::log!(Debug, "crash-test-marker-one");

    // 1. The signal path.
    let path = report_path(&cache);
    create_and_save(&Cause::Signal(libc::SIGSEGV), &commands());
    let report = check_common(&path, "crash-test-marker-one");
    assert!(
        report.contains("HyperWM received signal 11(SEGV)\nVersion: "),
        "cause: {report}"
    );
    assert!(report.contains("\nTag: "));
    assert!(report.contains("\nDate: "));
    // the file is private to the user
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let dir_mode = fs::metadata(path.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700);
    }

    // a second report of the same process replaces the first
    create_and_save(&Cause::Signal(libc::SIGABRT), &commands());
    let report = fs::read_to_string(&path).unwrap();
    assert!(report.contains("HyperWM received signal 6(ABRT)\n"));
    assert!(!report.contains("(SEGV)"));

    // 2. The panic hook writes the same report with the panic as the cause.
    set_report_commands(c"echo test-gpu-line", c"echo test-os-release");
    install_panic_hook();
    install_panic_hook(); // installing twice installs once
    hyperwm_compositor::log!(Debug, "crash-test-marker-two");
    let caught = catch_unwind(|| {
        panic!("boom for the crash report");
    });
    assert!(caught.is_err());

    let report = check_common(&path, "crash-test-marker-two");
    assert!(
        report.contains("HyperWM panicked in thread '"),
        "panic: {report}"
    );
    assert!(
        report.contains("': boom for the crash report\nat "),
        "panic: {report}"
    );
    assert!(report.contains("runtime_crash.rs:"), "location: {report}");
    assert!(
        report.contains("panic in thread '"),
        "the hook logs the panic"
    );
    assert!(!report.contains("received signal"));

    // a String payload and a formatted message
    let n = 42;
    let caught = catch_unwind(|| {
        panic!("formatted {n}");
    });
    assert!(caught.is_err());
    let report = fs::read_to_string(&path).unwrap();
    assert!(report.contains("': formatted 42\nat "));

    // A panic in a call into the embedded shell is caught by the isolation, which
    // restarts the shell: the hook logs it and writes no report.
    let before = fs::read_to_string(&path).unwrap();
    let factory: ShellFactory = Rc::new(|| Box::new(PanickingShell));
    start_shell(factory, RestartPolicy::default());
    bus().events.config.reloaded.emit(());
    assert!(shell_active(), "the shell was restarted");
    assert_eq!(fs::read_to_string(&path).unwrap(), before, "no new report");
    assert!(
        logger()
            .rolling()
            .contains("panic in a call into the shell (the shell is restarted): the shell panics on purpose at "),
        "the hook logs it"
    );
    stop_shell();
    reset_bus();

    // 3. $XDG_CACHE_HOME empty or unset: $HOME/.cache/hyperwm
    // SAFETY: as above.
    unsafe { std::env::set_var("XDG_CACHE_HOME", "") };
    create_and_save(&Cause::Signal(libc::SIGFPE), &commands());
    let report = fs::read_to_string(report_path(&home.join(".cache"))).unwrap();
    assert!(report.contains("HyperWM received signal 8(FPE)\n"));

    // SAFETY: as above.
    unsafe { std::env::remove_var("XDG_CACHE_HOME") };
    create_and_save(&Cause::Signal(libc::SIGBUS), &commands());
    let report = fs::read_to_string(report_path(&home.join(".cache"))).unwrap();
    assert!(report.contains("HyperWM received signal 7(BUS)\n"));

    let _: &CStr = c"";
}
