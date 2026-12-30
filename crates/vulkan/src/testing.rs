// HyperWM (vulkan-core).

//! Vulkan in tests: Mesa's lavapipe only, selected before any instance
//! exists, so that a test run never loads a hardware driver (the NVIDIA
//! driver above all).
//!
//! Test targets that create a Vulkan context are `harness = false` and call
//! [`use_lavapipe`] first in `main`; when lavapipe is missing each case
//! prints `skipped: lavapipe not installed` and passes. Tests that need a
//! real GPU are `#[ignore = "real GPU: <what>"]` and run only when
//! `HYPERWM_TEST_REAL_GPU=1`.
//!
//! A `main` of such a target looks like this:
//!
//! ```no_run
//! use hyperwm_vulkan::testing;
//!
//! fn renders_something() {
//!     if !testing::lavapipe_or_skip() {
//!         return;
//!     }
//!     // ... create a Context and test ...
//! }
//!
//! fn main() {
//!     // SAFETY: first statement of main, no other thread exists yet.
//!     unsafe { testing::use_lavapipe() };
//!     testing::run_cases(&[("renders_something", &renders_something)]);
//! }
//! ```

use std::io::Write;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};

/// Which Vulkan drivers (and, for hyperwm-backend, which GBM library) this
/// process may load. Process-wide; tests set it before any Vulkan or GBM
/// code runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DriverPolicy {
    /// Production: the system loader with every installed driver, and the system libgbm.
    #[default]
    System,
    /// Tests in `harness = false` targets after [`use_lavapipe`]: the loader
    /// sees only lavapipe; libgbm is never opened.
    LavapipeOnly,
    /// Ordinary (libtest) tests: [`crate::loader::load_entry`] fails and
    /// libgbm is never opened, so code that would reach a driver degrades as
    /// on a system without Vulkan.
    Forbidden,
}

impl DriverPolicy {
    const fn to_raw(self) -> u8 {
        match self {
            DriverPolicy::System => 0,
            DriverPolicy::LavapipeOnly => 1,
            DriverPolicy::Forbidden => 2,
        }
    }

    fn from_raw(raw: u8) -> DriverPolicy {
        match raw {
            1 => DriverPolicy::LavapipeOnly,
            2 => DriverPolicy::Forbidden,
            _ => DriverPolicy::System,
        }
    }
}

/// The process-wide policy, stored as [`DriverPolicy::to_raw`]. This
/// crate's own unit tests (libtest, no `main` to call [`use_lavapipe`]
/// from) start under [`DriverPolicy::Forbidden`], so none of them can reach a
/// driver even by mistake.
static POLICY: AtomicU8 = AtomicU8::new(if cfg!(test) {
    DriverPolicy::Forbidden.to_raw()
} else {
    DriverPolicy::System.to_raw()
});

/// The environment variable that overrides the lavapipe ICD file.
pub const ICD_OVERRIDE_VARIABLE: &str = "HYPERWM_TEST_VK_ICD";

/// The environment variable that enables real-GPU tests (value `1`).
pub const REAL_GPU_VARIABLE: &str = "HYPERWM_TEST_REAL_GPU";

/// The directories searched for the lavapipe ICD, in order.
pub const ICD_DIRECTORIES: [&str; 3] = [
    "/usr/share/vulkan/icd.d",
    "/usr/local/share/vulkan/icd.d",
    "/etc/vulkan/icd.d",
];

/// Variables that make the Vulkan loader add drivers or force layers on top
/// of `VK_DRIVER_FILES`; [`use_lavapipe`] removes them. `VK_LOADER_LAYERS_ALLOW`
/// exempts layers from `VK_LOADER_LAYERS_DISABLE`, so it would let implicit
/// layers back in.
const LOADER_VARIABLES_TO_CLEAR: [&str; 7] = [
    "VK_ADD_DRIVER_FILES",
    "VK_LOADER_DRIVERS_SELECT",
    "VK_LOADER_DRIVERS_DISABLE",
    "VK_INSTANCE_LAYERS",
    "VK_LOADER_LAYERS_ENABLE",
    "VK_LOADER_LAYERS_ALLOW",
    "VK_ADD_IMPLICIT_LAYER_PATH",
];

/// Sets the process-wide driver policy.
pub fn set_driver_policy(policy: DriverPolicy) {
    POLICY.store(policy.to_raw(), Ordering::SeqCst);
}

