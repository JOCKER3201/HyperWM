// The substitute for xcb-errors (`xcb_errors_get_name_for_major_code`,
// `xcb_errors_get_name_for_minor_code`, `xcb_errors_get_name_for_error`) that the
// window manager's error handler uses, on the names x11rb attaches to a parsed
// `X11Error`.

//! Names of failed requests and of X errors.

use x11rb::x11_utils::X11Error;

/// The names the window manager's error handler logs for one error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ErrorNames {
    /// The request (major code) name, or the extension's name for an
    /// extension request whose minor code has no name.
    pub major: String,
    /// The request's name inside its extension (minor code), if any.
    pub minor: Option<String>,
    /// The error's name.
    pub error: String,
    /// The extension that defines the error, if any.
    pub extension: Option<String>,
}

/// The names of `e`: x11rb resolves the request through the connection's
/// extension table (`request_name`, `extension_name`) and the error code
/// through its error kinds.
pub fn names_for_error(e: &X11Error) -> ErrorNames {
    let kind = format!("{:?}", e.error_kind);
    let (extension, error) = match kind.split_once('(') {
        // ErrorKind::Unknown(code)
        _ if kind.starts_with("Unknown") => (None, format!("Unknown ({})", e.error_code)),
        Some((name, _)) => (None, name.to_string()),
        None => split_extension_prefix(&kind),
    };

    let (major, minor) = match (&e.extension_name, e.request_name) {
        (Some(ext), Some(req)) => (ext.clone(), Some(req.to_string())),
        (Some(ext), None) => (ext.clone(), None),
        (None, Some(req)) => (req.to_string(), None),
        (None, None) => (format!("Unknown ({})", e.major_opcode), None),
    };

    ErrorNames {
        major,
        minor,
        error,
        extension,
    }
}

/// Splits x11rb's error kind names of extensions (`RenderPictFormat`,
/// `XfixesBadRegion`, ...) into the extension and the error.
fn split_extension_prefix(kind: &str) -> (Option<String>, String) {
    for ext in [
        "Composite",
        "Damage",
        "Glx",
        "Present",
        "Randr",
        "Record",
        "Render",
        "Res",
        "Shm",
        "Sync",
        "Xfixes",
        "Xinput",
        "Xkb",
        "Xprint",
        "Xv",
    ] {
        if let Some(rest) = kind.strip_prefix(ext)
            && rest.starts_with(|c: char| c.is_ascii_uppercase())
        {
            return (Some(ext.to_string()), rest.to_string());
        }
    }
    (None, kind.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use x11rb::protocol::ErrorKind;

    fn error(kind: ErrorKind, code: u8, major: u8, req: Option<&'static str>) -> X11Error {
        X11Error {
            error_kind: kind,
            error_code: code,
            sequence: 7,
            bad_value: 0x1234,
            minor_opcode: 0,
            major_opcode: major,
            extension_name: None,
            request_name: req,
        }
    }

    #[test]
    fn core_errors_name_the_request_and_the_error() {
        // X protocol: BadWindow is error 3, ChangeProperty is request 18.
        let names = names_for_error(&error(ErrorKind::Window, 3, 18, Some("ChangeProperty")));
        assert_eq!(names.major, "ChangeProperty");
        assert_eq!(names.minor, None);
        assert_eq!(names.error, "Window");
        assert_eq!(names.extension, None);
    }

    #[test]
    fn extension_errors_name_the_extension() {
        let mut e = error(ErrorKind::RenderPictFormat, 140, 139, Some("CreatePicture"));
        e.extension_name = Some("RENDER".to_string());
        let names = names_for_error(&e);
        assert_eq!(names.major, "RENDER");
        assert_eq!(names.minor.as_deref(), Some("CreatePicture"));
        assert_eq!(names.error, "PictFormat");
        assert_eq!(names.extension.as_deref(), Some("Render"));
    }

    #[test]
    fn unknown_errors_keep_their_codes() {
        let names = names_for_error(&error(ErrorKind::Unknown(200), 200, 250, None));
        assert_eq!(names.major, "Unknown (250)");
        assert_eq!(names.error, "Unknown (200)");
    }
}
