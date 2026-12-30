// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests: the parts of src/helpers that
// tests/helpers does not cover. Expected values come from the helpers'
// sources named in each test.

use std::cell::{Cell, RefCell};
use std::os::fd::AsRawFd;
use std::rc::Rc;

use hyperwm_compositor::helpers::animated_variable::*;
use hyperwm_compositor::helpers::async_dialog_box::AsyncDialogBox;
use hyperwm_compositor::helpers::cm::color_management::*;
use hyperwm_compositor::helpers::color::ColorRgba;
use hyperwm_compositor::helpers::cursor_shapes::CURSOR_SHAPE_NAMES;
use hyperwm_compositor::helpers::defer::promise::Promise;
use hyperwm_compositor::helpers::drm;
use hyperwm_compositor::helpers::misc_functions::*;
use hyperwm_compositor::helpers::motion_blur::{self, Tracker};
use hyperwm_compositor::helpers::system_info::{self, OutputFormat};
use hyperwm_compositor::helpers::wl_classes::SwitchDevice;
use hyperwm_protocols::color_management_v1::{
    WpColorManagerV1Primaries, WpColorManagerV1TransferFunction,
};
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::os::file_descriptor::FileDescriptor;

// --- misc_functions ---

#[test]
fn misc_absolute_path() {
    // Absolute paths stay; relative ones resolve against the current file's directory.
    assert_eq!(absolute_path("/etc/x.conf", "/a/b/c.conf"), "/etc/x.conf");
    assert_eq!(absolute_path("x.conf", "/a/b/c.conf"), "/a/b/x.conf");
    assert_eq!(absolute_path("./x.conf", "/a/b/c.conf"), "/a/b/x.conf");
    assert_eq!(absolute_path("../x.conf", "/a/b/c.conf"), "/a/x.conf");
    assert_eq!(absolute_path(".hidden", "/a/b/c.conf"), "/a/b/.hidden");
    // An empty current path replaces one more character (`2 + current_path.empty()`).
    assert_eq!(absolute_path("./x.conf", ""), "x.conf");
}

#[test]
fn misc_escape_json_control_characters() {
    assert_eq!(escape_json_strings("\u{8}\u{c}"), "\\b\\f");
    assert_eq!(escape_json_strings("\u{1}a\u{1f}"), "\\u0001a\\u001f");
    assert_eq!(escape_json_strings("ż\u{7f}"), "ż\u{7f}");
}

#[test]
fn misc_plus_minus_keyword() {
    assert_eq!(get_plus_minus_keyword_result("+5", 10.0), Some(15.0));
    assert_eq!(get_plus_minus_keyword_result("-2.5", 10.0), Some(7.5));
    assert_eq!(get_plus_minus_keyword_result("abc", 10.0), None);
}

#[test]
fn misc_clean_cmd_for_workspace() {
    assert_eq!(clean_cmd_for_workspace("2", "   "), None);
    assert_eq!(
        clean_cmd_for_workspace("2", " kitty "),
        Some("[workspace 2] kitty".to_string())
    );
    assert_eq!(
        clean_cmd_for_workspace("2", "[float; workspace 5 silent] kitty"),
        // The command keeps the space after ']' (it is not trimmed again).
        Some("[float;workspace 2]  kitty".to_string())
    );
    assert_eq!(
        clean_cmd_for_workspace("name:x", "[float] kitty"),
        Some("[float;workspace name:x]  kitty".to_string())
    );
}

#[test]
fn misc_vec_to_rect_distance_squared() {
    let p1 = Vector2D::new(0.0, 0.0);
    let p2 = Vector2D::new(10.0, 10.0);
    assert_eq!(
        vec_to_rect_distance_squared(&Vector2D::new(5.0, 5.0), &p1, &p2),
        0.0
    );
    assert_eq!(
        vec_to_rect_distance_squared(&Vector2D::new(13.0, 14.0), &p1, &p2),
        25.0
    );
    assert_eq!(
        vec_to_rect_distance_squared(&Vector2D::new(-3.0, 5.0), &p1, &p2),
        9.0
    );
}

#[test]
fn misc_exec_and_get() {
    assert_eq!(exec_and_get("printf hello"), "hello");
}

#[test]
fn misc_ppid_and_binary_name_of_own_process() {
    let pid = std::process::id() as i64;
    let ppid = get_ppid_of(pid);
    assert_eq!(
        ppid,
        rustix::process::getppid()
            .map(|p| p.as_raw_nonzero().get() as i64)
            .unwrap_or(0)
    );
    assert_eq!(get_ppid_of(-1), 0);

    let exe = binary_name_for_pid(std::process::id() as i32).expect("own exe");
    assert_eq!(
        std::path::PathBuf::from(exe),
        std::fs::canonicalize(std::env::current_exe().unwrap()).unwrap()
    );
    assert_eq!(binary_name_for_pid(0), Err("No pid for client".to_string()));
    assert_eq!(
        binary_name_for_wl_client(None),
        Err("client unknown".to_string())
    );
}

