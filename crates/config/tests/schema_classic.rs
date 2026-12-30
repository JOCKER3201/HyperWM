// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests of src/schema/classic.rs: the classic option values and
// keyword lines, converted to GVariant text and list fields.
// Expected values follow the classic value forms and the list layout of
// src/schema/lists.rs.

use hyperwm_config::schema::classic::{
    Keyword, bind_fields, classic_keys, entry_text, monitor_fields, option_value_text, parse_color,
    parse_keyword, schema_key_of, workspace_fields,
};
use hyperwm_config::schema::lists::list_key;

fn fields(v: &[(String, String)]) -> Vec<(&str, &str)> {
    v.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect()
}

#[test]
fn schema_classic_options() {
    assert_eq!(parse_color("rgba(33ccffee)").unwrap(), 0xee33ccff);
    assert_eq!(parse_color("rgb(595959)").unwrap(), 0xff595959);
    let convert = |option: &str, value: &str| {
        let key = schema_key_of(option).ok_or_else(|| format!("unknown option {option:?}"))?;
        option_value_text(key, value)
    };
    assert_eq!(
        convert("general:gaps_in", "5").unwrap(),
        "@(xxxx) (5, 5, 5, 5)"
    );
    assert_eq!(convert("general:border_size", "2").unwrap(), "@x 2");
    assert_eq!(convert("input:follow_mouse", "1").unwrap(), "'follow'");
    assert!(convert("general:border_size", "two").is_err());
    assert!(convert("no:such:option", "1").is_err());
}

#[test]
fn schema_classic_binds() {
    assert_eq!(
        classic_keys("SUPER SHIFT", "Q").unwrap(),
        "SUPER + SHIFT + Q"
    );
    assert_eq!(
        classic_keys("super_shift", "Q").unwrap(),
        "SUPER + SHIFT + Q"
    );
    assert_eq!(classic_keys("", "Return").unwrap(), "Return");
    let f = bind_fields("", "SUPER, Q, exec, kitty --title a,b").unwrap();
    assert_eq!(
        fields(&f),
        [
            ("keys", "SUPER + Q"),
            ("dispatcher", "exec"),
            ("arg", "kitty --title a,b")
        ]
    );
    let f = bind_fields("eld", ", XF86AudioRaiseVolume, Volume up, exec, up").unwrap();
    assert_eq!(
        fields(&f),
        [
            ("keys", "XF86AudioRaiseVolume"),
            ("dispatcher", "exec"),
            ("arg", "up"),
            ("description", "Volume up"),
            ("repeating", "true"),
            ("locked", "true"),
        ]
    );
    assert!(bind_fields("s", "SUPER, Q, exec, x").is_err());
    assert!(bind_fields("", "SUPER, Q").is_err());
    let binds = list_key("binds").unwrap();
    let text = entry_text(binds, &bind_fields("", "SUPER, Q, killactive").unwrap()).unwrap();
    assert_eq!(
        text,
        "{'keys': <'SUPER + Q'>, 'dispatcher': <'killactive'>, 'arg': <''>}"
    );
}

#[test]
fn schema_classic_monitor_and_workspace() {
    let f = monitor_fields("DP-1, 2560x1440@144, 0x0, 1.25, transform, 1").unwrap();
    assert_eq!(
        fields(&f),
        [
            ("output", "DP-1"),
            ("mode", "2560x1440@144"),
            ("position", "0x0"),
            ("scale", "1.25"),
            ("disabled", "false"),
            ("transform", "1"),
        ]
    );
    let f = monitor_fields("DP-1, disable").unwrap();
    assert_eq!(fields(&f), [("output", "DP-1"), ("disabled", "true")]);
    // addreserved is top, bottom, left, right; the field is top, right, bottom, left
    let f = monitor_fields("DP-1, addreserved, 10, 20, 30, 40").unwrap();
    assert_eq!(fields(&f)[1], ("reserved", "10 40 20 30"));
    assert!(monitor_fields("DP-1, 1920x1080").is_err());
    assert!(monitor_fields("DP-1, 1920x1080, 0x0, 1, nonsense, 1").is_err());

    let f = workspace_fields("1, monitor:eDP-1, default:true, gapsout:4, border:false").unwrap();
    assert_eq!(
        fields(&f),
        [
            ("workspace", "1"),
            ("monitor", "eDP-1"),
            ("default", "true"),
            ("gaps_out", "4"),
            ("no_border", "true"),
        ]
    );
    assert!(workspace_fields("1, colour:red").is_err());
}

#[test]
fn schema_classic_keywords() {
    match parse_keyword("decoration:rounding", "8").unwrap() {
        Keyword::Option { name, text } => {
            assert_eq!(name, "decoration:rounding");
            assert_eq!(text, "@x 8");
        }
        other => panic!("{other:?}"),
    }
    match parse_keyword("unbind", "SUPER, Q").unwrap() {
        Keyword::Unbind { keys } => assert_eq!(keys, "SUPER + Q"),
        other => panic!("{other:?}"),
    }
    for (name, value, list) in [
        ("bind", "SUPER, Q, exec, kitty", "binds"),
        ("bindm", "SUPER, mouse:272, movewindow", "binds"),
        ("monitor", "DP-1, preferred, auto, 1", "monitors"),
        ("workspace", "2, persistent:true", "workspace-rules"),
        ("windowrule", "float on, match:class kitty", "window-rules"),
        ("layerrule", "blur on, match:namespace bar", "layer-rules"),
        ("animation", "windows, 1, 4, default, slide", "animations"),
        ("bezier", "ease, 0.25, 0.1, 0.25, 1.0", "curves"),
        ("gesture", "3, horizontal, workspace", "gestures"),
        ("device:my-mouse:sensitivity", "0.5", "devices"),
    ] {
        let k = parse_keyword(name, value).unwrap_or_else(|e| panic!("{name}: {e}"));
        match &k {
            Keyword::Entry { list: l, .. } => assert_eq!(l.key, list, "{name}"),
            other => panic!("{name}: {other:?}"),
        }
        assert!(k.entry_text().unwrap().is_ok(), "{name}");
    }
    assert!(parse_keyword("device:my-mouse:no_such_field", "1").is_err());
    assert!(parse_keyword("windowrule", "float on").is_err());
    assert!(parse_keyword("layerrule", "sparkle on, match:namespace bar").is_err());
    assert!(parse_keyword("source", "x").is_err());
}