/// The process-wide driver policy.
pub fn driver_policy() -> DriverPolicy {
    DriverPolicy::from_raw(POLICY.load(Ordering::SeqCst))
}

/// Whether a file name is one of lavapipe's ICD manifests (`lvp_icd*.json`).
pub fn is_lavapipe_icd_name(name: &str) -> bool {
    name.starts_with("lvp_icd") && name.ends_with(".json")
}

/// The first lavapipe ICD manifest (`lvp_icd*.json`, by name) in the first
/// of `dirs` that has one.
pub fn find_lavapipe_icd(dirs: &[&Path]) -> Option<PathBuf> {
    dirs.iter().find_map(|dir| {
        let entries = std::fs::read_dir(dir).ok()?;
        let mut found: Vec<PathBuf> = entries
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(is_lavapipe_icd_name)
            })
            .filter(|path| path.is_file())
            .collect();
        found.sort();
        found.into_iter().next()
    })
}

/// The lavapipe ICD file: `$HYPERWM_TEST_VK_ICD`, else the first
/// `lvp_icd*.json` in `/usr/share/vulkan/icd.d`, `/usr/local/share/vulkan/icd.d`
/// or `/etc/vulkan/icd.d`.
pub fn lavapipe_icd() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os(ICD_OVERRIDE_VARIABLE).map(PathBuf::from)
        && path.is_file()
    {
        return Some(path);
    }
    let dirs: Vec<&Path> = ICD_DIRECTORIES.iter().map(Path::new).collect();
    find_lavapipe_icd(&dirs)
}

/// Points this process's Vulkan loader at lavapipe only
/// (`VK_DRIVER_FILES`, implicit layers disabled) and sets
/// [`DriverPolicy::LavapipeOnly`]. Returns `false` when lavapipe is not
/// installed; the policy is then [`DriverPolicy::Forbidden`].
///
/// Besides `VK_DRIVER_FILES` (and its older name `VK_ICD_FILENAMES`), it
/// sets `VK_LOADER_LAYERS_DISABLE=~implicit~`, so that no implicit layer
/// (some of which load a vendor driver themselves) is loaded, and removes
/// the variables that would add drivers or force layers.
///
/// # Safety
///
/// Changes the environment: call it from `main` of a `harness = false` test
/// before any other thread exists.
pub unsafe fn use_lavapipe() -> bool {
    let Some(icd) = lavapipe_icd() else {
        set_driver_policy(DriverPolicy::Forbidden);
        return false;
    };
    // SAFETY: the caller guarantees that no other thread exists, so nothing
    // reads the environment concurrently.
    unsafe {
        std::env::set_var("VK_DRIVER_FILES", &icd);
        std::env::set_var("VK_ICD_FILENAMES", &icd);
        std::env::set_var("VK_LOADER_LAYERS_DISABLE", DISABLE_IMPLICIT_LAYERS);
        for name in LOADER_VARIABLES_TO_CLEAR {
            std::env::remove_var(name);
        }
    }
    set_driver_policy(DriverPolicy::LavapipeOnly);
    true
}

/// The value of `VK_LOADER_LAYERS_DISABLE` that disables every implicit layer.
pub const DISABLE_IMPLICIT_LAYERS: &str = "~implicit~";

/// The first loader version that knows `VK_LOADER_LAYERS_DISABLE` (and
/// `VK_LOADER_DRIVERS_SELECT`/`_DISABLE`): Vulkan-Loader 1.3.234. An older
/// loader ignores the variable and loads every implicit layer, among them
/// vendor layers that open their hardware driver (the NVIDIA driver's
/// `nvidia_layers.json` is one).
pub const MIN_LOADER_VERSION: u32 = ash::vk::make_api_version(0, 1, 3, 234);

/// Whether a loader of this version (`vkEnumerateInstanceVersion`, which
/// reports the loader's own patch level) honours what [`use_lavapipe`]
/// sets. [`crate::loader::load_entry`] refuses an older loader under
/// [`DriverPolicy::LavapipeOnly`].
pub fn loader_honours_lavapipe_selection(loader_version: u32) -> bool {
    loader_version >= MIN_LOADER_VERSION
}