#[test]
fn misc_device_name_to_internal_string() {
    assert_eq!(
        device_name_to_internal_string("Logitech USB Receiver, Mouse\n"),
        "logitech-usb-receiver--mouse-"
    );
}

#[test]
fn misc_backtrace_without_execinfo() {
    let bt = get_backtrace();
    assert_eq!(bt.len(), 1);
    assert_eq!(bt[0].desc, "configuration does not support execinfo.h");
}

#[test]
#[should_panic(expected = "the reason")]
fn misc_throw_error_panics() {
    throw_error("the reason");
}

#[test]
fn misc_string_to_percentage_errors() {
    assert!(string_to_percentage("abc%", 100.0).is_err());
    assert!(string_to_percentage("", 100.0).is_err());
}

#[test]
fn misc_nvidia_driver_version_bounds() {
    // Any parsed major version (0 when there is none) is >= 0 and < i32::MAX.
    assert!(is_nvidia_driver_version_at_least(0));
    assert!(!is_nvidia_driver_version_at_least(i32::MAX));
}

#[test]
fn misc_allocate_shm_file() {
    let fd = allocate_shm_file(4096);
    assert!(fd.is_valid());
    // SAFETY: the descriptor is open for the call.
    let st = rustix::fs::fstat(unsafe { std::os::fd::BorrowedFd::borrow_raw(fd.get()) }).unwrap();
    assert_eq!(st.st_size, 4096);
}

#[test]
fn misc_allocate_shm_file_pair() {
    let mut rw = FileDescriptor::new();
    let mut ro = FileDescriptor::new();
    assert!(allocate_shm_file_pair(8192, &mut rw, &mut ro));
    assert!(rw.is_valid() && ro.is_valid());
    // SAFETY: the descriptors are open for the calls.
    let (rwb, rob) = unsafe {
        (
            std::os::fd::BorrowedFd::borrow_raw(rw.get()),
            std::os::fd::BorrowedFd::borrow_raw(ro.get()),
        )
    };
    assert_eq!(rustix::fs::fstat(rwb).unwrap().st_size, 8192);
    // The file mode is 0 (fchmod) and the second descriptor is read-only.
    assert_eq!(rustix::fs::fstat(rwb).unwrap().st_mode & 0o777, 0);
    let flags = rustix::fs::fcntl_getfl(rob).unwrap();
    assert!(
        !flags.contains(rustix::fs::OFlags::RDWR) && !flags.contains(rustix::fs::OFlags::WRONLY)
    );
    // Writes through the read-write descriptor are visible through the read-only one.
    rustix::io::pwrite(rwb, b"hi", 0).unwrap();
    let mut buf = [0u8; 2];
    rustix::io::pread(rob, &mut buf, 0).unwrap();
    assert_eq!(&buf, b"hi");
}

// --- drm ---

#[test]
fn drm_fence_helpers_on_invalid_fds() {
    assert!(!drm::export_fence(-1).is_valid());
    assert!(!drm::merge_fence(&FileDescriptor::new(), &FileDescriptor::new()).is_valid());
    // A pipe is no dma-buf and no sync_file: both ioctls fail.
    let (r, w) = rustix::pipe::pipe().unwrap();
    assert!(!drm::export_fence(r.as_raw_fd()).is_valid());
    let (a, b) = (FileDescriptor::from(r), FileDescriptor::from(w));
    assert!(!drm::merge_fence(&a, &b).is_valid());
}

#[test]
fn drm_same_gpu_shortcuts() {
    // Negative and equal fds count as the same GPU without any lookup.
    assert!(drm::same_gpu(-1, 3));
    assert!(drm::same_gpu(5, 5));
    // Two pipes are no DRM devices: the device lookup fails.
    let (r, w) = rustix::pipe::pipe().unwrap();
    assert!(!drm::same_gpu(r.as_raw_fd(), w.as_raw_fd()));
}

// --- cursor_shapes ---

#[test]
fn cursor_shape_names() {
    assert_eq!(CURSOR_SHAPE_NAMES.len(), 37);
    assert_eq!(CURSOR_SHAPE_NAMES[0], "invalid");
    assert_eq!(CURSOR_SHAPE_NAMES[1], "default");
    assert_eq!(CURSOR_SHAPE_NAMES[34], "zoom-out");
    assert_eq!(CURSOR_SHAPE_NAMES[36], "all-resize");
}

// --- motion_blur ---

