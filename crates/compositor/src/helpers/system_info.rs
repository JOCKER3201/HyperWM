// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Notes:
// - `OutputFormat` is `crate::ipc::s1::s1::OutputFormat` (re-exported here under the name this file's callers use).
// - The GPU information covers the Linux x86 branch (`lspci`); the build flags are those of a release build (`ISDEBUG` follows `debug_assertions`).
// - HyperWM loads no plugins (hyperwm-embed replaces them), so the plugin list is always "unknown: not runtime".
// - The renderer section reports the Vulkan backend (`G_VULKAN`): explicit sync, the device's API version as "Vulkan ver" and FP16; without a backend it is left out.
// - `get_status` and `get_system_info` check that the compositor and its backend exist before they read them; without them the backend is reported as an error or as sessionless.
// - The configuration provider is "lua" (hyperwm.lua, docs/CONFIG.md), the only one.

use std::fs;

use hyperwm_backend::backend::backend::BackendType;
use hyperwm_utils::string::trim;

use crate::compositor::G_COMPOSITOR;
use crate::helpers::misc_functions::{escape_json_strings, exec_and_get};
use crate::version::{
    GIT_BRANCH, GIT_COMMIT_DATE, GIT_COMMIT_HASH, GIT_COMMIT_MESSAGE, GIT_COMMITS, GIT_DIRTY,
    GIT_TAG, HYPERWM_VERSION,
};

/// The output format of the version and status texts.
pub use crate::ipc::s1::s1::OutputFormat;

/// The configuration provider's name.
const CONFIG_PROVIDER: &str = "lua";

/// The version ABI string.
fn api_hash() -> &'static str {
    HYPERWM_VERSION
}

fn trim_trailing_comma(s: &mut String) {
    if s.ends_with(',') {
        s.pop();
    }
}

/// Returns the status.
pub fn get_status(fmt: OutputFormat) -> String {
    let mut backend_type = BackendType::Null;

    if G_COMPOSITOR.valid() {
        let backend = G_COMPOSITOR.pin().backend.get();
        if backend.valid() {
            for i in backend.get_implementations() {
                let t = i.type_();
                if t == BackendType::Null || t == BackendType::Headless {
                    continue;
                }

                backend_type = t;
                break;
            }
        }
    }

    let backend_str = match backend_type {
        BackendType::Drm => "drm",
        BackendType::Wayland => "wayland",
        _ => "error",
    };

    if fmt == OutputFormat::Json {
        return format!(
            r#"
{{
    "configProvider": "{CONFIG_PROVIDER}",
    "backend": "{backend_str}"
}}
"#
        );
    }

    format!(
        r#"
configProvider: {CONFIG_PROVIDER}
backend: {backend_str}
"#
    )
}