/// Whether a driver list (`VK_DRIVER_FILES` or `VK_ICD_FILENAMES`, `:`
/// separated) names lavapipe manifests only.
fn lists_lavapipe_only(files: &str) -> bool {
    !files.is_empty()
        && files.split(':').all(|file| {
            Path::new(file)
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(is_lavapipe_icd_name)
        })
}

/// [`environment_selects_lavapipe`] for an environment given by `var`.
pub fn environment_selects_lavapipe_in(var: &dyn Fn(&str) -> Option<std::ffi::OsString>) -> bool {
    let text = |name: &str| var(name).map(|value| value.to_string_lossy().into_owned());
    // VK_DRIVER_FILES (loader 1.3.207 and later) wins over VK_ICD_FILENAMES;
    // an older loader reads only VK_ICD_FILENAMES, so both must name lavapipe.
    let drivers = text("VK_DRIVER_FILES").is_some_and(|files| lists_lavapipe_only(&files));
    let legacy = text("VK_ICD_FILENAMES").is_none_or(|files| lists_lavapipe_only(&files));
    let layers_disabled = text("VK_LOADER_LAYERS_DISABLE").is_some_and(|filters| {
        filters
            .split(',')
            .any(|filter| filter.trim() == DISABLE_IMPLICIT_LAYERS)
    });
    drivers
        && legacy
        && layers_disabled
        && LOADER_VARIABLES_TO_CLEAR
            .iter()
            .all(|name| var(name).is_none())
}

/// Whether the environment points the loader at lavapipe only (what
/// [`use_lavapipe`] sets): `VK_DRIVER_FILES` (and `VK_ICD_FILENAMES`, if
/// set) name lavapipe manifests only, `VK_LOADER_LAYERS_DISABLE` disables
/// the implicit layers, and none of the variables that add drivers or
/// layers is set. [`crate::loader::load_entry`] refuses to open the loader
/// under [`DriverPolicy::LavapipeOnly`] when this is false.
pub fn environment_selects_lavapipe() -> bool {
    environment_selects_lavapipe_in(&|name| std::env::var_os(name))
}

/// For the cases of a `harness = false` target: `true` when lavapipe was
/// selected by [`use_lavapipe`]; otherwise prints
/// `skipped: lavapipe not installed` and returns `false` (the case returns
/// and passes).
pub fn lavapipe_or_skip() -> bool {
    if driver_policy() == DriverPolicy::LavapipeOnly {
        return true;
    }
    skip("lavapipe not installed");
    false
}

/// Prints `skipped: <reason>` (an extension lavapipe lacks, a missing
/// tool), the form every skipped Vulkan test uses.
pub fn skip(reason: &str) {
    println!("skipped: {reason}");
}

/// Whether tests that need a real GPU may run (`HYPERWM_TEST_REAL_GPU=1`).
/// Such a test calls [`isolate_caches`] with a directory under its
/// `CARGO_TARGET_TMPDIR` before any Vulkan code runs.
pub fn real_gpu_allowed() -> bool {
    std::env::var_os(REAL_GPU_VARIABLE).is_some_and(|value| value == "1")
}

/// The variables [`isolate_caches`] sets, each with the directory below its
/// argument it points to: hyperwm's persistent pipeline cache
/// (`$XDG_CACHE_HOME/hyperwm`, see
/// [`crate::pipeline_cache::default_pipeline_cache_path`]; the XDG cache of
/// every other library too), Mesa's shader cache and the NVIDIA driver's
/// shader disk cache.
pub const CACHE_VARIABLES: [(&str, &str); 3] = [
    ("XDG_CACHE_HOME", "xdg-cache"),
    ("MESA_SHADER_CACHE_DIR", "mesa-shader-cache"),
    ("__GL_SHADER_DISK_CACHE_PATH", "nvidia-shader-cache"),
];

