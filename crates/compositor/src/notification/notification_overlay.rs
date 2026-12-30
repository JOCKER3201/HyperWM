// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit overlays; docs/PICTURE.md. Runtime wrote the list of notifications (add, dismiss,
// get, has_any: no drawing involved); the drawing, the damage and the render cache are this unit's.
//
// `overlay()` returns the global slot, created on first use: `overlay().pin().add_notification(..)` adds a notification and `overlay().reset()` resets the slot.
// `add_notification` has no default arguments: the call sites pass the icon (`ICON_NONE`) and the font size (13) explicitly.
// The listener on the focused monitor event is installed once by `overlay()` when it makes the global; the handler finds the overlay through `overlay()`. An object made with `new()` has none.
// `draw` is `draw_elements` (the pass elements, in order) followed by `ctx.pass.add` of each, so that the drawing is testable without the render pass.
// The icon backend asks hypertk-text whether every installed-font fallback chain has the backend's glyphs (the layout's unknown glyph count) through `TextEngineShared::has_all_glyphs`.

use std::cell::Cell;

use hyperwm_config::helpers::color::ColorRgba;
use hyperwm_utils::global;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Global, Mut, Object, Sp, Up, make_shared, make_unique};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;

use crate::config::config_value::ConfigValue;
use crate::desktop::desktop_types::MonitorSp;
use crate::desktop::state::focus_state::focus_state;
use crate::event::event_bus::bus;
use crate::notification::notification::{Notification, RenderCache};
use crate::notification::shared_defines::{ICONS_ARRAY, IconBackend};
use crate::render::async_resource_gatherer::G_ASYNC_RESOURCE_GATHERER;
use crate::render::context::RenderContext;
use crate::render::pass::pass_element::IPassElement;
use crate::render::pass::rect_pass_element::{RectData, RectPassElement};
use crate::render::pass::tex_pass_element::{TexPassElement, TexRenderData};
use crate::render::renderer::G_RENDERER;
use crate::shared_defs::Icons;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker as _;

const ANIM_DURATION_MS: f32 = 600.0;
const ANIM_LAG_MS: f32 = 100.0;
const NOTIF_LEFTBAR_SIZE: f64 = 5.0;
const NOTIF_PAD_X: f64 = 20.0;
const NOTIF_PAD_Y: f64 = 10.0;
const NOTIF_OFFSET_Y: f64 = 10.0;
const NOTIF_GAP_Y: f64 = 10.0;
const NOTIF_DAMAGE_PAD_X: f64 = 20.0;
const ICON_PAD: f64 = 3.0;
const ICON_SCALE: f64 = 0.9;

/// The notification overlay: the list of notifications and their drawing.
pub struct NotificationOverlay {
    /// The damage of the last frame.
    last_damage: Mut<CBox>,

    notifications: Mut<Vec<Sp<Notification>>>,

    cached_icon_backend_font_family: Mut<String>,
    cached_icon_backend: Mut<IconBackend>,
    icon_backend_valid: Mut<bool>,

    listeners: Mut<Vec<ListenerHandle>>,
}

impl Object for NotificationOverlay {}
hyperwm_utils::impl_castable!(NotificationOverlay);

impl Default for NotificationOverlay {
    fn default() -> Self {
        Self::new()
    }
}

/// The three animation percentages of a notification (`FIRSTRECTPERC`, `SECONDRECTPERC`, `THIRDRECTPERC`): the
/// background and the foreground slide in over 600 ms (the background 100 ms ahead) and out again at the end of the
/// life, the progress bar follows the life. `bezier` gives the default curve's value at a point.
pub fn notification_percentages(
    elapsed_since_creation: f32,
    elapsed: f32,
    life_ms: f32,
    bezier: impl Fn(f32) -> f32,
) -> (f32, f32, f32) {
    // first rect (bg, col)
    let first_rect_anim_p = ((if elapsed_since_creation > (ANIM_DURATION_MS - ANIM_LAG_MS) {
        if elapsed > life_ms - (ANIM_DURATION_MS - ANIM_LAG_MS) {
            life_ms - elapsed
        } else {
            ANIM_DURATION_MS - ANIM_LAG_MS
        }
    } else {
        elapsed_since_creation
    }) / (ANIM_DURATION_MS - ANIM_LAG_MS))
        .clamp(0.0, 1.0);

    let first_rect_perc = if first_rect_anim_p >= 0.99 {
        1.0
    } else {
        bezier(first_rect_anim_p)
    };

    // second rect (fg, black)
    let second_rect_anim_p = ((if elapsed_since_creation > ANIM_DURATION_MS {
        if elapsed > life_ms - ANIM_DURATION_MS {
            life_ms - elapsed
        } else {
            ANIM_DURATION_MS
        }
    } else {
        elapsed_since_creation
    }) / ANIM_DURATION_MS)
        .clamp(0.0, 1.0);

    let second_rect_perc = if second_rect_anim_p >= 0.99 {
        1.0
    } else {
        bezier(second_rect_anim_p)
    };

    // third rect (horiz, col)
    let third_rect_perc = (elapsed / life_ms).clamp(0.0, 1.0);

    (first_rect_perc, second_rect_perc, third_rect_perc)
}

