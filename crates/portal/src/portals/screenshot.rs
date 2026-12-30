// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit portal; docs/PICTURE.md.
//
// The PPM from grim is read as bytes; a reply too short for its pixel is a failure.
// The random part of the file name comes from a time-seeded generator.

use std::collections::HashMap;

use hyperwm_utils::memory::{Mut, Object, Up, make_unique};
use hyperwm_utils::os::process::Process;
use hyperwm_utils::string::stoi;
use zbus::fdo;
use zbus::zvariant::OwnedObjectPath;

use crate::core::dbus_bridge::Bridge;
use crate::core::portal_manager::G_PORTAL_MANAGER;
use crate::dbus_defines::{
    DbUasv, VariantMap, get, register_portal_interface, unregister_portal_interface, variant,
};
use crate::helpers::environment;
use crate::helpers::misc_functions::{exec_and_get, in_shell_path};
use crate::log;

thread_local! {
    /// The URI of the last screenshot, for the colour picker's fallback.
    static LAST_SCREENSHOT: Mut<String> = const { Mut::new(String::new()) };
}

/// Runs a command like `exec_and_get`, keeping the bytes.
fn exec_and_get_bytes(cmd: &str) -> Vec<u8> {
    let mut proc = Process::new("/bin/sh", ["-c", cmd]);
    environment::apply_to(&mut proc);

    if !proc.run_sync() {
        return b"error".to_vec();
    }

    proc.std_out_bytes().to_vec()
}

fn pick_color_with_picker() -> DbUasv {
    let picker_cmd = "hyperwm-picker --format=rgb --no-fancy";
    let mut rgb_color = exec_and_get(picker_cmd);

    if rgb_color.len() > 12 {
        log!(Err, "hyperwm-picker returned strange output: {}", rgb_color);
        return (1, HashMap::new());
    }

    let mut colors: [u8; 3] = [0, 0, 0];

    for color in colors.iter_mut().take(2) {
        let Some(next) = rgb_color.find(' ') else {
            log!(Err, "hyperwm-picker returned strange output: {}", rgb_color);
            return (1, HashMap::new());
        };

        match stoi(&rgb_color[..next]) {
            Ok(v) => *color = v as u8,
            Err(_) => {
                log!(
                    Err,
                    "Reading RGB values from hyperwm-picker failed. This is likely a string to integer error."
                );
                return (1, HashMap::new());
            }
        }
        rgb_color = rgb_color[next + 1..].to_owned();
    }
    match stoi(&rgb_color) {
        Ok(v) => colors[2] = v as u8,
        Err(_) => {
            log!(
                Err,
                "Reading RGB values from hyperwm-picker failed. This is likely a string to integer error."
            );
            return (1, HashMap::new());
        }
    }

    let [r, g, b] = colors;
    let mut results = VariantMap::new();
    results.insert(
        "color".to_owned(),
        variant((r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0)),
    );

    (0, results)
}

/// Replaces every run of whitespace by one space, on bytes.
fn unify_whitespace(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut in_space = false;
    for &b in input {
        let space = matches!(b, b' ' | b'\t' | b'\n' | b'\x0b' | b'\x0c' | b'\r');
        if space {
            if !in_space {
                out.push(b' ');
            }
            in_space = true;
        } else {
            out.push(b);
            in_space = false;
        }
    }
    out
}

/// Parses grim's 1x1 PPM into a colour in 0..1 (the slurp colour picker's reading).
pub fn parse_ppm_color(output: &[u8]) -> Option<(f64, f64, f64)> {
    // unify whitespace
    let ppm_color = unify_whitespace(output);

    // check if we got a 1x1 PPM Image
    if !ppm_color.starts_with(b"P6 1 1 ") {
        log!(Err, "grim did not return a PPM Image for us.");
        return None;
    }

    // convert it to a rgb value
    let rest = &ppm_color[7..];
    let end = rest.iter().position(|&b| b == b' ').unwrap_or(rest.len());
    let max_val_string = String::from_utf8_lossy(&rest[..end]).into_owned();
    let Ok(max_val) = stoi(&max_val_string) else {
        log!(
            Err,
            "Converting PPM to RGB failed. This is likely a string to integer error."
        );
        return None;
    };
    let max_val = max_val as u32;

    let byte_string = ppm_color.get(11..).unwrap_or(&[]);

    // 1 byte per triplet
    if max_val < 256 {
        if byte_string.len() < 3 {
            log!(
                Err,
                "Converting PPM to RGB failed. This is likely a string to integer error."
            );
            return None;
        }
        let r = byte_string[0] as f64 / (max_val as f64);
        let g = byte_string[1] as f64 / (max_val as f64);
        let b = byte_string[2] as f64 / (max_val as f64);
        Some((r, g, b))
    } else {
        // 2 byte per triplet (MSB first)
        if byte_string.len() < 6 {
            log!(
                Err,
                "Converting PPM to RGB failed. This is likely a string to integer error."
            );
            return None;
        }
        // Each byte is sign-extended (a `char` is signed).
        let c = |i: usize| byte_string[i] as i8 as i32;
        let r = ((c(0) << 8) | c(1)) as f64 / (max_val as f64);
        let g = ((c(2) << 8) | c(3)) as f64 / (max_val as f64);
        let b = ((c(4) << 8) | c(5)) as f64 / (max_val as f64);
        Some((r, g, b))
    }
}