#[test]
fn motion_blur_tracker() {
    let a = CBox::new(0.0, 0.0, 10.0, 10.0);
    let b = CBox::new(20.0, 5.0, 10.0, 10.0);
    assert_eq!(
        motion_blur::extents(&a, &b),
        CBox::new(0.0, 0.0, 30.0, 15.0)
    );

    let mut tracker = Tracker::default();
    assert!(tracker.state(4, &Vector2D::default(), false).is_none());
    tracker.record(&a, &b);
    let state = tracker
        .state(4, &Vector2D::new(1.0, 2.0), false)
        .expect("fresh state");
    assert_eq!(state.previous, CBox::new(1.0, 2.0, 10.0, 10.0));
    assert_eq!(state.current, CBox::new(21.0, 7.0, 10.0, 10.0));
    assert_eq!(state.samples, 4);
    assert_eq!(state.extents(), CBox::new(1.0, 2.0, 30.0, 15.0));

    tracker.record(&a, &a);
    assert!(tracker.state(4, &Vector2D::default(), false).is_none());
    tracker.reset();
    assert!(tracker.state(4, &Vector2D::default(), true).is_none());
}

// --- animated_variable ---

#[test]
fn animated_variable_types() {
    assert_eq!(type_to_animated_var_type::<f32>(), AnimatedVarType::Float);
    assert_eq!(
        type_to_animated_var_type::<Vector2D>(),
        AnimatedVarType::Vector
    );
    assert_eq!(
        type_to_animated_var_type::<ColorRgba>(),
        AnimatedVarType::Color
    );
    assert_eq!(AnimatedVarType::Invalid as i8, -1);
    assert_eq!(AVarDamagePolicy::None as i8, -1);
    assert_eq!(AVarDamagePolicy::Decoration as i8, 1);
    let ctx = AnimationContext::default();
    assert_eq!(ctx.e_damage_policy, AVarDamagePolicy::None);
    assert!(!ctx.p_window.valid());
}

// --- defer/promise ---

#[test]
fn promise_resolve_then() {
    let resolver = Rc::new(RefCell::new(None));
    let r2 = resolver.clone();
    let promise = Promise::<String>::make(move |r| *r2.borrow_mut() = Some(r));

    let seen = Rc::new(RefCell::new(String::new()));
    let s2 = seen.clone();
    promise.then(move |res| {
        assert!(!res.has_error());
        *s2.borrow_mut() = res.result();
    });
    let r = resolver.borrow_mut().take().unwrap();
    r.resolve("done".to_string());
    assert_eq!(*seen.borrow(), "done");
    // A second resolve or reject is ignored.
    r.reject("late");
    r.resolve("again".to_string());
    assert_eq!(*seen.borrow(), "done");
}

#[test]
fn promise_then_after_reject() {
    let promise = Promise::<i32>::make(|r| r.reject("nope"));
    let calls = Rc::new(Cell::new(0));
    let c2 = calls.clone();
    promise.then(move |res| {
        assert!(res.has_error());
        assert_eq!(res.error(), "nope");
        assert_eq!(res.result(), 0);
        c2.set(c2.get() + 1);
    });
    assert_eq!(calls.get(), 1);
}

// --- async_dialog_box ---
//
// `create` and the dialog process look `hyperwm-dialog` up in PATH, which is
// process-wide, so each scenario runs in a child process of this test binary
// (`--exact <child test>`) started with a private PATH under
// CARGO_TARGET_TMPDIR; the child tests do nothing in a normal run. The
// `hyperwm-dialog` there is a copy of the hyperwm-test-dialog helper
// (tests/dialog_support/hyperwm_test_dialog.rs), made by the single-threaded
// child itself before it starts any process.

/// The variable that tells a child test which scenario to run.
const DIALOG_SCENARIO_ENV: &str = "HYPERWM_TEST_DIALOG_SCENARIO";

fn dialog_path_dir(scenario: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("async-dialog-box")
        .join(scenario)
}

/// Runs the child test `test` of this binary with PATH set to the private
/// directory of `scenario`, and asserts that it passed.
fn run_dialog_child(test: &str, scenario: &str) {
    let dir = dialog_path_dir(scenario);
    let output = std::process::Command::new(std::env::current_exe().expect("own test binary"))
        .args([test, "--exact", "--test-threads=1", "--nocapture"])
        .env("PATH", &dir)
        .env(DIALOG_SCENARIO_ENV, scenario)
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run the child test");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "child test {test} failed:\n{stdout}\n{stderr}"
    );
    // The child really ran its test (it is not filtered out).
    assert!(
        stdout.contains("1 passed"),
        "child test {test} did not run:\n{stdout}\n{stderr}"
    );
}

/// In a child test: the scenario name, if this process runs `scenario`.
fn dialog_scenario_is(scenario: &str) -> bool {
    std::env::var(DIALOG_SCENARIO_ENV).is_ok_and(|s| s == scenario)
}

