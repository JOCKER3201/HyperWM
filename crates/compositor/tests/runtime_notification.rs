// HyperWM tests of src/notification: the notification model, the icon tables
// and the list the overlay keeps (the data part of the notification overlay,
// which has no drawing in this fleet). Expected values are written out here.

use std::time::Duration;

use hyperwm_compositor::notification::notification::Notification;
use hyperwm_compositor::notification::notification_overlay::{NotificationOverlay, overlay};
use hyperwm_compositor::notification::shared_defines::{ICONS_ARRAY, IconBackend, icons_color};
use hyperwm_compositor::shared_defs::Icons;
use hyperwm_config::helpers::color::ColorRgba;
use hyperwm_utils::memory::Sp;

const ALL_ICONS: [Icons; 7] = [
    Icons::Warning,
    Icons::Info,
    Icons::Hint,
    Icons::Error,
    Icons::Confused,
    Icons::Ok,
    Icons::None,
];

fn assert_color(c: ColorRgba, r: f64, g: f64, b: f64, a: f64) {
    let eps = 1e-6;
    assert!((c.r - r).abs() < eps, "r {} vs {}", c.r, r);
    assert!((c.g - g).abs() < eps, "g {} vs {}", c.g, g);
    assert!((c.b - b).abs() < eps, "b {} vs {}", c.b, b);
    assert!((c.a - a).abs() < eps, "a {} vs {}", c.a, a);
}

fn notification(text: &str, timeout: f32) -> Notification {
    Notification::new(
        text.to_string(),
        timeout,
        ColorRgba::from_hex(0),
        Icons::None,
        13.0,
    )
}

// shared defines

#[test]
fn notification_icon_colors_follow_the_table() {
    assert_color(
        icons_color(Icons::Warning),
        1.0,
        204.0 / 255.0,
        102.0 / 255.0,
        1.0,
    );
    assert_color(icons_color(Icons::Info), 128.0 / 255.0, 1.0, 1.0, 1.0);
    assert_color(
        icons_color(Icons::Hint),
        179.0 / 255.0,
        1.0,
        204.0 / 255.0,
        1.0,
    );
    assert_color(
        icons_color(Icons::Error),
        1.0,
        77.0 / 255.0,
        77.0 / 255.0,
        1.0,
    );
    assert_color(
        icons_color(Icons::Confused),
        1.0,
        204.0 / 255.0,
        153.0 / 255.0,
        1.0,
    );
    assert_color(
        icons_color(Icons::Ok),
        128.0 / 255.0,
        1.0,
        128.0 / 255.0,
        1.0,
    );
    assert_color(icons_color(Icons::None), 0.0, 0.0, 0.0, 1.0);
}

#[test]
fn notification_icon_strings_follow_the_table() {
    let text = &ICONS_ARRAY[IconBackend::None as usize];
    assert_eq!(text, &["[!]", "[i]", "[Hint]", "[Err]", "[?]", "[ok]", ""]);

    // Nerd Font code points of the notification icon table
    let nf = &ICONS_ARRAY[IconBackend::Nf as usize];
    let code_points: Vec<Vec<u32>> = nf
        .iter()
        .map(|s| s.chars().map(|c| c as u32).collect())
        .collect();
    assert_eq!(
        code_points,
        vec![
            vec![0xf071],
            vec![0xea74],
            vec![0xea61],
            vec![0xea87],
            vec![0xeb32],
            vec![0xf0e1e],
            vec![],
        ]
    );

    // Font Awesome: six entries are listed, the seventh is empty
    let fa = &ICONS_ARRAY[IconBackend::Fa as usize];
    let code_points: Vec<Vec<u32>> = fa
        .iter()
        .map(|s| s.chars().map(|c| c as u32).collect())
        .collect();
    assert_eq!(
        code_points,
        vec![
            vec![0xf129],
            vec![0xf0eb],
            vec![0xf06a],
            vec![0xf071],
            vec![0xf00c],
            vec![],
            vec![],
        ]
    );
}

// Notification