/// Returns the version.
pub fn get_version(fmt: OutputFormat) -> String {
    let commit_msg = trim(GIT_COMMIT_MESSAGE).replace('#', " ");

    if fmt == OutputFormat::Normal {
        let mut result = format!("HyperWM {HYPERWM_VERSION}\n");

        result += "\n";
        result += "Version ABI string: ";
        result += api_hash();
        result += "\n";

        if !cfg!(debug_assertions) {
            result += "no flags were set\n";
        } else {
            result += "flags set:\n";
            result += "debug\n";
        }
        result
    } else {
        let mut result = format!(
            r#"{{
    "branch": "{}",
    "commit": "{}",
    "version": "{}",
    "dirty": {},
    "commit_message": "{}",
    "commit_date": "{}",
    "tag": "{}",
    "commits": "{}",
    "abiHash": "{}",
    "flags": ["#,
            GIT_BRANCH,
            GIT_COMMIT_HASH,
            HYPERWM_VERSION,
            if GIT_DIRTY == "dirty" {
                "true"
            } else {
                "false"
            },
            escape_json_strings(&commit_msg),
            GIT_COMMIT_DATE,
            GIT_TAG,
            GIT_COMMITS,
            api_hash()
        );

        if cfg!(debug_assertions) {
            result += "\"debug\",";
        }

        trim_trailing_comma(&mut result);

        result += "]\n}";

        result
    }
}

/// Returns the system info.
pub fn get_system_info() -> String {
    let mut result = get_version(OutputFormat::Normal);

    result += "\n\nSystem Information:\n";

    // SAFETY: `utsname` is plain data; `uname` fills it.
    let mut uname_info: libc::utsname = unsafe { std::mem::zeroed() };
    // SAFETY: the pointer is valid for the call.
    unsafe { libc::uname(&mut uname_info) };
    let field = |f: &[libc::c_char]| {
        let bytes: Vec<u8> = f
            .iter()
            .take_while(|c| **c != 0)
            .map(|c| *c as u8)
            .collect();
        String::from_utf8_lossy(&bytes).into_owned()
    };

    result += &format!("System name: {}\n", field(&uname_info.sysname));
    result += &format!("Node name: {}\n", field(&uname_info.nodename));
    result += &format!("Release: {}\n", field(&uname_info.release));
    result += &format!("Version: {}\n", field(&uname_info.version));
    result += "\n";
    result += "\n";

    let gpuinfo = exec_and_get("lspci -vnn | grep -E '(VGA|Display|3D)'");
    result += &format!("GPU information: \n{gpuinfo}");
    if gpuinfo.contains("NVIDIA") && std::path::Path::new("/proc/driver/nvidia/version").exists() {
        match fs::read("/proc/driver/nvidia/version") {
            Ok(data) => {
                for line in String::from_utf8_lossy(&data).lines() {
                    if !line.contains("NVRM") {
                        continue;
                    }
                    result += line;
                    result += "\n";
                }
            }
            Err(_) => result += "error",
        }
    }
    result += "\n\n";

    match fs::read("/etc/os-release") {
        Ok(data) => result += &format!("os-release: {}\n\n", String::from_utf8_lossy(&data)),
        Err(_) => result += "os-release: error\n\n",
    }

    result += "plugins:\n";
    result += "\tunknown: not runtime\n";

    // The renderer runs on Vulkan (docs/PICTURE.md), so the API version is the Vulkan device's.
    if let Some(vulkan) = crate::render::vulkan::G_VULKAN.try_pin() {
        result += &format!(
            "\nExplicit sync: {}",
            if vulkan.explicit_sync_supported() {
                "supported"
            } else {
                "missing"
            }
        );
        let api = vulkan.context().info().api_version;
        result += &format!(
            "\nVulkan ver: {}.{}",
            hyperwm_vulkan::vk::api_version_major(api),
            hyperwm_vulkan::vk::api_version_minor(api)
        );
        result += &format!(
            "\nFP16: {}",
            if vulkan.fp16_supported() {
                "supported"
            } else {
                "missing"
            }
        );
    }

    if G_COMPOSITOR.valid() {
        let backend = G_COMPOSITOR.pin().backend.get();
        let has_session = backend.valid() && backend.has_session();
        result += &format!(
            "\nBackend: {}",
            if has_session { "drm" } else { "sessionless" }
        );

        result += "\n\nMonitor info:";

        let check = |y: bool| if y { "✔️" } else { "❌" };
        let backend_name = |t: BackendType| match t {
            BackendType::Drm => "drm",
            BackendType::Headless => "headless",
            BackendType::Wayland => "wayland",
            _ => "?",
        };

        for m in crate::state::monitor_state_tracker::IMonitorStateTracker::monitors(
            &*crate::state::monitor_state::monitor_state(),
        ) {
            let output = m.output.get();
            // A monitor without an output (tests) reports no output fields.
            if !output.valid() {
                continue;
            }
            let base = output.output_base();
            let edid = base.parsed_edid.get();
            let output_backend = output.get_backend();
            result += &format!(
                "\n\tPanel {}: {}x{}, {} {} {} {} -> backend {}\n\t\texplicit {}\n\t\tedid:\n\t\t\thdr {}\n\t\t\tchroma {}\n\t\t\tbt2020 {}\n\t\tvrr capable {}\n\t\tnon-desktop {}\n\t\t",
                m.name.get(),
                m.pixel_size.get().x as i32,
                m.pixel_size.get().y as i32,
                base.name.get(),
                base.make.get(),
                base.model.get(),
                base.serial.get(),
                if output_backend.valid() {
                    backend_name(output_backend.type_())
                } else {
                    "?"
                },
                check(base.supports_explicit.get()),
                check(edid.hdr_metadata.is_some()),
                check(edid.chromaticity_coords.is_some()),
                check(edid.supports_bt2020),
                check(base.vrr_capable.get()),
                check(base.non_desktop.get())
            );
        }
    }

    result += "\n\nState:\n";
    result += &get_status(OutputFormat::Normal);

    result += "\n\n";

    result
}