/// A display, its event loop and the event loop manager for the dialogs.
struct DialogLoop {
    display: hyperwm_wayland_server::Display,
}

impl DialogLoop {
    fn new() -> DialogLoop {
        use hyperwm_compositor::managers::event_loop::event_loop_manager::{
            EventLoopManager, G_EVENT_LOOP_MANAGER,
        };
        let display = hyperwm_wayland_server::Display::create().expect("display");
        G_EVENT_LOOP_MANAGER.set(EventLoopManager::create(
            &display,
            &display.get_event_loop(),
        ));
        DialogLoop { display }
    }

    /// Dispatches the loop until `done` holds, at most ten seconds.
    fn run_until(&self, done: impl Fn() -> bool) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !done() {
            assert!(
                std::time::Instant::now() < deadline,
                "the dialog did not hang up in time"
            );
            self.display
                .get_event_loop()
                .dispatch(100)
                .expect("dispatch");
        }
    }
}

impl Drop for DialogLoop {
    fn drop(&mut self) {
        hyperwm_compositor::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER.reset();
    }
}

/// Opens `dialog` and returns its pid and the slot its answer lands in.
fn open_dialog(
    dialog: &hyperwm_utils::memory::Sp<AsyncDialogBox>,
) -> (i32, Rc<RefCell<Option<String>>>) {
    let promise = dialog.open();
    assert!(promise.valid(), "open() returned a null promise");
    let answer = Rc::new(RefCell::new(None));
    let slot = answer.clone();
    promise.then(move |result| {
        assert!(!result.has_error());
        *slot.borrow_mut() = Some(result.result());
    });
    let pid = dialog.get_pid();
    assert!(pid > 0, "the dialog has no pid");
    (pid, answer)
}

fn buttons(labels: &[&str]) -> Vec<String> {
    labels.iter().map(|b| b.to_string()).collect()
}

#[test]
fn async_dialog_box_no_hyperwm_dialog() {
    std::fs::create_dir_all(dialog_path_dir("absent")).expect("private PATH directory");
    run_dialog_child("async_dialog_box_no_hyperwm_dialog_child", "absent");
}

#[test]
fn async_dialog_box_no_hyperwm_dialog_child() {
    if !dialog_scenario_is("absent") {
        return;
    }

    // `create`: no `hyperwm-dialog` in PATH gives null.
    let dialog = AsyncDialogBox::create("title", "text", buttons(&["Yes", "No"]));
    assert!(dialog.is_null());
    assert!(!AsyncDialogBox::is_async_dialog_box(
        std::process::id() as i32
    ));
    assert!(!AsyncDialogBox::is_priority_dialog_box(
        std::process::id() as i32
    ));
}

#[test]
fn async_dialog_box_with_hyperwm_dialog() {
    run_dialog_child("async_dialog_box_with_hyperwm_dialog_child", "present");
}

