// HyperWM (vulkan-core).

//! Opening the Vulkan loader at run time.
//!
//! `libvulkan.so.1` is opened with ash's `loaded` feature (libloading), after
//! [`crate::static_tls::reserve`]. Nothing links against the loader, so a
//! musl build runs with a glibc driver userspace as long as the loader can
//! be opened, and the crate builds without Vulkan development files.
//!
//! The loader is opened once per process and stays loaded: drivers with
//! initial-exec TLS cannot be unloaded safely, and opening the loader again
//! for every context would only repeat the driver search.
//!
//! [`crate::testing::DriverPolicy`] decides whether the loader may be opened
//! at all: never under `Forbidden`, and under `LavapipeOnly` only while the
//! environment restricts the loader to lavapipe and the loader is new enough
//! to honour that restriction.

use std::sync::Mutex;

use crate::error::Error;
use crate::testing::{
    DriverPolicy, driver_policy, environment_selects_lavapipe, loader_honours_lavapipe_selection,
};

/// The file name of the Vulkan loader's ABI (the loader's soname).
pub const LOADER_LIBRARY: &str = "libvulkan.so.1";

/// The loader, once opened.
static ENTRY: Mutex<Option<ash::Entry>> = Mutex::new(None);

/// Why the current driver policy forbids opening the loader, if it does.
fn policy_refusal() -> Option<String> {
    match driver_policy() {
        DriverPolicy::System => None,
        DriverPolicy::Forbidden => {
            Some("the driver policy forbids loading Vulkan (DriverPolicy::Forbidden)".to_owned())
        }
        DriverPolicy::LavapipeOnly if environment_selects_lavapipe() => None,
        DriverPolicy::LavapipeOnly => Some(
            "DriverPolicy::LavapipeOnly is set but VK_DRIVER_FILES does not select lavapipe only \
             (call testing::use_lavapipe)"
                .to_owned(),
        ),
    }
}

/// Opens the system's Vulkan loader.
pub fn load_entry() -> crate::Result<ash::Entry> {
    if let Some(why) = policy_refusal() {
        return Err(Error::Loader(why));
    }
    let mut entry = ENTRY
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(entry) = entry.as_ref() {
        return Ok(entry.clone());
    }
    // Drivers with initial-exec TLS are loaded by the loader during instance
    // creation; the aligned thread-local must be in place before (see
    // `static_tls`).
    crate::static_tls::reserve();
    // SAFETY: opening the loader runs its initialisers, which is the
    // documented way to use Vulkan without linking it; the library stays
    // loaded for the rest of the process (it is never dropped from ENTRY).
    let loaded = unsafe { ash::Entry::load_from(LOADER_LIBRARY) }
        .map_err(|e| Error::Loader(format!("{LOADER_LIBRARY}: {e}")))?;
    if driver_policy() == DriverPolicy::LavapipeOnly {
        // Opening the library loads no driver yet; an instance would. A
        // loader too old for VK_LOADER_LAYERS_DISABLE would load every
        // implicit layer with it, vendor layers that open their own driver
        // among them.
        // SAFETY: plain query of the loader, before any instance exists.
        let version = unsafe { loaded.try_enumerate_instance_version() }
            .ok()
            .flatten()
            .unwrap_or(ash::vk::API_VERSION_1_0);
        if !loader_honours_lavapipe_selection(version) {
            return Err(Error::Loader(format!(
                "the Vulkan loader {}.{}.{} cannot disable implicit layers (VK_LOADER_LAYERS_DISABLE needs 1.3.234), \
                 so it may load other drivers under DriverPolicy::LavapipeOnly",
                ash::vk::api_version_major(version),
                ash::vk::api_version_minor(version),
                ash::vk::api_version_patch(version)
            )));
        }
    }
    *entry = Some(loaded.clone());
    Ok(loaded)
}
