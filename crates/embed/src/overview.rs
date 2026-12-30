// HyperWM: HyperWM's window overview and gesture
// navigation as the shell sees them (contract 1.3, docs/OVERVIEW.md). The
// overview is drawn by the compositor; the shell styles it and acts on what
// happens in it.

//! The overview and gesture navigation.
//!
//! HyperWM draws the window overview itself (docs/OVERVIEW.md section 13):
//! the desks of an output as rows stacked vertically, each with its live
//! windows as a horizontal row of covers; the navigation swipe from the
//! bottom edge that flies the running desk's windows to their covers; and the
//! controls on the selected window (its menu and close button). It draws no
//! background of its own: it lies over the shell's wallpaper. The shell takes
//! part in three ways:
//!
//! - it styles it per output ([`OutputStyle`], [`crate::Host::set_output_style`])
//!   so that sizes and the frame's corners match the shell's;
//! - it hands over its wallpaper as scene elements with the role
//!   [`crate::scene::ElementRole::Wallpaper`], which stay in the work area
//!   under the overview;
//! - it says when one of its overlays is open on an output
//!   ([`crate::Host::set_shell_overlay`]) and acts on the events
//!   [`crate::Event::Overview`] and [`crate::Event::Navigation`].
//!
//! Going home, where the windows go under the desktop, is [`crate::home`]'s
//! (contract 1.4).
//!
//! The overview's colours follow the shell's theme. Since contract 1.10 the
//! shell hands its theme values over ([`ShellTheme`],
//! [`crate::Host::set_shell_theme`]) after it registers and whenever one of
//! them changes; while a shell is registered, the overview reads no settings
//! file of its own then. Without a shell (the standalone `hyperwm`), or with
//! a shell that never hands them over, HyperWM reads the same keys from the
//! shell's settings file and state file itself.

/// How the shell styles an output, for what HyperWM draws in the shell's
/// look (the overview).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OutputStyle {
    /// Logical pixels per dp on this output: the shell's density (from the
    /// physical size, the scale and its display-size setting). Finite and
    /// above zero.
    pub px_per_dp: f64,
    /// The radius of the shell frame's inner corners around the work area,
    /// in logical pixels; 0 for square corners (no frame). The overview's
    /// dimming layer over the work area has it. Finite and not negative.
    pub frame_radius: f64,
    /// Whether the output is used by touch first: the overview then makes
    /// its chips and Clear all taller and its buttons' hit areas larger.
    pub touch_first: bool,
}

impl OutputStyle {
    /// A style with these values.
    pub fn new(px_per_dp: f64, frame_radius: f64, touch_first: bool) -> OutputStyle {
        OutputStyle {
            px_per_dp,
            frame_radius,
            touch_first,
        }
    }
}

impl Default for OutputStyle {
    /// HyperWM's own style without a shell: one logical pixel per dp, no
    /// frame, pointer first.
    fn default() -> Self {
        OutputStyle::new(1.0, 0.0, false)
    }
}

/// The shell's theme values for the compositor's overview (contract 1.10,
/// [`crate::Host::set_shell_theme`]).
///
/// The fields are the shell's settings of the same names in
/// `hyper-shell.lua` (`wallpaper`, `draw_wallpaper`, `seed_color`,
/// `dark_mode`, `color_scheme`, `theme_source` and `appearance.icon_theme`)
/// and `theme_wallpaper` from the shell's state file, as the shell's
/// evaluator resolved them. The palette's source follows the shell's rule:
/// `theme_source` `accent` takes `seed_color`; `wallpaper` takes
/// `theme_wallpaper`, or `seed_color` while it is empty; `None` (a shell
/// without that setting) takes `wallpaper`.
///
/// Unlike the shell's other structs this one is complete and exhaustive: its
/// fields mirror names that the settings files fix for every component, so
/// the shell builds it with a struct expression (or from [`Default`], which
/// gives the settings' built-in values).
#[derive(Clone, Debug, PartialEq)]
pub struct ShellTheme {
    /// The wallpaper image's path, "" for none.
    pub wallpaper: String,
    /// Whether the shell draws its wallpaper (the overview draws none of its
    /// own either way).
    pub draw_wallpaper: bool,
    /// The colours' seed as `#rrggbb`.
    pub seed_color: String,
    /// The dark theme.
    pub dark_mode: bool,
    /// The colour scheme's type (`scheme-tonal-spot`, `scheme-vibrant`, ...);
    /// an unknown name gives the tonal spot scheme.
    pub color_scheme: String,
    /// Where the colours come from: `wallpaper` or `accent`; `None` for a
    /// shell without that setting.
    pub theme_source: Option<String>,
    /// From the state file: the still image the colours were last taken
    /// from, "" for none.
    pub theme_wallpaper: String,
    /// The icon theme's name (the overview's app icons); "" for the
    /// fallback theme `hicolor`.
    pub icon_theme: String,
}

impl Default for ShellTheme {
    /// The built-in values of the shell's settings: no wallpaper, drawn,
    /// seed `#6750A4`, dark, `scheme-tonal-spot`, colours from the
    /// wallpaper, no image taken yet, icon theme `Adwaita`.
    fn default() -> Self {
        ShellTheme {
            wallpaper: String::new(),
            draw_wallpaper: true,
            seed_color: "#6750A4".to_owned(),
            dark_mode: true,
            color_scheme: "scheme-tonal-spot".to_owned(),
            theme_source: Some("wallpaper".to_owned()),
            theme_wallpaper: String::new(),
            icon_theme: "Adwaita".to_owned(),
        }
    }
}

/// What happened to the overview on an output ([`crate::Event::Overview`]).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OverviewState {
    /// It opened (a swipe settled into it, a key, a gesture binding or the
    /// `overview` dispatcher) and holds the keyboard. The shell closes the
    /// overlays it shows on that output.
    Opened,
    /// It is gone. With `launched` it switched to a desk or a window on the
    /// way out (a tap, Return): the shell leaves its home screen on that
    /// output, as it does when a window is activated.
    Closed {
        /// Whether it closed by launching a desk or a window.
        launched: bool,
    },
}

/// How a navigation swipe from the bottom edge ended
/// ([`crate::Event::Navigation`]).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NavigationOutcome {
    /// Home. Since contract 1.4 HyperWM sends the windows of that output's
    /// workspace under the desktop, or brings them back when they are under
    /// ([`crate::home`], [`crate::Event::Home`]); the shell no longer raises
    /// its home screen over the windows. With one of the shell's overlays open
    /// on that output, home stays as it is and the shell only closes the
    /// overlay.
    Home,
    /// The overview opens, or closes back to the desk when it was open
    /// (HyperWM does both itself).
    Overview,
    /// The previous window (a swipe to the right along the edge; HyperWM
    /// switches).
    Previous,
    /// The next window (a swipe to the left along the edge; HyperWM
    /// switches).
    Next,
}
