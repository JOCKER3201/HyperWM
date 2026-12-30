// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `hyperwm.notification.create{ text, duration, icon?, color?, font_size? }`
// shows a notification of the compositor's notification overlay (the one
// `hyperctl notify` shows) and returns a notification object;
// `hyperwm.notification.get()` lists the shown ones. The object can pause
// the notification (its timeout stops), change it (text, timeout, color,
// icon, font size), read it back and dismiss it. A notification an object
// paused is resumed when that object is collected. While a settings file is
// evaluated, `create` is queued with the file and shown after the commit
// (it then returns nil); it is dropped when the file fails.

//! Notifications of the compositor's notification overlay.

use std::cell::Cell;

use hyperwm_compositor::config::shared::parser_utils::parser_utils::parse_color;
use hyperwm_compositor::notification::notification::Notification;
use hyperwm_compositor::notification::notification_overlay::overlay;
use hyperwm_compositor::shared_defs::Icons;
use hyperwm_config::helpers::color::ColorRgba;
use hyperwm_utils::memory::{Sp, Wp};
use mlua::{Lua, MetaMethod, Result as LuaResult, Table, UserData, UserDataMethods, Value};

use super::objects::config_error;

/// Adds `hyperwm.notification` to a new state.
pub fn register(lua: &Lua, api: &Table) -> LuaResult<()> {
    let t = lua.create_table()?;
    t.set("create", lua.create_function(notification_create)?)?;
    t.set("get", lua.create_function(notification_get)?)?;
    api.set("notification", t)?;
    Ok(())
}

/// The icon of a number (0 to 6).
fn icon_from_number(n: i64) -> Option<Icons> {
    Some(match n {
        0 => Icons::Warning,
        1 => Icons::Info,
        2 => Icons::Hint,
        3 => Icons::Error,
        4 => Icons::Confused,
        5 => Icons::Ok,
        6 => Icons::None,
        _ => return None,
    })
}

/// The icon of a name (case-insensitive).
fn icon_from_name(name: &str) -> Option<Icons> {
    Some(match name.to_ascii_lowercase().as_str() {
        "warning" | "warn" => Icons::Warning,
        "info" => Icons::Info,
        "hint" => Icons::Hint,
        "error" | "err" => Icons::Error,
        "confused" | "question" => Icons::Confused,
        "ok" => Icons::Ok,
        "none" => Icons::None,
        _ => return None,
    })
}

/// An icon argument: a name or a number.
fn icon_arg(value: &Value) -> Option<Icons> {
    match value {
        Value::Integer(i) => icon_from_number(*i),
        Value::Number(n) => icon_from_number(*n as i64),
        Value::String(s) => icon_from_name(&s.to_string_lossy()),
        _ => None,
    }
}

/// A color argument: a number (`0xAARRGGBB`) or text in the configuration's
/// color syntax.
fn color_arg(value: &Value) -> Option<ColorRgba> {
    match value {
        Value::Integer(i) => Some(ColorRgba::from_hex(*i as u64)),
        Value::Number(n) => Some(ColorRgba::from_hex(*n as u64)),
        Value::String(s) => parse_color(&s.to_string_lossy())
            .ok()
            .map(|c| ColorRgba::from_hex(c as u64)),
        _ => None,
    }
}

/// A number field of a table.
fn number_field(t: &Table, name: &str) -> LuaResult<Option<f64>> {
    Ok(match t.get::<Value>(name)? {
        Value::Integer(i) => Some(i as f64),
        Value::Number(n) => Some(n),
        _ => None,
    })
}

