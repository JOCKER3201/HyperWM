// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell/src/navigation/navigation_window.rs (the card's items: 56 dp high, radius half,
//   `surface_container_high`, a border of max(1, dp(1)) in `primary` at 0.25, a shadow in `shadow` at 0.25 offset
//   2 dp, a 24 dp icon in `primary` (`surface_text` at 0.6 for nothing), a 16 dp MEDIUM label; its place, opacity,
//   scale and exit)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// PORT: the card is drawn by the compositor over everything on its output (the compositor's pass element draws these
// primitives above the overlay layer), where the shell's navigation window was an overlay layer surface.
// The shell's window was anchored to the output's bottom edge with the card placed from the window's bottom
// (`card_y` of the window's height); the window's height cancels out, so the card is placed with the output's height
// and output-local coordinates. The card's shadow is a plain rectangle, as the shell's.
//
// Owner (fleet Overview): unit overview-scene; docs/OVERVIEW.md section 12. The architect wrote the signatures.

//! The navigation card's primitives.

use hypertk_gestures::NavigationOutcome;

use crate::geometry::{Point, Rect};
use crate::js;
use crate::navigation::card::{card_x, card_y, icon_of, label_of};
use crate::overviews::Overviews;
use crate::scene::build::control_radius;
use crate::scene::build::{Out, SceneContext};
use crate::scene::chrome::centred;
use crate::scene::text::{FontWeight, TextStyle};
use crate::scene::theme::Role;
use crate::scene::{Group, Primitive, Transform};

impl Overviews {
    /// The navigation card on `output` (output-local, drawn over everything), `None` while it does not show there.
    pub fn card_scene(&self, output: &str, cx: &SceneContext) -> Option<Vec<Primitive>> {
        let card = &self.navigation.card;
        if !card.shown || card.output != output {
            return None;
        }
        let overview = self.outputs.get(output)?;
        let profile = &overview.profile;
        let dp = |value: f64| profile.dp(value);
        let mut out = Out::new(cx);

        // The row: the icon, 8 dp, the label (when there is one); centred in the card.
        let glyph = dp(24.0);
        let label = label_of(card.target);
        let style = TextStyle {
            pixel_size: js::pixel_size(dp(16.0)),
            weight: FontWeight::Medium,
        };
        let metrics = cx.text.measure(label, &style);
        let spacing = dp(8.0);
        let (row_width, row_height) = if label.is_empty() {
            (glyph, glyph)
        } else {
            (glyph + spacing + metrics.width, glyph.max(metrics.height))
        };
        let height = dp(56.0);
        let width = dp(72.0).max(row_width + dp(40.0));

        // Placed above the finger, clamped to the output, rising to the overview point; leaving the way it went.
        let x = card_x(profile.screen.width, width, card.finger_x, dp(16.0))
            + card.exit_x * card.exit * dp(96.0);
        let y = card_y(
            profile.screen.height,
            card.band,
            height,
            dp(24.0),
            card.up,
            card.overview_distance,
        ) + card.exit_y * card.exit * dp(64.0);
        let opacity = card.opacity();
        if opacity <= 0.0 {
            return Some(Vec::new());
        }
        out.push(Group {
            transform: Transform::translate(x, y).then(Transform::scale_about(
                Point::new(width / 2.0, height / 2.0),
                card.scale,
            )),
            opacity,
            clip: None,
        });
        // The card's corners follow the one rounding setting, as every rounded shape of the overview does.
        let whole = Rect::new(0.0, 0.0, width, height);
        let radius = control_radius(overview.window_radius, whole);
        // Material's level 2 shadow, softly under the card.
        let shadow = Rect::new(0.0, dp(2.0), width, height - dp(2.0) + dp(3.0));
        out.fill(
            shadow,
            control_radius(overview.window_radius, shadow),
            out.color(Role::Shadow).with_alpha(0.25),
        );
        out.fill(whole, radius, out.color(Role::SurfaceContainerHigh));
        out.border(
            whole,
            radius,
            1.0_f64.max(dp(1.0)),
            out.color(Role::Primary).with_alpha(0.25),
        );
        let row_x = centred(width, row_width);
        let row_y = centred(height, row_height);
        let glyph_color = if card.target == NavigationOutcome::None {
            out.color(Role::OnSurface).with_alpha(0.6)
        } else {
            out.color(Role::Primary)
        };
        out.symbol(
            icon_of(card.target),
            row_x,
            row_y + (row_height - glyph) / 2.0,
            glyph,
            glyph_color,
        );
        if !label.is_empty() {
            out.text(
                label,
                Point::new(
                    row_x + glyph + spacing,
                    row_y + (row_height - metrics.height) / 2.0,
                ),
                None,
                style,
                out.color(Role::OnSurface),
            );
        }
        out.pop();
        Some(out.primitives)
    }
}