#[test]
fn async_dialog_box_with_hyperwm_dialog_child() {
    if !dialog_scenario_is("present") {
        return;
    }

    let dir = dialog_path_dir("present");
    std::fs::create_dir_all(&dir).expect("private PATH directory");
    std::fs::copy(
        env!("CARGO_BIN_EXE_hyperwm-test-dialog"),
        dir.join("hyperwm-dialog"),
    )
    .expect("copy the test dialog");

    // A fresh box: no process, not running, `lock_self` is the box.
    let dialog = AsyncDialogBox::create("Question", "Pick one", buttons(&["Yes", "No", "Maybe"]));
    assert!(dialog.valid());
    assert_eq!(dialog.get_pid(), 0);
    assert!(!dialog.is_running());
    assert!(dialog.lock_self() == dialog);
    // `kill` without a process does nothing.
    dialog.kill();

    // Without the event loop manager `open` fails like a failed
    // `wl_event_loop_add_fd` and nothing runs.
    assert!(dialog.open().is_null());
    assert!(!dialog.is_running());
    assert_eq!(dialog.get_pid(), 0);
    assert_eq!(dialog.strong_ref(), 1);

    let event_loop = DialogLoop::new();

    // The answer is the dialog's stdout; the arguments are --title, --text and
    // --buttons with the buttons joined by ';'.
    let (pid, answer) = open_dialog(&dialog);
    assert!(dialog.is_running());
    assert!(AsyncDialogBox::is_async_dialog_box(pid));
    assert!(!AsyncDialogBox::is_priority_dialog_box(pid));
    assert!(!AsyncDialogBox::is_async_dialog_box(pid + 1));
    // The self reference keeps the box while the dialog runs.
    assert_eq!(dialog.strong_ref(), 2);
    event_loop.run_until(|| answer.borrow().is_some());
    assert_eq!(
        answer.borrow().as_deref(),
        Some("args=6\ntitle=Question\ntext=Pick one\nbuttons=Yes;No;Maybe\nexec_rule=unset\n")
    );
    // On hangup: the pid leaves the list, the source is gone, the self
    // reference is dropped, the pid stays readable.
    assert!(!AsyncDialogBox::is_async_dialog_box(pid));
    assert!(!dialog.is_running());
    assert_eq!(dialog.get_pid(), pid);
    assert_eq!(dialog.strong_ref(), 1);

    // No buttons: an empty --buttons argument.
    let empty = AsyncDialogBox::create("Info", "Nothing to pick", Vec::new());
    let (_, answer) = open_dialog(&empty);
    event_loop.run_until(|| answer.borrow().is_some());
    assert_eq!(
        answer.borrow().as_deref(),
        Some("args=6\ntitle=Info\ntext=Nothing to pick\nbuttons=\nexec_rule=unset\n")
    );

    // A box whose last outside handle is dropped lives until its dialog hangs up.
    let detached = AsyncDialogBox::create("Detached", "text", buttons(&["OK"]));
    let weak = detached.downgrade();
    let (pid, answer) = open_dialog(&detached);
    drop(detached);
    assert!(!weak.expired());
    assert!(AsyncDialogBox::is_async_dialog_box(pid));
    event_loop.run_until(|| answer.borrow().is_some());
    assert!(weak.expired());
    assert!(!AsyncDialogBox::is_async_dialog_box(pid));

    // More output than one read collects it all.
    let big = AsyncDialogBox::create("big", "text", buttons(&["OK"]));
    let (_, answer) = open_dialog(&big);
    event_loop.run_until(|| answer.borrow().is_some());
    assert_eq!(answer.borrow().as_deref(), Some("x".repeat(5000).as_str()));

    // `set_exec_rule`: the rule goes to the rule engine; its token is the fresh
    // rule's empty `exec_token()`, so the dialog gets no exec-rule variable.
    let rules_before = hyperwm_compositor::desktop::rule::engine::rule_engine()
        .rules()
        .len();
    let ruled = AsyncDialogBox::create("Ruled", "text", buttons(&["OK"]));
    ruled.set_exec_rule("workspace 2 silent".to_string());
    let rules = hyperwm_compositor::desktop::rule::engine::rule_engine().rules();
    assert_eq!(rules.len(), rules_before + 1);
    assert_eq!(rules.last().expect("the exec rule").name(), "__exec_rule");
    let (_, answer) = open_dialog(&ruled);
    event_loop.run_until(|| answer.borrow().is_some());
    assert_eq!(
        answer.borrow().as_deref(),
        Some("args=6\ntitle=Ruled\ntext=text\nbuttons=OK\nexec_rule=unset\n")
    );

    // A priority dialog is a priority dialog box while it runs; `kill` sends
    // SIGKILL and the hangup resolves with what it printed until then.
    let hanging = AsyncDialogBox::create("hang", "text", buttons(&["OK"]));
    hanging.priority.set(true);
    let (pid, answer) = open_dialog(&hanging);
    assert!(AsyncDialogBox::is_async_dialog_box(pid));
    assert!(AsyncDialogBox::is_priority_dialog_box(pid));
    hanging.kill();
    event_loop.run_until(|| answer.borrow().is_some());
    let text = answer.borrow().clone().expect("answer");
    assert!(
        text.is_empty() || text == "waiting\n",
        "unexpected answer {text:?}"
    );
    assert!(!AsyncDialogBox::is_async_dialog_box(pid));
    assert!(!AsyncDialogBox::is_priority_dialog_box(pid));
    assert!(!hanging.is_running());
}

// --- wl_classes ---

#[test]
fn switch_device_equality() {
    assert!(SwitchDevice::default() == SwitchDevice::default());
}

// --- system_info (no machine data in the assertions) ---

#[test]
fn system_info_without_compositor() {
    let status = system_info::get_status(OutputFormat::Normal);
    assert_eq!(status, "\nconfigProvider: lua\nbackend: error\n");
    let json = system_info::get_status(OutputFormat::Json);
    assert_eq!(
        json,
        "\n{\n    \"configProvider\": \"lua\",\n    \"backend\": \"error\"\n}\n"
    );

    let version = system_info::get_version(OutputFormat::Normal);
    assert!(version.starts_with("HyperWM 0.0.1\n\n"));
    assert!(!version.contains("built from branch"));
    assert!(version.contains("Version ABI string: 0.0.1\n"));
    let json = system_info::get_version(OutputFormat::Json);
    assert!(json.starts_with("{\n    \"branch\": \""));
    assert!(json.contains("\"version\": \"0.0.1\""));
    assert!(json.ends_with("]\n}"));
    assert!(!json.contains(",]"));

    let info = system_info::get_system_info();
    assert!(info.contains("\n\nSystem Information:\nSystem name: "));
    assert!(info.contains("plugins:\n\tunknown: not runtime\n"));
    assert!(info.ends_with(&format!(
        "\n\nState:\n{}\n\n",
        system_info::get_status(OutputFormat::Normal)
    )));
}