/// `hyperwm.notification.create{ text, duration, icon?, color?, font_size? }`.
fn notification_create(lua: &Lua, args: Value) -> LuaResult<Value> {
    const FN: &str = "hyperwm.notification.create";
    if let Some(ctx) = hyperwm_lua::Context::of(lua)
        && ctx.is_evaluating()
    {
        let queued = ctx
            .to_host_value(lua, args)
            .map_err(|e| config_error(format!("{FN}: {e}")))?;
        let show =
            lua.create_function(|lua, args: Value| notification_create(lua, args).map(|_| ()))?;
        ctx.defer_call(lua, show, vec![queued])?;
        return Ok(Value::Nil);
    }
    let Value::Table(t) = args else {
        return Err(config_error(format!(
            "{FN}: expected a table {{ text, duration, icon?, color?, font_size? }}"
        )));
    };

    let text = match t.get::<Value>("text")? {
        Value::String(s) => s.to_string_lossy(),
        Value::Integer(i) => i.to_string(),
        Value::Number(n) => n.to_string(),
        _ => {
            return Err(config_error(format!(
                "{FN}: field 'text' is required and must be a string"
            )));
        }
    };

    let duration = match number_field(&t, "duration")? {
        Some(d) => d,
        None => match number_field(&t, "timeout")? {
            Some(d) => d,
            None => number_field(&t, "time")?.ok_or_else(|| {
                config_error(format!(
                    "{FN}: 'duration' (or 'timeout' / 'time') is required"
                ))
            })?,
        },
    };
    if duration < 0.0 {
        return Err(config_error(format!("{FN}: duration must be >= 0")));
    }

    let icon = match t.get::<Value>("icon")? {
        Value::Nil => Icons::None,
        v => icon_arg(&v).ok_or_else(|| {
            config_error(format!(
                "{FN}: invalid 'icon' (expected icon name or number)"
            ))
        })?,
    };

    let color = match t.get::<Value>("color")? {
        Value::Nil => ColorRgba::from_hex(0),
        v => color_arg(&v).ok_or_else(|| {
            config_error(format!(
                "{FN}: invalid 'color' (expected color string or number)"
            ))
        })?,
    };

    let font_size = match number_field(&t, "font_size")? {
        Some(f) if f <= 0.0 => {
            return Err(config_error(format!("{FN}: 'font_size' must be > 0")));
        }
        Some(f) => f as f32,
        None => 13.0,
    };

    let notification =
        overlay()
            .pin()
            .add_notification(&text, &color, duration as f32, icon, font_size);
    push_notification(lua, &notification)
}

/// `hyperwm.notification.get()`: the shown notifications, oldest first.
fn notification_get(lua: &Lua, (): ()) -> LuaResult<Table> {
    let t = lua.create_table()?;
    for (i, n) in overlay().pin().get_notifications().iter().enumerate() {
        t.raw_set(i + 1, push_notification(lua, n)?)?;
    }
    Ok(t)
}

/// Pushes a notification object: nil for a null pointer.
pub fn push_notification(lua: &Lua, notification: &Sp<Notification>) -> LuaResult<Value> {
    if !notification.valid() {
        return Ok(Value::Nil);
    }
    Ok(Value::UserData(lua.create_userdata(LuaNotification {
        notification: notification.downgrade(),
        paused: Cell::new(false),
    })?))
}

/// A notification object. It remembers whether it paused the notification,
/// so that pausing twice needs one resume, and its collection resumes what
/// it paused.
pub struct LuaNotification {
    notification: Wp<Notification>,
    paused: Cell<bool>,
}

impl LuaNotification {
    fn get(&self) -> Sp<Notification> {
        self.notification.lock()
    }

    fn pause(&self) {
        let n = self.get();
        if !n.valid() || self.paused.get() {
            return;
        }
        n.lock();
        self.paused.set(true);
    }

    fn resume(&self) {
        let n = self.get();
        if !n.valid() || !self.paused.get() {
            return;
        }
        n.unlock();
        self.paused.set(false);
    }
}

impl Drop for LuaNotification {
    /// A collected object resumes the notification it paused.
    fn drop(&mut self) {
        if self.paused.get()
            && let Some(n) = self.notification.try_pin()
        {
            n.unlock();
        }
    }
}

/// A getter: nil for a gone notification.
fn getter<R: mlua::IntoLua + 'static>(
    methods: &mut impl UserDataMethods<LuaNotification>,
    name: &str,
    get: fn(&Notification) -> R,
) {
    methods.add_method(name, move |_, this, ()| {
        let n = this.get();
        Ok(if n.valid() { Some(get(&n)) } else { None })
    });
}

