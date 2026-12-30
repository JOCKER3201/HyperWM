// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner: runtime.
//
// The data members are `Mut` fields (docs/CONVENTIONS.md, section 2); the `cache` field is public (the notification overlay, `notification_overlay.rs`, fills it).
// The text parameters are `String`; the colour is a plain `ColorRgba` (it is `Copy`).
// The time arithmetic is on `Duration` (`SteadyTp`), saturating where a signed time point would go below the clock's epoch.

use std::time::Duration;

use hyperwm_config::helpers::color::ColorRgba;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Object, Sp};

use crate::desktop::desktop_types::MonitorWp;
use crate::helpers::time::time::{SteadyTp, steady_now};
use crate::notification::shared_defines::{IconBackend, icons_color};
use crate::render::texture::ITexture;
use crate::shared_defs::Icons;

/// The cached textures of a notification.
pub struct RenderCache {
    pub text_tex: Sp<dyn ITexture>,
    pub icon_tex: Sp<dyn ITexture>,

    pub text_size: Vector2D,
    pub icon_size: Vector2D,

    pub monitor: MonitorWp,
    pub font_family: String,
    pub font_size_px: i32,
    pub icon_backend: IconBackend,
}

impl Default for RenderCache {
    fn default() -> Self {
        RenderCache {
            text_tex: Sp::null(),
            icon_tex: Sp::null(),
            text_size: Vector2D::default(),
            icon_size: Vector2D::default(),
            monitor: MonitorWp::default(),
            font_family: String::new(),
            font_size_px: -1,
            icon_backend: IconBackend::None,
        }
    }
}

/// A notification: a text with an icon, a colour and a timeout.
pub struct Notification {
    pub cache: Mut<RenderCache>,

    created_at: SteadyTp,

    text: Mut<String>,
    color: Mut<ColorRgba>,

    icon: Mut<Icons>,
    font_size: Mut<f32>,

    started_at: Mut<SteadyTp>,
    time_ms: Mut<f32>,
    last_pause_elapsed: Mut<f32>,

    pause_locks: Mut<usize>,
}

impl Object for Notification {}
hyperwm_utils::impl_castable!(Notification);

/// The milliseconds from `b` to `a`.
fn millis_between(a: SteadyTp, b: SteadyTp) -> i64 {
    if a >= b {
        (a - b).as_millis() as i64
    } else {
        -((b - a).as_millis() as i64)
    }
}

impl Notification {
    /// Creates a notification with a text, a timeout in milliseconds, a colour, an icon and a font size.
    pub fn new(
        text: String,
        timeout: f32,
        color: ColorRgba,
        icon: Icons,
        font_size: f32,
    ) -> Notification {
        let now = steady_now();
        Notification {
            cache: Mut::new(RenderCache::default()),
            created_at: now,
            text: Mut::new(text),
            color: Mut::new(if color == ColorRgba::from_hex(0) {
                icons_color(icon)
            } else {
                color
            }),
            icon: Mut::new(icon),
            font_size: Mut::new(font_size),
            // the start time is the time of creation
            started_at: Mut::new(steady_now()),
            time_ms: Mut::new(timeout.max(1.0)),
            last_pause_elapsed: Mut::new(0.0),
            pause_locks: Mut::new(0),
        }
    }

    /// Sets the text and drops its cached texture.
    pub fn set_text(&self, text: String) {
        self.cache.with_mut(|c| c.text_tex.reset());
        self.text.set(text);
    }

    /// Sets the colour.
    pub fn set_color(&self, color: ColorRgba) {
        self.color.set(color);
    }

    /// Sets the icon and drops its cached texture.
    pub fn set_icon(&self, icon: Icons) {
        self.cache.with_mut(|c| c.icon_tex.reset());
        self.icon.set(icon);
    }

    /// Sets the font size and drops the whole render cache.
    pub fn set_font_size(&self, font_size: f32) {
        // the old cache drops after the borrow ends (docs/CONVENTIONS.md, section 2)
        let old = self.cache.replace(RenderCache::default());
        drop(old);
        self.font_size.set(font_size);
    }

    /// Restarts the timeout with `time_ms` milliseconds.
    pub fn reset_timeout(&self, time_ms: f32) {
        self.time_ms.set(time_ms);
        self.started_at.set(steady_now());
    }

    /// The text of the notification.
    pub fn text(&self) -> String {
        self.text.get()
    }

    /// The colour of the notification.
    pub fn color(&self) -> ColorRgba {
        self.color.get()
    }

    /// The icon of the notification.
    pub fn icon(&self) -> Icons {
        self.icon.get()
    }

    /// The font size of the notification.
    pub fn font_size(&self) -> f32 {
        self.font_size.get()
    }

    /// The timeout in milliseconds.
    pub fn time_ms(&self) -> f32 {
        self.time_ms.get()
    }

    /// The milliseconds since the notification was created.
    pub fn time_elapsed_since_creation_ms(&self) -> f32 {
        millis_between(steady_now(), self.created_at) as f32
    }

    /// The milliseconds of the timeout that have elapsed (the pause locks stop the timer).
    pub fn time_elapsed_ms(&self) -> f32 {
        if self.is_locked() {
            return self.last_pause_elapsed.get();
        }
        millis_between(steady_now(), self.started_at.get()) as f32
    }

    /// Whether the timeout is over.
    pub fn gone(&self) -> bool {
        !self.is_locked()
            && steady_now()
                > self.started_at.get() + Duration::from_millis(self.time_ms.get() as u64)
    }

    /// Whether the notification is locked, that is, has pause locks; the timer
    /// of a locked notification is stopped.
    pub fn is_locked(&self) -> bool {
        self.pause_locks.get() > 0
    }

    /// Adds a pause lock.
    pub fn lock(&self) {
        self.pause_locks.set(self.pause_locks.get() + 1);
        if self.pause_locks.get() == 1 {
            self.last_pause_elapsed.set(self.time_elapsed_ms());
        }
    }

    /// Removes a pause lock.
    pub fn unlock(&self) {
        if self.pause_locks.get() == 0 {
            crate::log!(Err, "Notification: BUG THIS: unlock on 0 locks??");
            return;
        }

        self.pause_locks.set(self.pause_locks.get() - 1);

        if self.pause_locks.get() == 0 {
            self.started_at.set(
                steady_now()
                    .saturating_sub(Duration::from_millis(self.last_pause_elapsed.get() as u64)),
            );
        }
    }
}