#[test]
fn notification_keeps_its_arguments() {
    let c = ColorRgba::new(0.25, 0.5, 0.75, 1.0);
    let n = Notification::new("hello".to_string(), 2500.0, c, Icons::Hint, 21.0);
    assert_eq!(n.text(), "hello");
    assert_eq!(n.icon(), Icons::Hint);
    assert_eq!(n.font_size(), 21.0);
    assert_eq!(n.time_ms(), 2500.0);
    assert_eq!(n.color(), c);
    assert!(!n.is_locked());
    assert_eq!(n.cache.borrow().font_size_px, -1);
    assert_eq!(n.cache.borrow().icon_backend, IconBackend::None);
}

#[test]
fn notification_unset_color_takes_the_icon_color() {
    for icon in ALL_ICONS {
        let n = Notification::new("x".to_string(), 1000.0, ColorRgba::from_hex(0), icon, 13.0);
        assert_eq!(n.color(), icons_color(icon), "{icon:?}");

        // ColorRgba(0) written another way is the same colour
        let n = Notification::new(
            "x".to_string(),
            1000.0,
            ColorRgba::new(0.0, 0.0, 0.0, 0.0),
            icon,
            13.0,
        );
        assert_eq!(n.color(), icons_color(icon), "{icon:?}");
    }

    // a given colour wins, even one that differs from the unset one only in alpha
    let black = ColorRgba::new(0.0, 0.0, 0.0, 1.0);
    let n = Notification::new("x".to_string(), 1000.0, black, Icons::Error, 13.0);
    assert_eq!(n.color(), black);
}

#[test]
fn notification_timeout_is_at_least_one_millisecond() {
    assert_eq!(notification("a", 0.0).time_ms(), 1.0);
    assert_eq!(notification("a", -50.0).time_ms(), 1.0);
    assert_eq!(notification("a", 0.5).time_ms(), 1.0);
    assert_eq!(notification("a", 1.0).time_ms(), 1.0);
    assert_eq!(notification("a", 7000.0).time_ms(), 7000.0);
}

#[test]
fn notification_setters_replace_the_values_and_reset_the_cache() {
    let n = notification("old", 5000.0);

    n.set_text("new".to_string());
    assert_eq!(n.text(), "new");

    let c = ColorRgba::new(1.0, 0.0, 0.0, 1.0);
    n.set_color(c);
    assert_eq!(n.color(), c);

    n.set_icon(Icons::Ok);
    assert_eq!(n.icon(), Icons::Ok);

    // set_font_size drops the whole cache
    {
        let mut cache = n.cache.borrow_mut();
        cache.font_family = "Some Font".to_string();
        cache.font_size_px = 17;
        cache.icon_backend = IconBackend::Fa;
    }
    n.set_font_size(30.0);
    assert_eq!(n.font_size(), 30.0);
    let cache = n.cache.borrow();
    assert_eq!(cache.font_family, "");
    assert_eq!(cache.font_size_px, -1);
    assert_eq!(cache.icon_backend, IconBackend::None);
}

#[test]
fn notification_is_gone_after_its_time() {
    let n = notification("short", 1.0);
    std::thread::sleep(Duration::from_millis(15));
    assert!(n.gone());

    let n = notification("long", 60_000.0);
    assert!(!n.gone());
}

#[test]
fn notification_elapsed_times_advance() {
    let n = notification("t", 60_000.0);
    std::thread::sleep(Duration::from_millis(30));

    let since_creation = n.time_elapsed_since_creation_ms();
    let elapsed = n.time_elapsed_ms();
    assert!((30.0..2000.0).contains(&since_creation), "{since_creation}");
    assert!((30.0..2000.0).contains(&elapsed), "{elapsed}");
}

#[test]
fn notification_reset_timeout_restarts_the_clock() {
    let n = notification("t", 1.0);
    std::thread::sleep(Duration::from_millis(15));
    assert!(n.gone());

    n.reset_timeout(60_000.0);
    assert_eq!(n.time_ms(), 60_000.0);
    assert!(!n.gone());
    assert!(n.time_elapsed_ms() < 1000.0);
    // the creation time does not change
    assert!(n.time_elapsed_since_creation_ms() >= 15.0);
}

