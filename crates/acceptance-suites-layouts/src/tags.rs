// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Window tags: tags added by window rules and matched by other rules, and the
//! cleanup of the dynamic tags that a fullscreen match adds.

use crate::common::{active, attr, dsp, focus_class, push_rule, spawn};
use hyperwm_acceptance::{
    Client, Suite, Test, TestCase, TestResult, check_contains, check_eq, check_not_contains,
    require_eq,
};

/// The suite of window tags.
pub fn suite() -> Suite {
    Suite {
        name: "tags",
        options: Default::default,
        tests: vec![
            TestCase::new("tags", tags),
            TestCase::new("tags_fullscreen_cleanup", tags_fullscreen_cleanup),
        ],
    }
}

fn tags(t: &mut Test) -> TestResult {
    let mut keep: Vec<Client> = Vec::new();
    spawn(t, &mut keep, "tagged")?;
    spawn(t, &mut keep, "untagged")?;

    // Rule 1 tags the window of class "tagged"; rule 2 gives a window without
    // the tag no shadow; rule 3 gives a window with the tag no dimming.
    push_rule(
        t,
        "window-rules",
        &[
            ("name", "tag-test-1"),
            ("match", "class=tagged"),
            ("tag", "+testTag"),
        ],
    )?;
    push_rule(
        t,
        "window-rules",
        &[
            ("name", "tag-test-2"),
            ("match", "tag=negative:testTag"),
            ("no_shadow", "true"),
        ],
    )?;
    push_rule(
        t,
        "window-rules",
        &[
            ("name", "tag-test-3"),
            ("match", "tag=testTag"),
            ("no_dim", "true"),
        ],
    )?;

    require_eq!(t, t.window_count(), 2);
    dsp(t, "focuswindow class:tagged")?;

    // The tagged window has the tag, no dimming and a shadow.
    let str = active(t);
    check_contains!(t, str, "testTag");
    let prop = t.request("getprop activewindow no_dim");
    check_contains!(t, prop, "true");
    let prop = t.request("getprop activewindow no_shadow");
    check_contains!(t, prop, "false");

    // The untagged window has no tag, no shadow and dimming.
    dsp(t, "focuswindow class:untagged")?;
    let str = active(t);
    check_not_contains!(t, str, "testTag");
    let prop = t.request("getprop activewindow no_shadow");
    check_contains!(t, prop, "true");
    let prop = t.request("getprop activewindow no_dim");
    check_contains!(t, prop, "false");
    Ok(())
}

fn tags_fullscreen_cleanup(t: &mut Test) -> TestResult {
    let mut keep: Vec<Client> = Vec::new();
    spawn(t, &mut keep, "tags-cleanup")?;
    focus_class(t, "tags-cleanup")?;
    dsp(t, "tagwindow +cleanup-foo")?;
    let str = active(t);
    require_eq!(t, attr(&str, "tags"), "cleanup-foo".to_string());

    // A rule that matches the window while it is fullscreen adds a dynamic tag
    // (the tag with a `*` suffix); however the rule spells the tag, the static
    // tag must coexist with exactly one normalized dynamic tag and the dynamic
    // one must be gone when the window leaves fullscreen.
    for tag in [
        "+cleanup-foo",
        "cleanup-foo",
        "+cleanup-foo*",
        "cleanup-foo*",
    ] {
        let name = format!("cleanup-rule-{tag}");
        push_rule(
            t,
            "window-rules",
            &[
                ("name", &name),
                ("match", "class=^tags-cleanup$;fullscreen=true"),
                ("tag", tag),
            ],
        )?;
        t.sync(3);
        let str = active(t);
        check_eq!(t, attr(&str, "tags"), "cleanup-foo".to_string());

        for _cycle in 0..2 {
            dsp(t, "fullscreen fullscreen set")?;
            t.sync(3);
            // The static tag next to exactly one normalized dynamic tag.
            let str = active(t);
            check_eq!(
                t,
                attr(&str, "tags"),
                "cleanup-foo, cleanup-foo*".to_string()
            );

            dsp(t, "fullscreen fullscreen unset")?;
            t.sync(3);
            let str = active(t);
            check_eq!(t, attr(&str, "tags"), "cleanup-foo".to_string());
        }

        push_rule(t, "window-rules", &[("name", &name), ("enabled", "false")])?;
        t.sync(3);
    }
    Ok(())
}