// --- cm/color_management ---

#[test]
fn color_management_default_descriptions_have_fixed_ids() {
    assert_eq!(default_gamma22_image_description().pin().id(), 1);
    assert_eq!(default_srgb_image_description().pin().id(), 2);
    assert_eq!(default_hdr_image_description().pin().id(), 3);
    assert_eq!(scrgb_image_description().pin().id(), 4);
    assert_eq!(bt2100_image_description().pin().id(), 5);
    assert_eq!(linear_image_description().pin().id(), 6);
    assert_eq!(linear_nn_image_description().pin().id(), 7);
    // sRGB/BT709 primaries are registered first, BT2020 second.
    assert_eq!(
        default_gamma22_image_description()
            .pin()
            .get_primaries()
            .pin()
            .id(),
        1
    );
    assert_eq!(
        default_hdr_image_description()
            .pin()
            .get_primaries()
            .pin()
            .id(),
        2
    );
    assert_eq!(
        ImageDescription::from_id(3),
        default_hdr_image_description()
    );
    assert_eq!(
        PrimariesInfo::from_id(2).pin().value(),
        &color_primaries::BT2020
    );
    // Equal values give the registered description back.
    let again = ImageDescription::from_data(default_srgb_image_description().pin().value());
    assert_eq!(again, default_srgb_image_description());
    assert!(!again.pin().needs_cm(&default_srgb_image_description()));
    assert!(again.pin().needs_cm(&default_gamma22_image_description()));
}

#[test]
fn color_management_protocol_conversions() {
    assert_eq!(
        convert_primaries_to_wp(Primaries::Bt2020),
        WpColorManagerV1Primaries::BT2020
    );
    assert_eq!(
        convert_primaries_from_wp(WpColorManagerV1Primaries::ADOBE_RGB),
        Primaries::AdobeRgb
    );
    assert_eq!(
        convert_transfer_function_to_wp(TransferFunction::Linear, true),
        WpColorManagerV1TransferFunction::EXT_LINEAR
    );
    assert_eq!(
        convert_transfer_function_to_wp(TransferFunction::Srgb, true),
        WpColorManagerV1TransferFunction::SRGB
    );
    assert_eq!(
        convert_transfer_function_to_wp(TransferFunction::Srgb, false),
        WpColorManagerV1TransferFunction::COMPOUND_POWER_2_4
    );
    assert_eq!(
        convert_transfer_function_to_wp(TransferFunction::Hlg, true),
        WpColorManagerV1TransferFunction::HLG
    );
    assert_eq!(
        convert_transfer_function_from_wp(WpColorManagerV1TransferFunction::COMPOUND_POWER_2_4),
        TransferFunction::Srgb
    );
    assert_eq!(
        convert_transfer_function_from_wp(WpColorManagerV1TransferFunction::ST2084_PQ),
        TransferFunction::St2084Pq
    );
    assert_eq!(
        tf_to_string(TransferFunction::Linear),
        "TF:INTERNAL LINEAR NOT NORMALISED"
    );
    assert_eq!(tf_to_string(TransferFunction::St2084Pq), "TF:ST2084_PQ");
}

#[test]
fn color_management_luminance_ranges() {
    let hdr = default_hdr_image_description();
    let hdr = hdr.pin();
    assert_eq!(hdr.value().get_tf_min_luminance(-1.0), HDR_MIN_LUMINANCE);
    assert_eq!(hdr.value().get_tf_max_luminance(-1), HDR_MAX_LUMINANCE);
    assert_eq!(hdr.value().get_tf_ref_luminance(-1), HDR_REF_LUMINANCE);
    let srgb = default_srgb_image_description();
    let srgb = srgb.pin();
    assert_eq!(srgb.value().get_tf_min_luminance(-1.0), SDR_MIN_LUMINANCE);
    assert_eq!(srgb.value().get_tf_min_luminance(0.5), 0.5);
    assert_eq!(srgb.value().get_tf_max_luminance(400), 400.0);
    assert_eq!(srgb.value().get_tf_ref_luminance(-1), SDR_REF_LUMINANCE);
    let data = ImageDescriptionData {
        transfer_function: TransferFunction::Bt1886,
        ..Default::default()
    };
    assert_eq!(data.get_tf_min_luminance(-1.0), 0.01);
    assert_eq!(data.get_tf_max_luminance(-1), 100.0);
}