/// Wraps a pass element in a boxed `IPassElement` for the render pass.
fn element<T>(element: T) -> Up<dyn IPassElement>
where
    T: IPassElement + Object + hyperwm_utils::memory::Castable + 'static,
{
    upcast!(make_unique(element), dyn IPassElement)
}

impl NotificationOverlay {
    /// Creates an empty overlay without listeners.
    pub fn new() -> NotificationOverlay {
        NotificationOverlay {
            last_damage: Mut::new(CBox::new(0.0, 0.0, 0.0, 0.0)),
            notifications: Mut::new(Vec::new()),
            cached_icon_backend_font_family: Mut::new(String::new()),
            cached_icon_backend: Mut::new(IconBackend::None),
            icon_backend_valid: Mut::new(false),
            listeners: Mut::new(Vec::new()),
        }
    }

    /// Listens to the focused monitor event (installed by `overlay()` when it makes the global; see the note at the top of the file).
    fn listen_to_monitor_focus(&self) {
        let focused = bus().events.monitor.focused.listen(|_mon: &MonitorSp| {
            let Some(this) = overlay().try_pin() else {
                return;
            };
            if this.notifications.is_empty() {
                return;
            }

            if let Some(r) = G_RENDERER.try_pin() {
                r.damage_box(&this.last_damage.get());
            }
        });
        self.listeners.set(vec![focused]);
    }

    /// The icon backend for `font_family`: Nerd Font glyphs when some font has them all, else Font Awesome's, else
    /// text.
    fn icon_backend_for_font(&self, font_family: &str) -> IconBackend {
        if self.icon_backend_valid.get()
            && self.cached_icon_backend_font_family.get() == font_family
        {
            return self.cached_icon_backend.get();
        }

        // preference: Nerd > FontAwesome > text
        let mut backend = IconBackend::None;
        if let Some(gatherer) = G_ASYNC_RESOURCE_GATHERER.try_pin() {
            for icon_id in [IconBackend::Nf, IconBackend::Fa] {
                let icons_text: String = ICONS_ARRAY[icon_id as usize].concat();
                if gatherer.text().has_all_glyphs(font_family, &icons_text) {
                    backend = icon_id;
                    break;
                }
            }
        }

        self.cached_icon_backend.set(backend);
        self.cached_icon_backend_font_family
            .set(font_family.to_owned());
        self.icon_backend_valid.set(true);

        backend
    }