fn pick_slurp() -> DbUasv {
    let pick_color_cmd = "grim -g \"$(slurp -p)\" -t ppm -";
    let ppm_color = exec_and_get_bytes(pick_color_cmd);

    match parse_ppm_color(&ppm_color) {
        Some((r, g, b)) => {
            let mut results = VariantMap::new();
            results.insert("color".to_owned(), variant((r, g, b)));
            (0, results)
        }
        None => (1, HashMap::new()),
    }
}

/// The Screenshot portal.
pub struct ScreenshotPortal {}

impl Object for ScreenshotPortal {
    fn destructor(&self) {
        unregister_portal_interface::<ScreenshotInterface>();
    }
}

/// The D-Bus interface of the Screenshot portal.
struct ScreenshotInterface {
    bridge: Bridge,
}

fn screenshot_portal() -> fdo::Result<hyperwm_utils::memory::Pinned<ScreenshotPortal>> {
    G_PORTAL_MANAGER
        .pin()
        .portals
        .screenshot
        .try_pin()
        .ok_or_else(|| fdo::Error::Failed("the screenshot portal is gone".into()))
}

#[zbus::interface(name = "org.freedesktop.impl.portal.Screenshot")]
impl ScreenshotInterface {
    #[zbus(name = "Screenshot", out_args("response", "results"))]
    async fn screenshot(
        &self,
        handle: OwnedObjectPath,
        app_id: String,
        parent_window: String,
        options: VariantMap,
    ) -> fdo::Result<DbUasv> {
        self.bridge
            .call(move || async move {
                screenshot_portal()?.on_screenshot(handle, app_id, parent_window, options)
            })
            .await
    }

    #[zbus(name = "PickColor", out_args("response", "results"))]
    async fn pick_color(
        &self,
        handle: OwnedObjectPath,
        app_id: String,
        parent_window: String,
        options: VariantMap,
    ) -> fdo::Result<DbUasv> {
        self.bridge
            .call(move || async move {
                Ok(screenshot_portal()?.on_pick_color(handle, app_id, parent_window, options))
            })
            .await
    }

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        2
    }
}

impl ScreenshotPortal {
    /// Creates a new instance.
    pub fn create() -> Up<ScreenshotPortal> {
        let portal = make_unique(ScreenshotPortal {});
        register_portal_interface(ScreenshotInterface {
            bridge: G_PORTAL_MANAGER.pin().bridge(),
        });

        log!(Log, "[screenshot] init successful");
        portal
    }

    /// Handles the screenshot call.
    pub fn on_screenshot(
        &self,
        request_handle: OwnedObjectPath,
        app_id: String,
        _parent_window: String,
        options: VariantMap,
    ) -> fdo::Result<DbUasv> {
        log!(Log, "[screenshot] New screenshot request:");
        log!(Log, "[screenshot]  | {}", request_handle.as_str());
        log!(Log, "[screenshot]  | appid: {}", app_id);

        let is_interactive = match options.get("interactive") {
            Some(v) => get::<bool>(v)? && in_shell_path("slurp"),
            None => false,
        };

        // make screenshot

        let runtime_dir = environment::get_env("XDG_RUNTIME_DIR");

        let screenshot_dir = match runtime_dir {
            Some(dir) => format!("{dir}/hyperwm/"),
            None => "/tmp/hyperwm/".to_owned(),
        };
        let snap_file = format!("hyperwm_screenshot_{:x}.png", rand_31());
        let file_path = format!("{screenshot_dir}{snap_file}");
        let snap_cmd = format!("grim '{file_path}'");
        let snap_interactive_cmd = format!("grim -g \"$(slurp)\" '{file_path}'");

        let mut results = VariantMap::new();
        results.insert("uri".to_owned(), variant(format!("file://{file_path}")));

        let _ = std::fs::remove_file(&file_path);
        if let Err(e) = std::fs::create_dir(&screenshot_dir)
            && e.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(fdo::Error::Failed(format!(
                "filesystem error: cannot create directory {screenshot_dir}: {e}"
            )));
        }