#[test]
fn color_management_formatting() {
    let srgb = default_srgb_image_description();
    assert_eq!(
        srgb.pin().value().to_string(),
        "[TF:SRGB, primaries=[r=0.64,0.33 g=0.3,0.6 b=0.15,0.06 w=0.3127,0.329], luminances=[0.2-80(80)]]"
    );
    let powered = ImageDescriptionData {
        transfer_function_power: 2.5,
        ..Default::default()
    };
    assert!(powered.to_string().starts_with("[TF:GAMMA22^2.5, "));
}

#[test]
fn color_management_get_primaries_of_unnamed_zero_primaries() {
    // Unset (all-zero) primaries fall back to the named ones.
    let data = ImageDescriptionData {
        primaries_named: Primaries::DciP3,
        ..Default::default()
    };
    assert_eq!(data.get_primaries(), &color_primaries::DCI_P3);
    let custom = ImageDescriptionData {
        primaries: color_primaries::NTSC,
        ..Default::default()
    };
    assert_eq!(custom.get_primaries(), &color_primaries::NTSC);
    assert_eq!(
        get_primaries(Primaries::Cie1931Xyz),
        &color_primaries::CIE1931_XYZ
    );
    // ICC descriptions never compare equal.
    let mut icc = ImageDescriptionData::default();
    icc.icc.present = true;
    assert!(icc != icc.clone());
}

#[test]
fn color_management_matrices() {
    // sRGB primaries to XYZ: the Y row is the luminance coefficients of BT.709.
    let m = rgb_to_xyz_from_primaries(color_primaries::BT709)
        .expect("invertible")
        .get_matrix();
    assert!(
        (m[3] - 0.2126).abs() < 1e-3
            && (m[4] - 0.7152).abs() < 1e-3
            && (m[5] - 0.0722).abs() < 1e-3
    );
    // Degenerate primaries are not invertible.
    let flat = SpcPrimaries::default();
    assert!(rgb_to_xyz_from_primaries(flat).is_none());
    // Adapting a white point to itself is the identity.
    let id =
        adapt_bradford(color_primaries::BT709.white, color_primaries::BT709.white).get_matrix();
    let expected = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
    for i in 0..9 {
        assert!((id[i] - expected[i]).abs() < 1e-5, "{id:?}");
    }
    // Converting between equal primaries is the identity.
    let p = PrimariesInfo::from_name(Primaries::Srgb);
    let conv = p.pin().convert_matrix(&p);
    for (r, row) in conv.mat().iter().enumerate() {
        for (c, v) in row.iter().enumerate() {
            assert!((v - if r == c { 1.0 } else { 0.0 }).abs() < 1e-9);
        }
    }
}

#[test]
fn color_management_transfer_functions_round_trip() {
    // Every transfer function maps the reference white through sRGB primaries
    // and back to the same encoded value.
    for tf in [
        TransferFunction::Srgb,
        TransferFunction::Gamma22,
        TransferFunction::Gamma28,
        TransferFunction::Bt1886,
        TransferFunction::St240,
        TransferFunction::ExtSrgb,
        TransferFunction::Xvycc,
        TransferFunction::St2084Pq,
        TransferFunction::Hlg,
        TransferFunction::St428,
        TransferFunction::Log100,
        TransferFunction::Log316,
    ] {
        let desc = ImageDescription::from_data(&ImageDescriptionData {
            transfer_function: tf,
            primaries_name_set: true,
            ..Default::default()
        });
        let d = desc.pin();
        let settings = hyperwm_compositor::render::types::CmSettings {
            src_tf_range: hyperwm_compositor::render::types::TfRange {
                min: d.value().get_tf_min_luminance(-1.0),
                max: d.value().get_tf_max_luminance(-1),
            },
            dst_tf_range: hyperwm_compositor::render::types::TfRange {
                min: d.value().get_tf_min_luminance(-1.0),
                max: d.value().get_tf_max_luminance(-1),
            },
            ..Default::default()
        };
        drop(d);
        let input = RgbaColor::new(0.5, 0.25, 0.75, 1.0);
        let out = convert_color(input, &desc, &desc, &settings);
        assert!((out.c.r - 0.5).abs() < 1e-3, "{tf:?} {out:?}");
        assert!((out.c.g - 0.25).abs() < 1e-3, "{tf:?} {out:?}");
        assert!((out.c.b - 0.75).abs() < 1e-3, "{tf:?} {out:?}");

        let rgba = convert_color_rgba(
            &ColorRgba::new(0.5, 0.25, 0.75, 1.0),
            &desc,
            &desc,
            &settings,
        );
        assert!((rgba.r - 0.5).abs() < 1e-3, "{tf:?}");
    }
}