    /// Ensures the render cache of a notification: its text and icon as textures at the
    /// monitor's size.
    fn ensure_notification_cache(
        &self,
        notif: &Notification,
        monitor: &MonitorSp,
        font_family: &str,
    ) {
        let icon_backend = self.icon_backend_for_font(font_family);
        let transformed = monitor.transformed_size.get();
        let font_size_px =
            ((notif.font_size() * ((transformed.x as f32 * monitor.scale.get()) / 1920.0)) as i32)
                .clamp(8, 40);

        let cache_valid = {
            let cache = notif.cache.borrow(); // leaf
            cache.monitor == *monitor
                && cache.font_family == font_family
                && cache.font_size_px == font_size_px
                && cache.icon_backend == icon_backend
                && cache.text_tex.valid()
                && (notif.icon() == Icons::None || cache.icon_tex.valid())
        };

        if cache_valid {
            return;
        }

        let old = notif.cache.replace(RenderCache {
            monitor: monitor.downgrade(),
            font_family: font_family.to_owned(),
            font_size_px,
            icon_backend,
            ..RenderCache::default()
        });
        drop(old);

        let Some(renderer) = G_RENDERER.try_pin() else {
            return;
        };

        let text_tex = renderer.render_text(
            &notif.text(),
            ColorRgba::new(1.0, 1.0, 1.0, 1.0),
            font_size_px,
            false,
            font_family,
            0,
            400,
        );
        let text_size = if text_tex.valid() {
            text_tex.texture_base().size.get()
        } else {
            Vector2D::default()
        };

        let mut icon_tex = Sp::null();
        let mut icon_size = Vector2D::default();
        if notif.icon() != Icons::None {
            let icon_glyph = ICONS_ARRAY[icon_backend as usize][notif.icon() as usize];
            let icon_size_px = 8.max((f64::from(font_size_px) * ICON_SCALE).round() as i32);

            icon_tex = renderer.render_text(
                icon_glyph,
                ColorRgba::new(1.0, 1.0, 1.0, 1.0),
                icon_size_px,
                false,
                font_family,
                0,
                400,
            );
            if icon_tex.valid() {
                icon_size = icon_tex.texture_base().size.get();
            }
        }
        drop(renderer);

        notif.cache.with_mut(|cache| {
            cache.text_tex = text_tex;
            cache.text_size = text_size;
            cache.icon_tex = icon_tex;
            cache.icon_size = icon_size;
        });
    }

    /// Schedules a frame on every monitor.
    fn schedule_frames(&self) {
        for m in monitor_state().monitors() {
            m.schedule_frame();
        }
    }

    /// The box the notifications cover on `monitor` (layout coordinates).
    fn notification_damage_for_monitor(&self, monitor: &MonitorSp) -> CBox {
        if !monitor.valid() || self.notifications.is_empty() {
            return CBox::default();
        }

        let (reserved_top, reserved_right) = {
            let area = monitor.reserved_area.borrow(); // leaf
            (area.top(), area.right())
        };

        let mut offset_y = NOTIF_OFFSET_Y + reserved_top;
        let mut max_width = 0.0f64;

        let font_family = ConfigValue::<String>::new("misc:font_family").get();

        for notif in self.notifications.snapshot() {
            self.ensure_notification_cache(&notif, monitor, &font_family);

            let (icon_size, text_size) = {
                let cache = notif.cache.borrow(); // leaf
                (cache.icon_size, cache.text_size)
            };

            let iconpadfornotif = if notif.icon() == Icons::None {
                0.0
            } else {
                ICON_PAD
            };
            let notifsize = Vector2D::new(
                text_size.x + NOTIF_PAD_X + icon_size.x + (2.0 * iconpadfornotif),
                text_size.y.max(icon_size.y) + NOTIF_PAD_Y,
            );

            offset_y += notifsize.y + NOTIF_GAP_Y;

            if max_width < notifsize.x {
                max_width = notifsize.x;
            }
        }

        let position = monitor.position.get();
        let size = monitor.size.get();
        CBox::new(
            f64::from(
                (position.x + size.x - reserved_right - max_width - NOTIF_DAMAGE_PAD_X) as i32,
            ),
            f64::from((position.y + reserved_top) as i32),
            f64::from((max_width + NOTIF_DAMAGE_PAD_X) as i32),
            f64::from((offset_y + NOTIF_OFFSET_Y - reserved_top) as i32),
        )
    }

    /// Adds a notification.
    pub fn add_notification(
        &self,
        text: &str,
        color: &ColorRgba,
        time_ms: f32,
        icon: Icons,
        font_size: f32,
    ) -> Sp<Notification> {
        let p_notif = make_shared(Notification::new(
            text.to_string(),
            time_ms,
            *color,
            icon,
            font_size,
        ));

        self.notifications.push(p_notif.clone());

        let focused_monitor = focus_state().monitor();
        if focused_monitor.valid() {
            let damage = self.notification_damage_for_monitor(&focused_monitor);

            if let Some(r) = G_RENDERER.try_pin() {
                if damage.w > 0.0 && damage.h > 0.0 {
                    r.damage_box(&damage);
                }

                let last_damage = self.last_damage.get();
                if last_damage.w > 0.0 && last_damage.h > 0.0 {
                    r.damage_box(&last_damage);
                }
            }
        }

        self.schedule_frames();

        // A registered shell gets the new notification as an event (see `draw_elements`).
        crate::embed::render::forward_new_notifications();
        p_notif
    }