impl UserData for LuaNotification {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("pause", |_, this, ()| {
            this.pause();
            Ok(())
        });
        methods.add_method("resume", |_, this, ()| {
            this.resume();
            Ok(())
        });
        methods.add_method("set_paused", |_, this, paused: Value| match paused {
            Value::Boolean(true) => {
                this.pause();
                Ok(())
            }
            Value::Boolean(false) => {
                this.resume();
                Ok(())
            }
            _ => Err(config_error("Notification:set_paused: expected a boolean")),
        });
        getter(methods, "is_paused", |n| n.is_locked());
        methods.add_method("set_text", |_, this, text: String| {
            let n = this.get();
            if n.valid() {
                n.set_text(text);
            }
            Ok(())
        });
        methods.add_method("set_timeout", |_, this, timeout: f64| {
            if timeout < 0.0 {
                return Err(config_error(
                    "Notification:set_timeout: timeout must be >= 0",
                ));
            }
            let n = this.get();
            if n.valid() {
                n.reset_timeout(timeout as f32);
            }
            Ok(())
        });
        methods.add_method("set_color", |_, this, color: Value| {
            let Some(color) = color_arg(&color) else {
                return Err(config_error(
                    "Notification:set_color: expected a color string or number",
                ));
            };
            let n = this.get();
            if n.valid() {
                n.set_color(color);
            }
            Ok(())
        });
        methods.add_method("set_icon", |_, this, icon: Value| {
            let Some(icon) = icon_arg(&icon) else {
                return Err(config_error(
                    "Notification:set_icon: expected an icon name or number",
                ));
            };
            let n = this.get();
            if n.valid() {
                n.set_icon(icon);
            }
            Ok(())
        });
        methods.add_method("set_font_size", |_, this, size: f64| {
            if size <= 0.0 {
                return Err(config_error(
                    "Notification:set_font_size: font size must be > 0",
                ));
            }
            let n = this.get();
            if n.valid() {
                n.set_font_size(size as f32);
            }
            Ok(())
        });
        methods.add_method("dismiss", |_, this, ()| {
            let n = this.get();
            if n.valid() {
                overlay().pin().dismiss_notification(&n);
            }
            Ok(())
        });
        getter(methods, "get_text", |n| n.text());
        getter(methods, "get_timeout", |n| f64::from(n.time_ms()));
        getter(methods, "get_color", |n| i64::from(n.color().get_as_hex()));
        getter(methods, "get_icon", |n| n.icon() as u8 as i64);
        getter(methods, "get_font_size", |n| f64::from(n.font_size()));
        getter(methods, "get_elapsed", |n| f64::from(n.time_elapsed_ms()));
        getter(methods, "get_elapsed_since_creation", |n| {
            f64::from(n.time_elapsed_since_creation_ms())
        });
        methods.add_method("is_alive", |_, this, ()| Ok(this.get().valid()));

        methods.add_meta_function(
            MetaMethod::Eq,
            |_, (a, b): (mlua::AnyUserData, mlua::AnyUserData)| {
                Ok(
                    match (a.borrow::<LuaNotification>(), b.borrow::<LuaNotification>()) {
                        (Ok(a), Ok(b)) => a.notification == b.notification,
                        _ => false,
                    },
                )
            },
        );
        methods.add_meta_method(MetaMethod::ToString, |_, this, ()| {
            let n = this.get();
            Ok(if n.valid() {
                format!("hyperwm.Notification(0x{:x})", n.addr())
            } else {
                "hyperwm.Notification(expired)".to_string()
            })
        });
        methods.add_meta_function(
            MetaMethod::NewIndex,
            |_, _: mlua::MultiValue| -> LuaResult<()> {
                Err(config_error("attempt to modify read-only hyperwm object"))
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_parse_from_names_and_numbers() {
        assert_eq!(icon_from_name("WARN"), Some(Icons::Warning));
        assert_eq!(icon_from_name("question"), Some(Icons::Confused));
        assert_eq!(icon_from_name("ok"), Some(Icons::Ok));
        assert_eq!(icon_from_name("nope"), None);
        assert_eq!(icon_from_number(3), Some(Icons::Error));
        assert_eq!(icon_from_number(6), Some(Icons::None));
        assert_eq!(icon_from_number(7), None);
    }

    #[test]
    fn colors_parse_from_numbers_and_color_text() {
        assert_eq!(
            color_arg(&Value::Integer(0xff00ff00)).map(|c| c.get_as_hex()),
            Some(0xff00ff00)
        );
        let lua = Lua::new();
        let text = Value::String(lua.create_string("rgba(ff000080)").unwrap());
        assert_eq!(color_arg(&text).map(|c| c.get_as_hex()), Some(0x80ff0000));
        let bad = Value::String(lua.create_string("not a color").unwrap());
        assert!(color_arg(&bad).is_none());
    }
}
