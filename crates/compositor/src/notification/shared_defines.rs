// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner: runtime.
//
// The icons are a `[[&str; 7]; 3]` table (one row per backend); the Nerd Font and Font Awesome glyphs are written as `\u{..}` escapes (they are private-use code points). The Font Awesome row lists six entries, the seventh is empty.
// `icons_color(icon)` is a function (`ColorRgba` has no const constructor) that returns the colour of an icon.

use hyperwm_config::helpers::color::ColorRgba;

use crate::shared_defs::Icons;

/// The icon backends: Nerd Font glyphs, Font Awesome glyphs or text.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum IconBackend {
    #[default]
    None = 0,
    Nf,
    Fa,
}

/// The icons of each backend, indexed by `[IconBackend as usize][Icons as usize]`.
pub const ICONS_ARRAY: [[&str; 7]; 3] = [
    ["[!]", "[i]", "[Hint]", "[Err]", "[?]", "[ok]", ""],
    [
        "\u{f071}",
        "\u{ea74}",
        "\u{ea61}",
        "\u{ea87}",
        "\u{eb32}",
        "\u{f0e1e}",
        "",
    ],
    [
        "\u{f129}", "\u{f0eb}", "\u{f06a}", "\u{f071}", "\u{f00c}", "", "",
    ],
];

/// The colour of an icon.
pub fn icons_color(icon: Icons) -> ColorRgba {
    match icon {
        Icons::Warning => ColorRgba::new(1.0, (204.0 / 255.0) as f32, (102.0 / 255.0) as f32, 1.0),
        Icons::Info => ColorRgba::new((128.0 / 255.0) as f32, 1.0, 1.0, 1.0),
        Icons::Hint => ColorRgba::new((179.0 / 255.0) as f32, 1.0, (204.0 / 255.0) as f32, 1.0),
        Icons::Error => ColorRgba::new(1.0, (77.0 / 255.0) as f32, (77.0 / 255.0) as f32, 1.0),
        Icons::Confused => ColorRgba::new(1.0, (204.0 / 255.0) as f32, (153.0 / 255.0) as f32, 1.0),
        Icons::Ok => ColorRgba::new((128.0 / 255.0) as f32, 1.0, (128.0 / 255.0) as f32, 1.0),
        Icons::None => ColorRgba::new(0.0, 0.0, 0.0, 1.0),
    }
}