    /// Dismisses the oldest `amount` notifications (all for -1).
    pub fn dismiss_notifications(&self, amount: i32) {
        if amount == -1 {
            self.notifications.clear();
        } else {
            let amt = amount.min(self.notifications.len() as i32);

            for _ in 0..amt {
                self.notifications.remove(0);
            }
        }

        self.schedule_frames();
    }

    /// Dismisses one notification.
    pub fn dismiss_notification(&self, notification: &Sp<Notification>) {
        if !notification.valid() {
            return;
        }

        self.notifications.erase_if(|notif| notif == notification);
        self.schedule_frames();
    }

    /// The notifications, oldest first.
    pub fn get_notifications(&self) -> Vec<Sp<Notification>> {
        self.notifications.snapshot()
    }

    /// The pass elements of every notification on `monitor`, in order (the background, the
    /// foreground, the progress bar, the icon and the text of each); the box they damage. Notifications that are gone
    /// are removed.
    fn draw_notifications(
        &self,
        ctx: &RenderContext,
        monitor: &MonitorSp,
        out: &mut Vec<Up<dyn IPassElement>>,
    ) -> CBox {
        let _ = ctx;
        let scale = f64::from(monitor.scale.get());
        let (reserved_top, reserved_right) = {
            let area = monitor.reserved_area.borrow(); // leaf
            (area.top(), area.right())
        };
        let reserved_top_px = reserved_top * scale;
        let reserved_right_px = reserved_right * scale;

        let mut offset_y = NOTIF_OFFSET_Y + reserved_top_px;
        let mut max_width = 0.0f64;

        let monsize = monitor.transformed_size.get();

        let font_family = ConfigValue::<String>::new("misc:font_family").get();
        let pbezier = crate::animation::animation_manager::mgr()
            .pin()
            .get_bezier("default");

        for notif in self.notifications.snapshot() {
            self.ensure_notification_cache(&notif, monitor, &font_family);

            let (icon_tex, text_tex, icon_size, text_size) = {
                let cache = notif.cache.borrow(); // leaf
                (
                    cache.icon_tex.clone(),
                    cache.text_tex.clone(),
                    cache.icon_size,
                    cache.text_size,
                )
            };

            let iconpadfornotif = if notif.icon() == Icons::None {
                0.0
            } else {
                ICON_PAD
            };
            let (iconw, iconh) = (icon_size.x, icon_size.y);
            let (textw, texth) = (text_size.x, text_size.y);
            let notifsize = Vector2D::new(
                textw + NOTIF_PAD_X + iconw + (2.0 * iconpadfornotif),
                texth.max(iconh) + NOTIF_PAD_Y,
            );

            let (firstrectperc, secondrectperc, thirdrectperc) = notification_percentages(
                notif.time_elapsed_since_creation_ms(),
                notif.time_elapsed_ms(),
                notif.time_ms(),
                |x| pbezier.get_y_for_point(x),
            );
            let (firstrectperc, secondrectperc, thirdrectperc) = (
                f64::from(firstrectperc),
                f64::from(secondrectperc),
                f64::from(thirdrectperc),
            );

            let first_rect_x =
                monsize.x - reserved_right_px - (notifsize.x + NOTIF_LEFTBAR_SIZE) * firstrectperc;
            let first_rect_w = (notifsize.x + NOTIF_LEFTBAR_SIZE) * firstrectperc;

            let second_rect_x = monsize.x - reserved_right_px - notifsize.x * secondrectperc;
            let second_rect_w = notifsize.x * secondrectperc;

            out.push(element(RectPassElement::new(RectData {
                box_: CBox::new(first_rect_x, offset_y, first_rect_w, notifsize.y),
                color: notif.color(),
                ..RectData::default()
            })));

            out.push(element(RectPassElement::new(RectData {
                box_: CBox::new(second_rect_x, offset_y, second_rect_w, notifsize.y),
                color: ColorRgba::new(0.0, 0.0, 0.0, 1.0),
                ..RectData::default()
            })));

            out.push(element(RectPassElement::new(RectData {
                box_: CBox::new(
                    second_rect_x + 3.0,
                    offset_y + notifsize.y - 4.0,
                    thirdrectperc * (notifsize.x - 6.0).max(0.0),
                    2.0,
                ),
                color: notif.color(),
                ..RectData::default()
            })));

            if notif.icon() != Icons::None && icon_tex.valid() {
                out.push(element(TexPassElement::new(TexRenderData {
                    tex: icon_tex,
                    box_: CBox::new(
                        second_rect_x + NOTIF_LEFTBAR_SIZE + iconpadfornotif - 1.0,
                        offset_y - 2.0 + ((notifsize.y - iconh) / 2.0).round(),
                        iconw,
                        iconh,
                    ),
                    a: 1.0,
                    ..TexRenderData::default()
                })));
            }

            if text_tex.valid() {
                out.push(element(TexPassElement::new(TexRenderData {
                    tex: text_tex,
                    box_: CBox::new(
                        second_rect_x + NOTIF_LEFTBAR_SIZE + iconw + 2.0 * iconpadfornotif,
                        offset_y - 2.0 + ((notifsize.y - texth) / 2.0).round(),
                        textw,
                        texth,
                    ),
                    a: 1.0,
                    ..TexRenderData::default()
                })));
            }

            // adjust offset and move on
            offset_y += notifsize.y + NOTIF_GAP_Y;

            if max_width < notifsize.x {
                max_width = notifsize.x;
            }
        }

        // cleanup notifs
        self.notifications.erase_if(|notif| notif.gone());

        let position = monitor.position.get();
        let size = monitor.size.get();
        CBox::new(
            f64::from((position.x + size.x - max_width - NOTIF_DAMAGE_PAD_X) as i32),
            f64::from(position.y as i32),
            f64::from((max_width + NOTIF_DAMAGE_PAD_X) as i32),
            f64::from((offset_y + NOTIF_OFFSET_Y) as i32),
        )
    }