/// Keeps every cache a real-GPU test would write out of the real home:
/// points the [`CACHE_VARIABLES`] at directories below `dir` (created here)
/// before any Vulkan code runs. Under [`DriverPolicy::System`],
/// [`crate::Context::for_drm_node`] writes its pipeline cache below
/// `$XDG_CACHE_HOME`, and hardware drivers keep shader caches in the home
/// directory unless told otherwise.
///
/// Only the first call in a process changes the environment; later calls
/// (other tests of the same target, possibly with another `dir`) wait until
/// it has finished and change nothing, so every caller continues with the
/// same isolated caches.
///
/// # Safety
///
/// Changes the environment, like [`use_lavapipe`]: no other thread may read
/// or write the environment while the first call runs. In a libtest target
/// that holds when every test that may run calls it as its first statement,
/// before any code that reads the environment (the internal `Once` makes
/// the other tests wait for the first call).
///
/// # Panics
///
/// When a cache directory cannot be created.
pub unsafe fn isolate_caches(dir: &Path) {
    static ISOLATED: std::sync::Once = std::sync::Once::new();
    ISOLATED.call_once(|| {
        for (variable, subdirectory) in CACHE_VARIABLES {
            let path = dir.join(subdirectory);
            if let Err(error) = std::fs::create_dir_all(&path) {
                panic!(
                    "cannot create the test cache directory {}: {error}",
                    path.display()
                );
            }
            // SAFETY: the caller guarantees that no other thread reads or
            // writes the environment during the first call.
            unsafe { std::env::set_var(variable, &path) };
        }
    });
}

/// Runs the cases, writing the libtest-like report to `out`; returns the
/// names of the cases that panicked.
pub fn run_cases_to(out: &mut dyn Write, cases: &[(&str, &dyn Fn())]) -> Vec<String> {
    let _ = writeln!(out, "\nrunning {} tests", cases.len());
    let mut failed = Vec::new();
    for (name, case) in cases {
        let _ = writeln!(out, "test {name} ...");
        let _ = out.flush();
        let result = catch_unwind(AssertUnwindSafe(case));
        match result {
            Ok(()) => {
                let _ = writeln!(out, "test {name} ... ok");
            }
            Err(_) => {
                let _ = writeln!(out, "test {name} ... FAILED");
                failed.push((*name).to_owned());
            }
        }
    }
    let passed = cases.len() - failed.len();
    if failed.is_empty() {
        let _ = writeln!(out, "\ntest result: ok. {passed} passed; 0 failed\n");
    } else {
        let _ = writeln!(out, "\nfailures:");
        for name in &failed {
            let _ = writeln!(out, "    {name}");
        }
        let _ = writeln!(
            out,
            "\ntest result: FAILED. {passed} passed; {} failed\n",
            failed.len()
        );
    }
    let _ = out.flush();
    failed
}