        // remove last screenshot. This could cause issues if the app hasn't read the screenshot back yet, but oh well.
        let last = LAST_SCREENSHOT.with(|l| l.get());
        if !last.is_empty() {
            let _ = std::fs::remove_file(&last);
        }
        LAST_SCREENSHOT.with(|l| l.set(file_path.clone()));

        if is_interactive {
            exec_and_get(&snap_interactive_cmd);
        } else {
            exec_and_get(&snap_cmd);
        }

        let response_code = if std::path::Path::new(&file_path).exists() {
            0
        } else {
            1
        };

        Ok((response_code, results))
    }

    /// Handles the pick color call.
    pub fn on_pick_color(
        &self,
        request_handle: OwnedObjectPath,
        app_id: String,
        _parent_window: String,
        _options: VariantMap,
    ) -> DbUasv {
        log!(Log, "[screenshot] New PickColor request:");
        log!(Log, "[screenshot]  | {}", request_handle.as_str());
        log!(Log, "[screenshot]  | appid: {}", app_id);

        let picker_installed = in_shell_path("hyperwm-picker");
        let slurp_installed = in_shell_path("slurp");

        if !slurp_installed && !picker_installed {
            log!(
                Err,
                "Neither slurp nor hyperwm-picker found. We can't pick colors."
            );
            return (1, HashMap::new());
        }

        // use hyperwm-picker if installed, slurp as fallback
        if picker_installed {
            pick_color_with_picker()
        } else {
            pick_slurp()
        }
    }
}

/// A pseudo-random value in 0..2^31 mixed from the current time.
fn rand_31() -> u32 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let mut x = now.as_secs() ^ (now.subsec_nanos() as u64).rotate_left(32) ^ 0x9E37_79B9_7F4A_7C15;
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
    x ^= x >> 33;
    (x & 0x7fff_ffff) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ppm_with_one_byte_samples() {
        let (r, g, b) = parse_ppm_color(b"P6\n1 1\n255\n\x10\x80\xff").unwrap();
        assert!((r - 16.0 / 255.0).abs() < 1e-9);
        assert!((g - 128.0 / 255.0).abs() < 1e-9);
        assert!((b - 1.0).abs() < 1e-9);
    }

    #[test]
    fn ppm_with_two_byte_samples_sign_extends_like_char() {
        // A 3-digit maxval keeps the samples at offset 11: (1 << 8) | 44 = 300,
        // (0 << 8) | 0x96 sign-extends to -106, 0xff 0xff to -1.
        let (r, g, b) = parse_ppm_color(b"P6 1 1 300 \x01\x2c\x00\x96\xff\xff").unwrap();
        assert!((r - 1.0).abs() < 1e-9);
        assert!((g + 106.0 / 300.0).abs() < 1e-9);
        assert!((b + 1.0 / 300.0).abs() < 1e-9);
    }

    #[test]
    fn ppm_samples_start_at_offset_eleven() {
        // A 5-digit maxval shifts the samples; the reader still starts at offset 11
        // (its last digit and the space here): (0x35 << 8) | 0x20.
        let (r, _, _) = parse_ppm_color(b"P6 1 1 65535 \x01\x02\x00\x00\x00\x00").unwrap();
        assert!((r - 13600.0 / 65535.0).abs() < 1e-9);
    }

    #[test]
    fn non_ppm_is_rejected() {
        assert!(parse_ppm_color(b"P3 1 1 255 0 0 0").is_none());
        assert!(parse_ppm_color(b"P6 1 1 255 ").is_none());
    }

    #[test]
    fn whitespace_runs_become_one_space() {
        assert_eq!(unify_whitespace(b"a \t\n b\r\nc"), b"a b c");
    }
}