    /// The notifications' pass elements go to the main pass.
    pub fn draw(&self, ctx: &RenderContext, monitor: &MonitorSp) {
        for e in self.draw_elements(ctx, monitor) {
            ctx.pass.add(e);
        }
    }

    /// What `draw(ctx, monitor)` adds to the pass, in order, with the damage and the frame it schedules.
    pub fn draw_elements(
        &self,
        ctx: &RenderContext,
        monitor: &MonitorSp,
    ) -> Vec<Up<dyn IPassElement>> {
        let mut out = Vec::new();

        // A registered shell that declares `ShellFeatures::notifications` draws the notifications itself (they
        // reach it as `Event::Notification`): nothing is drawn here. What an earlier frame drew is damaged once so it
        // goes away, and the notifications whose time is up are still removed (the list is the shell's source too).
        if crate::embed::render::shell_shows_notifications() {
            self.notifications.erase_if(|notif| notif.gone());
            let last_damage = self.last_damage.get();
            if last_damage.w > 0.0 && last_damage.h > 0.0 {
                if let Some(r) = G_RENDERER.try_pin() {
                    r.damage_box(&last_damage);
                }
            }
            self.last_damage.set(CBox::default());
            return out;
        }

        // Draw the notifications
        if self.notifications.is_empty() {
            let last_damage = self.last_damage.get();
            if last_damage.w > 0.0 && last_damage.h > 0.0 {
                if let Some(r) = G_RENDERER.try_pin() {
                    r.damage_box(&last_damage);
                }
            }
            self.last_damage.set(CBox::default());
            return out;
        }

        let damage = self.draw_notifications(ctx, monitor, &mut out);

        if let Some(r) = G_RENDERER.try_pin() {
            r.damage_box(&damage);
            r.damage_box(&self.last_damage.get());
        }

        monitor.schedule_frame();

        self.last_damage.set(damage);
        out
    }

    /// Whether any notification is shown.
    pub fn has_any(&self) -> bool {
        !self.notifications.is_empty()
    }

    /// The damage of the last frame, for tests.
    pub fn last_damage(&self) -> CBox {
        self.last_damage.get()
    }
}

global!(static OVERLAY: NotificationOverlay);

thread_local! {
    static OVERLAY_CREATED: Cell<bool> = const { Cell::new(false) };
}

/// The global notification overlay.
pub fn overlay() -> &'static Global<NotificationOverlay> {
    // the global slot is created on first use
    if !OVERLAY_CREATED.with(|c| c.replace(true)) {
        let made = NotificationOverlay::new();
        made.listen_to_monitor_focus();
        OVERLAY.set(make_unique(made));
    }
    &OVERLAY
}
