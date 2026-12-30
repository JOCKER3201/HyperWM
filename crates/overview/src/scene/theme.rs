// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell/src/core/theme.rs (the role names the overview reads: `surface_text` = onSurface and the other
//   aliases, `with_alpha`)
//   crates/hyper-shell/src/recents/desk_tile.rs (`tint`: Qt.tint)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// PORT: the colours are computed in the compositor (crates/compositor/src/overview/theme.rs, with hypertk-color, from
// the shell's theme keys (pushed through Host::set_shell_theme, or read leniently from hyper-shell.lua) as the
// shell's theme.rs computes them: docs/OVERVIEW.md section 6) and handed over as a
// `Theme`; this crate only names the roles and combines colours.
//
// Owner (fleet Overview): architect (written in full); unit overview-scene keeps it (a role it needs is appended);
// docs/OVERVIEW.md section 12.

//! Material colour roles and colours.

/// A colour: straight (not premultiplied) sRGB with alpha, each 0 to 1 (HyperTK's `Color`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    /// Fully transparent.
    pub const TRANSPARENT: Color = Color::new(0.0, 0.0, 0.0, 0.0);

    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Color {
        Color { r, g, b, a }
    }

    /// A colour from `0xAARRGGBB`, Material Color Utilities' ARGB integers.
    pub fn from_argb(argb: u32) -> Color {
        let channel = |shift: u32| ((argb >> shift) & 0xff) as f32 / 255.0;
        Color::new(channel(16), channel(8), channel(0), channel(24))
    }

    /// An opaque colour from `0xRRGGBB`.
    pub fn from_rgb(rgb: u32) -> Color {
        Color::from_argb(0xff00_0000 | (rgb & 0x00ff_ffff))
    }

    /// `Theme::with_alpha(c, a)`: the same colour with alpha `a`.
    pub fn with_alpha(self, a: f64) -> Color {
        Color {
            a: a as f32,
            ..self
        }
    }
}

/// `Qt.tint(base, tint)`: `tint` laid over `base` by its alpha.
pub fn tint(base: Color, tint: Color) -> Color {
    let a = tint.a;
    let inv = 1.0 - a;
    Color::new(
        tint.r * a + base.r * inv,
        tint.g * a + base.g * inv,
        tint.b * a + base.b * inv,
        a + inv * base.a,
    )
}

/// The Material 3 roles the overview and the navigation card use (the shell's names in brackets where they differ).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Role {
    Surface,
    SurfaceContainer,
    SurfaceContainerHigh,
    SurfaceContainerHighest,
    Primary,
    /// (`primaryText`)
    OnPrimary,
    PrimaryContainer,
    SecondaryContainer,
    /// (`secondaryContainerText`)
    OnSecondaryContainer,
    TertiaryContainer,
    /// (`tertiaryContainerText`)
    OnTertiaryContainer,
    Outline,
    Error,
    Shadow,
    Scrim,
    /// (`surfaceText`)
    OnSurface,
    /// (`surfaceVariantText`)
    OnSurfaceVariant,
}

impl Role {
    /// Every role, in declaration order (`Theme`'s table order).
    pub const ALL: [Role; 17] = [
        Role::Surface,
        Role::SurfaceContainer,
        Role::SurfaceContainerHigh,
        Role::SurfaceContainerHighest,
        Role::Primary,
        Role::OnPrimary,
        Role::PrimaryContainer,
        Role::SecondaryContainer,
        Role::OnSecondaryContainer,
        Role::TertiaryContainer,
        Role::OnTertiaryContainer,
        Role::Outline,
        Role::Error,
        Role::Shadow,
        Role::Scrim,
        Role::OnSurface,
        Role::OnSurfaceVariant,
    ];

    /// The role's camelCase name as Material Color Utilities and the shell's role table name it (`surfaceContainerHigh`).
    pub fn name(self) -> &'static str {
        match self {
            Role::Surface => "surface",
            Role::SurfaceContainer => "surfaceContainer",
            Role::SurfaceContainerHigh => "surfaceContainerHigh",
            Role::SurfaceContainerHighest => "surfaceContainerHighest",
            Role::Primary => "primary",
            Role::OnPrimary => "onPrimary",
            Role::PrimaryContainer => "primaryContainer",
            Role::SecondaryContainer => "secondaryContainer",
            Role::OnSecondaryContainer => "onSecondaryContainer",
            Role::TertiaryContainer => "tertiaryContainer",
            Role::OnTertiaryContainer => "onTertiaryContainer",
            Role::Outline => "outline",
            Role::Error => "error",
            Role::Shadow => "shadow",
            Role::Scrim => "scrim",
            Role::OnSurface => "onSurface",
            Role::OnSurfaceVariant => "onSurfaceVariant",
        }
    }

    fn index(self) -> usize {
        Role::ALL
            .iter()
            .position(|role| *role == self)
            .expect("every role is in Role::ALL")
    }
}

/// The colours of every role, for the current mode (dark or light), as the compositor computed them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Theme {
    colors: [Color; 17],
}

impl Theme {
    /// A theme from a colour per role (`color(role)` for every role of [`Role::ALL`]).
    pub fn from_fn(mut color: impl FnMut(Role) -> Color) -> Theme {
        let mut colors = [Color::TRANSPARENT; 17];
        for (slot, role) in colors.iter_mut().zip(Role::ALL) {
            *slot = color(role);
        }
        Theme { colors }
    }

    /// The colour of `role`.
    pub fn color(&self, role: Role) -> Color {
        self.colors[role.index()]
    }
}