#[test]
fn notification_lock_stops_the_timer() {
    let n = notification("t", 1.0);
    n.lock();
    assert!(n.is_locked());

    std::thread::sleep(Duration::from_millis(15));
    // locked: never gone, and the elapsed time stays at `last_pause_elapsed`,
    // which `lock()` reads after it took the lock (so it is the
    // initial 0)
    assert!(!n.gone());
    assert_eq!(n.time_elapsed_ms(), 0.0);

    n.unlock();
    assert!(!n.is_locked());
    // unlocking restarts the clock at `now - last_pause_elapsed`
    assert!(!n.gone());
    std::thread::sleep(Duration::from_millis(15));
    assert!(n.gone());
}

#[test]
fn notification_locks_nest() {
    let n = notification("t", 1.0);
    n.lock();
    n.lock();
    n.unlock();
    assert!(n.is_locked());
    std::thread::sleep(Duration::from_millis(10));
    assert!(!n.gone());
    n.unlock();
    assert!(!n.is_locked());
}

#[test]
fn notification_unlock_without_lock_changes_nothing() {
    let n = notification("t", 60_000.0);
    n.unlock();
    assert!(!n.is_locked());
    n.lock();
    assert!(n.is_locked());
    n.unlock();
    assert!(!n.is_locked());
}

// overlay

#[test]
fn notification_overlay_lists_added_notifications_in_order() {
    let o = NotificationOverlay::new();
    assert!(!o.has_any());
    assert!(o.get_notifications().is_empty());

    let c = ColorRgba::new(0.1, 0.2, 0.3, 1.0);
    let a = o.add_notification("first", &c, 5000.0, Icons::Info, 13.0);
    let b = o.add_notification(
        "second",
        &ColorRgba::from_hex(0),
        4000.0,
        Icons::Warning,
        20.0,
    );
    assert!(o.has_any());

    assert_eq!(a.text(), "first");
    assert_eq!(a.color(), c);
    assert_eq!(b.text(), "second");
    assert_eq!(b.color(), icons_color(Icons::Warning));
    assert_eq!(b.font_size(), 20.0);

    let all = o.get_notifications();
    assert_eq!(all.len(), 2);
    assert!(all[0] == a);
    assert!(all[1] == b);
}

#[test]
fn notification_overlay_dismisses_from_the_front() {
    let o = NotificationOverlay::new();
    let c = ColorRgba::from_hex(0);
    let ns: Vec<_> = (0..5)
        .map(|i| o.add_notification(&format!("n{i}"), &c, 1000.0, Icons::None, 13.0))
        .collect();

    o.dismiss_notifications(2);
    let left = o.get_notifications();
    assert_eq!(left.len(), 3);
    assert!(left[0] == ns[2]);

    // more than there are: all of them
    o.dismiss_notifications(100);
    assert!(!o.has_any());

    for i in 0..3 {
        o.add_notification(&format!("m{i}"), &c, 1000.0, Icons::None, 13.0);
    }
    // -1 clears
    o.dismiss_notifications(-1);
    assert!(!o.has_any());

    // 0 dismisses nothing
    o.add_notification("kept", &c, 1000.0, Icons::None, 13.0);
    o.dismiss_notifications(0);
    assert!(o.has_any());
}

#[test]
fn notification_overlay_dismisses_one() {
    let o = NotificationOverlay::new();
    let c = ColorRgba::from_hex(0);
    let a = o.add_notification("a", &c, 1000.0, Icons::None, 13.0);
    let b = o.add_notification("b", &c, 1000.0, Icons::None, 13.0);
    let d = o.add_notification("d", &c, 1000.0, Icons::None, 13.0);

    o.dismiss_notification(&b);
    let left = o.get_notifications();
    assert_eq!(left.len(), 2);
    assert!(left[0] == a);
    assert!(left[1] == d);

    // not in the list any more, and null: nothing happens
    o.dismiss_notification(&b);
    o.dismiss_notification(&Sp::null());
    assert_eq!(o.get_notifications().len(), 2);
}

#[test]
fn notification_overlay_global_is_made_on_first_use_and_reset_empties_it() {
    // not made before the first call
    let c = ColorRgba::from_hex(0);
    overlay()
        .pin()
        .add_notification("global", &c, 1000.0, Icons::None, 13.0);
    assert!(overlay().pin().has_any());
    assert_eq!(overlay().pin().get_notifications()[0].text(), "global");

    // `Notification::overlay().reset()`: the slot stays empty afterwards, as the static
    overlay().reset();
    assert!(!overlay().valid());
}