/// Runs named test cases one after another (the body of a `harness = false`
/// `main`): prints `test <name> ... ok` per case and exits non-zero after a
/// panicking case, as libtest does.
///
/// A case filter given on the command line (`cargo test --test core -- <filter>`)
/// selects the cases whose name contains it, as libtest does; libtest flags
/// (`--nocapture`, `--test-threads`, ...) are ignored.
pub fn run_cases(cases: &[(&str, &dyn Fn())]) {
    let filters: Vec<String> = std::env::args()
        .skip(1)
        .filter(|arg| !arg.starts_with('-'))
        .collect();
    let selected: Vec<(&str, &dyn Fn())> = cases
        .iter()
        .filter(|(name, _)| {
            filters.is_empty() || filters.iter().any(|filter| name.contains(filter.as_str()))
        })
        .map(|(name, case)| (*name, *case))
        .collect();
    let failed = run_cases_to(&mut std::io::stdout(), &selected);
    if !failed.is_empty() {
        std::process::exit(101);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_round_trips_through_its_raw_value() {
        for policy in [
            DriverPolicy::System,
            DriverPolicy::LavapipeOnly,
            DriverPolicy::Forbidden,
        ] {
            assert_eq!(DriverPolicy::from_raw(policy.to_raw()), policy);
        }
        assert_eq!(DriverPolicy::default(), DriverPolicy::System);
    }

    /// This crate's unit tests cannot open the loader: they start under
    /// `Forbidden` (no `main` selects lavapipe for them).
    #[test]
    fn unit_tests_start_without_drivers() {
        assert_eq!(driver_policy(), DriverPolicy::Forbidden);
        assert!(crate::loader::load_entry().is_err());
    }

    /// What `use_lavapipe` sets is accepted; any variable that lets the
    /// loader see another driver or an implicit layer is not.
    #[test]
    fn lavapipe_selection_needs_every_safeguard() {
        use std::collections::HashMap;
        use std::ffi::OsString;
        const ICD: &str = "/usr/share/vulkan/icd.d/lvp_icd.x86_64.json";
        let selected: HashMap<&str, &str> = [
            ("VK_DRIVER_FILES", ICD),
            ("VK_ICD_FILENAMES", ICD),
            ("VK_LOADER_LAYERS_DISABLE", DISABLE_IMPLICIT_LAYERS),
        ]
        .into();
        let check = |env: &HashMap<&str, &str>| {
            environment_selects_lavapipe_in(&|name| env.get(name).map(OsString::from))
        };
        assert!(check(&selected));

        let mut without_legacy = selected.clone();
        without_legacy.remove("VK_ICD_FILENAMES");
        assert!(check(&without_legacy), "VK_ICD_FILENAMES may be unset");
        let mut filters = selected.clone();
        filters.insert("VK_LOADER_LAYERS_DISABLE", "*validation*, ~implicit~");
        assert!(check(&filters), "other filters next to ~implicit~");

        let changed = |name: &'static str, value: Option<&'static str>| {
            let mut env = selected.clone();
            match value {
                Some(value) => env.insert(name, value),
                None => env.remove(name),
            };
            env
        };
        assert!(!check(&changed("VK_DRIVER_FILES", None)), "no driver list");
        assert!(
            !check(&changed("VK_DRIVER_FILES", Some(""))),
            "an empty driver list"
        );
        assert!(
            !check(&changed(
                "VK_DRIVER_FILES",
                Some("/usr/share/vulkan/icd.d/nvidia_icd.json")
            )),
            "another driver"
        );
        assert!(
            !check(&changed(
                "VK_DRIVER_FILES",
                Some("/usr/share/vulkan/icd.d/lvp_icd.x86_64.json:/x/radeon_icd.x86_64.json")
            )),
            "lavapipe and another driver"
        );
        assert!(
            !check(&changed("VK_ICD_FILENAMES", Some("/x/nvidia_icd.json"))),
            "an older loader would read VK_ICD_FILENAMES"
        );
        assert!(
            !check(&changed("VK_LOADER_LAYERS_DISABLE", None)),
            "implicit layers enabled"
        );
        assert!(
            !check(&changed("VK_LOADER_LAYERS_DISABLE", Some("*validation*"))),
            "implicit layers not disabled"
        );
        for name in LOADER_VARIABLES_TO_CLEAR {
            assert!(!check(&changed(name, Some("anything"))), "{name} is set");
        }
    }

    /// VK_LOADER_LAYERS_DISABLE exists since Vulkan-Loader 1.3.234.
    #[test]
    fn older_loaders_cannot_disable_implicit_layers() {
        use ash::vk::make_api_version;
        assert!(loader_honours_lavapipe_selection(make_api_version(
            0, 1, 3, 234
        )));
        assert!(loader_honours_lavapipe_selection(make_api_version(
            0, 1, 4, 0
        )));
        assert!(!loader_honours_lavapipe_selection(make_api_version(
            0, 1, 3, 233
        )));
        assert!(!loader_honours_lavapipe_selection(make_api_version(
            0, 1, 2, 300
        )));
    }

    #[test]
    fn lavapipe_icd_names() {
        assert!(is_lavapipe_icd_name("lvp_icd.x86_64.json"));
        assert!(is_lavapipe_icd_name("lvp_icd.json"));
        assert!(!is_lavapipe_icd_name("nvidia_icd.json"));
        assert!(!is_lavapipe_icd_name("radeon_icd.x86_64.json"));
        assert!(!is_lavapipe_icd_name("lvp_icd.x86_64.json.bak"));
    }

    #[test]
    fn run_cases_reports_like_libtest() {
        let mut out = Vec::new();
        let ok = || {};
        let failing = || panic!("expected failure of a test case");
        let failed = run_cases_to(
            &mut out,
            &[("first", &ok), ("second", &failing), ("third", &ok)],
        );
        assert_eq!(failed, vec!["second".to_owned()]);
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("running 3 tests"));
        assert!(text.contains("test first ... ok"));
        assert!(text.contains("test second ... FAILED"));
        assert!(text.contains("test third ... ok"));
        assert!(text.contains("test result: FAILED. 2 passed; 1 failed"));

        let mut out = Vec::new();
        assert!(run_cases_to(&mut out, &[("only", &ok)]).is_empty());
        assert!(
            String::from_utf8(out)
                .unwrap()
                .contains("test result: ok. 1 passed; 0 failed")
        );
    }
}