#[test]
fn color_management_from_icc_missing_file() {
    let missing =
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("hyperwm-no-such-profile.icc");
    assert_eq!(
        ImageDescriptionData::from_icc(&missing).err(),
        Some("Invalid file".to_string())
    );
}

#[test]
#[should_panic(expected = "must be rejected earlier")]
fn color_management_unsupported_protocol_primaries_panic() {
    let _ = convert_primaries_from_wp(WpColorManagerV1Primaries(42));
}

// --- math/expression: the muparser language (expected values: muparser
// 2.3's documented operators, functions and constants) ---

#[test]
fn expression_muparser_language() {
    use hyperwm_compositor::helpers::math::expression::{Expression, parse_expression_vec2};

    let mut e = Expression::new();
    e.add_variable("x", 10.0);
    let ok = |e: &mut Expression, s: &str| e.compute(s).unwrap_or_else(|| panic!("{s}"));

    // Power is right associative and binds tighter than the sign.
    assert_eq!(ok(&mut e, "2^3^2"), 512.0);
    assert_eq!(ok(&mut e, "-2^2"), -4.0);
    assert_eq!(ok(&mut e, "2^-1"), 0.5);
    assert_eq!(ok(&mut e, "-x^2"), -100.0);
    assert_eq!(ok(&mut e, "3 - -2"), 5.0);
    assert_eq!(ok(&mut e, "2-+3"), -1.0);
    // Comparisons, logic and the ternary operator.
    assert_eq!(ok(&mut e, "1 < 2"), 1.0);
    assert_eq!(ok(&mut e, "3 != 3"), 0.0);
    assert_eq!(ok(&mut e, "1 || 0 && 0"), 1.0);
    assert_eq!(ok(&mut e, "1 < 2 ? 10 : 20"), 10.0);
    assert_eq!(ok(&mut e, "0 ? 1 : 2 ? 3 : 4"), 3.0);
    // Functions and constants.
    assert_eq!(ok(&mut e, "sqrt(4)"), 2.0);
    assert_eq!(ok(&mut e, "log10(100)"), 2.0);
    assert_eq!(ok(&mut e, "log2(8)"), 3.0);
    assert_eq!(ok(&mut e, "ln(1)"), 0.0);
    assert_eq!(ok(&mut e, "log(1)"), 0.0);
    assert_eq!(ok(&mut e, "sum(1, 2, 3)"), 6.0);
    assert_eq!(ok(&mut e, "avg(1, 2, 3)"), 2.0);
    assert_eq!(ok(&mut e, "min(3, 1, 2)"), 1.0);
    assert_eq!(ok(&mut e, "max(1, 5)"), 5.0);
    assert_eq!(ok(&mut e, "sign(-3)"), -1.0);
    assert_eq!(ok(&mut e, "rint(2.5)"), 3.0);
    assert_eq!(ok(&mut e, "abs(-2)"), 2.0);
    assert_eq!(ok(&mut e, "atan2(1, 1)"), std::f64::consts::FRAC_PI_4);
    assert_eq!(ok(&mut e, "_e"), std::f64::consts::E);
    assert!((ok(&mut e, "_pi") - std::f64::consts::PI).abs() < 1e-11);
    let r = ok(&mut e, "rnd()");
    assert!((0.0..1.0).contains(&r));
    // Numbers as the expression parser reads them, comma-separated results.
    assert_eq!(ok(&mut e, "0x10"), 16.0);
    assert_eq!(ok(&mut e, ".5 + 1."), 1.5);
    assert_eq!(ok(&mut e, "1e+2"), 100.0);
    assert_eq!(ok(&mut e, "1+2, 3+4"), 7.0);
    assert_eq!(ok(&mut e, "\t1 +\n2"), 3.0);
    assert!(ok(&mut e, "1/0").is_infinite());

    // Errors.
    for bad in [
        "--3",
        "1 2",
        "2(3)",
        "(1",
        "1)",
        "()",
        "1,",
        "sin()",
        "sin(1, 2)",
        "sum()",
        "1 ? 2",
        "(1, 2)",
        "1e",
        "1e400",
        "0x",
        "pi",
        "x1",
        "fmod(7, 3)",
        "rnd(1)",
        "1 % 2",
        "!1",
        "x = 5",
        "   ",
    ] {
        assert_eq!(e.compute(bad), None, "{bad:?}");
    }

    // parse_expression_vec2 edge cases.
    assert_eq!(parse_expression_vec2("   ").unwrap().to_string(), "");
    assert!(parse_expression_vec2("   ").unwrap().empty());
    let v = parse_expression_vec2("  a\t  b  ").unwrap();
    assert_eq!((v.x.as_str(), v.y.as_str()), ("a", "b"));
}
